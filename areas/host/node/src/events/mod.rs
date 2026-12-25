//! The machine's events behind `event_list`, read when asked from the
//! sources that already keep them; nothing is copied or kept here:
//!
//! - units that failed or that systemd restarted on its own, from the
//!   user's and the system's journal by message id ([`journal`]), and the
//!   machine's boots from the journal's list of boots;
//! - units the host's setup added, removed or renamed, from the history
//!   of its `boot.toml` ([`setup`]): the journal says that systemd was
//!   reloaded, not which unit files came or went, so the setup's commits
//!   are what names them;
//! - heavy and GPU jobs that failed or were stopped for memory, from
//!   Host's records ([`records`]);
//! - the boot check's findings and the kept software reading's
//!   ([`findings`]).
//!
//! The journal is only ever read by message id and time, never scanned
//! whole. A private workspace's unit or job is named with its state alone:
//! no line it logged, no command and no path, and when the list of private
//! workspaces does not read, every unit is taken as one.

mod findings;
mod journal;
mod records;
mod setup;

use std::{collections::HashSet, path::PathBuf, sync::Arc};

use ahjo_core::Error;
use ahjo_host_contract::{
    BAD_REQUEST, Process, ProcessManager,
    events::{
        EVENTS_BACK, EVENTS_LIMIT, EVENTS_MOST, EventList, EventSourceRead, EventsListed,
        MachineEvent, MachineEventKind, MachineEventSource,
    },
    parse_process_id,
};
use ahjo_node_kit::mcp;

use crate::host::processes::Processes;
use crate::meter::hours::PrivateList;

/// What a chat gets when it names no limit: this many events at most, in
/// about this many bytes. The usual 200 took 85 KB (ahjo-90yz).
const CHAT_EVENTS: usize = 20;
const CHAT_BYTES: usize = 6_000;

/// What the events are read from.
pub struct Events {
    pub processes: Arc<Processes>,
    /// Host's records (`[host] records`), where the node keeps them.
    pub records: Option<PathBuf>,
    pub private: PrivateList,
    pub software: Arc<crate::software::Software>,
}

/// The window read, Unix ms: `from` up to, not including, `until`; and
/// now, which says whether a source holds 90 days.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Window {
    pub from: u64,
    pub until: u64,
    pub now: u64,
}

impl Window {
    fn holds(&self, at: u64) -> bool {
        self.from <= at && at < self.until
    }

    /// `oldest`, the oldest time a source holds, when it is less than 90
    /// days back.
    fn short(&self, oldest: Option<u64>) -> Option<u64> {
        oldest.filter(|at| *at > self.now.saturating_sub(EVENTS_BACK))
    }
}

/// What one source gave.
pub(crate) struct Read {
    pub events: Vec<MachineEvent>,
    pub source: EventSourceRead,
}

impl Read {
    fn not_read(source: MachineEventSource, why: impl Into<String>) -> Read {
        Read {
            events: vec![],
            source: EventSourceRead {
                source,
                holds_from: None,
                not_read: Some(why.into()),
            },
        }
    }
}

impl Events {
    /// The events `args` asks for at `now`, newest first.
    pub async fn list(
        &self,
        args: EventList,
        node: String,
        now: u64,
    ) -> Result<EventsListed, Error> {
        let from = args.from.unwrap_or(now.saturating_sub(EVENTS_BACK));
        let until = args.until.unwrap_or(now);
        if from >= until {
            return Err(Error::new(
                BAD_REQUEST,
                format!("--from {from} is not before --until {until}"),
            ));
        }
        // A chat that named no limit gets no more than it can well read.
        let is_summary = args.limit.is_none() && mcp::summary(None);
        let limit = match is_summary {
            true => CHAT_EVENTS,
            false => args.limit.unwrap_or(EVENTS_LIMIT),
        };
        if limit > EVENTS_MOST {
            return Err(Error::new(
                BAD_REQUEST,
                format!(
                    "--limit {limit} is more than one answer gives ({EVENTS_MOST}): \
                     narrow the window with --from and --until"
                ),
            ));
        }
        let window = Window { from, until, now };
        let kinds: Option<HashSet<MachineEventKind>> = args
            .kinds
            .filter(|kinds| !kinds.is_empty())
            .map(|kinds| kinds.into_iter().collect());
        let wants = |kind| kinds.as_ref().is_none_or(|kinds| kinds.contains(&kind));
        use MachineEventKind as K;
        let units = wants(K::Failure) || wants(K::Restart);
        let boots = wants(K::Boot);
        let changes = wants(K::Added) || wants(K::Removed) || wants(K::Changed);
        let rows = async {
            match units || changes {
                true => self.processes.list().await.0,
                false => vec![],
            }
        };
        let (rows, journal, setup, records, findings) = tokio::join!(
            rows,
            journal::read(window, units, boots),
            async {
                match changes {
                    true => Some(setup::read(self.processes.setup(), &self.private, window).await),
                    false => None,
                }
            },
            async {
                if !wants(K::Job) {
                    return None;
                }
                let (records, private) = (self.records.clone(), self.private.clone());
                let read = tokio::task::spawn_blocking(move || {
                    records::read(records.as_deref(), &private, window)
                })
                .await;
                Some(read.unwrap_or_else(|e| {
                    Read::not_read(
                        MachineEventSource::JobRecords,
                        format!("reading the records stopped: {e}"),
                    )
                }))
            },
            async {
                match wants(K::Software) {
                    true => Some(findings::read(&self.software, window).await),
                    false => None,
                }
            },
        );
        let journal = journal.into_events(&self.processes, &rows).await;
        let setup = match setup {
            Some(s) => Some(s.into_events(&self.processes, &rows).await),
            None => None,
        };
        let mut events = Vec::new();
        let mut sources = Vec::new();
        for read in journal
            .into_iter()
            .chain(setup)
            .chain(records)
            .chain(findings.into_iter().flatten())
        {
            events.extend(read.events);
            sources.push(read.source);
        }
        let unit = args
            .unit
            .as_deref()
            .map(str::trim)
            .filter(|u| !u.is_empty());
        events.retain(|e| wants(e.kind) && window.holds(e.at) && unit.is_none_or(|u| is_of(e, u)));
        events.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.id.cmp(&b.id)));
        let every = events.len();
        events.truncate(limit);
        if is_summary {
            mcp::fit(&mut events, CHAT_BYTES);
        }
        let left_out = every - events.len();
        let more = (is_summary && left_out > 0).then(|| {
            format!("{left_out} older events: limit, or until one past the last one's at")
        });
        Ok(EventsListed {
            node,
            from,
            until,
            events,
            left_out,
            sources,
            shortened: mcp::shortened(more),
        })
    }
}

/// `event_list`, answered by `events` for the node `node`.
pub(crate) fn command(events: Arc<Events>, node: String) -> ahjo_node_kit::Command {
    ahjo_node_kit::Command::for_request(ahjo_node_kit::Effect::Reads, move |args: EventList| {
        let (events, node) = (events.clone(), node.clone());
        async move { events.list(args, node, crate::host::units::now_ms()).await }
    })
}

/// Whether `event` is about `unit`: a unit's name, of any systemd, or a
/// process id, of that one systemd (a timer's row gives its service's
/// events too).
fn is_of(event: &MachineEvent, unit: &str) -> bool {
    match parse_process_id(unit) {
        Some((manager, name)) => {
            event.process.as_deref() == Some(unit)
                || (event.unit.as_deref() == Some(name) && event.manager.as_ref() == Some(&manager))
        }
        None => event.unit.as_deref() == Some(unit),
    }
}

/// The row `unit` of `manager` shows as in the process list: its own, or
/// the timer's or path unit's that starts it.
fn row_of<'a>(rows: &'a [Process], manager: &ProcessManager, unit: &str) -> Option<&'a Process> {
    let of = |p: &&Process| &p.manager == manager;
    rows.iter().filter(of).find(|p| p.unit == unit).or_else(|| {
        rows.iter()
            .filter(of)
            .find(|p| p.starts.as_deref() == Some(unit))
    })
}

/// Whose systemd a manager is, in words.
fn whose(manager: &ProcessManager) -> String {
    match manager {
        ProcessManager::System => "the system's".into(),
        ProcessManager::User => "the user's".into(),
        ProcessManager::OtherUser(user) => format!("{user}'s"),
        ProcessManager::Windows => "Windows'".into(),
    }
}

/// `text` cut to `most` characters for one line, an ellipsis where cut.
fn one_line(text: &str, most: usize) -> String {
    let line = text.lines().next().unwrap_or_default().trim();
    match line.char_indices().nth(most) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line.to_owned(),
    }
}

/// A span of time in words: `3 days 4 hours`, `2 hours 5 minutes`.
fn span(ms: u64) -> String {
    let minutes = ms / 60_000;
    let (days, hours, minutes) = (minutes / 1440, minutes / 60 % 24, minutes % 60);
    let unit = |n: u64, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
    match (days, hours) {
        (0, 0) => unit(minutes, "minute"),
        (0, _) => format!("{} {}", unit(hours, "hour"), unit(minutes, "minute")),
        _ => format!("{} {}", unit(days, "day"), unit(hours, "hour")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_cut_where_it_is_long() {
        assert_eq!(one_line("short\nmore", 10), "short");
        assert_eq!(one_line("abcdefghijkl", 5), "abcde…");
        assert_eq!(span(3 * 86_400_000 + 4 * 3_600_000), "3 days 4 hours");
        assert_eq!(span(3_600_000 + 60_000), "1 hour 1 minute");
        assert_eq!(span(120_000), "2 minutes");
    }
}
