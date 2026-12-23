//! What the Operations page shows, worked out from what it read: every
//! node's scheduled prompts and the host's timers, as [`Operation`]s (what happens and who does it) and their
//! [`Occurrence`]s in a window of time (each time it happened, is
//! happening or is coming). Each kind stays its owner's: a prompt's sends
//! are the node's record and its schedule, a timer's activations are
//! systemd's. Nothing is made up: a coming
//! occurrence is one its owner says will come.
//!
//! A day of an operation is listed, a mark for each time, or frequent, a
//! band ([`Band`]) with its counts; its failures are still placed one by
//! one, as they are worth seeing. Which a day is, its owner says: the
//! host's node for a timer, the schedule for a prompt
//! ([`schedule::sends_by_day`]). The page draws what it is given.

use std::collections::BTreeMap;

use ahjo_app_kit::text::fuzzy;
use ahjo_app_kit::widgets::calendar::Days;
use ahjo_host_contract::{
    HostTimer, HostTimerActivation, HostTimerResult, HostTimerScope, ProcessState,
};
use ahjo_scheduled_contract::{ERROR, SUCCESS, Schedule, ScheduledPrompt, Target, schedule};
use jiff::{SignedDuration, Timestamp};

use crate::form;

/// What kind of thing happens: told on screen by its shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    /// A scheduled prompt, pasted into agents' sessions.
    Prompt,
    /// A systemd timer on the host, starting its service.
    Timer,
}

impl Kind {
    pub const ALL: [Kind; 2] = [Kind::Prompt, Kind::Timer];

    /// The kind's name in a filter.
    pub fn plural(self) -> &'static str {
        match self {
            Kind::Prompt => "Prompts",
            Kind::Timer => "Timers",
        }
    }
}

/// Where one time stands: told on screen by its colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Done,
    Failed,
    Running,
    /// Waits for the user: a held prompt.
    NeedsUser,
    Coming,
    /// Would come, but its prompt is paused.
    Paused,
    /// Was due and did not go then.
    Unsent,
}

/// Which operation, on which node.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OperationKey {
    pub node: String,
    pub kind: Kind,
    /// The prompt's id, the timer's unit.
    pub id: String,
}

/// Something that happens on its own: what and who, and its schedule.
#[derive(Clone, Debug, PartialEq)]
pub struct Operation {
    pub key: OperationKey,
    pub name: String,
    /// Who does it: the sessions a prompt goes to, the manager a timer
    /// belongs to.
    pub who: String,
    /// What it does: the prompt, the timer's description.
    pub what: String,
    /// When, in words: a prompt's schedule, a timer's triggers.
    pub when: String,
    /// Why it will not happen as scheduled now (paused, held, off);
    /// empty when nothing stands in its way.
    pub status: String,
    /// Where it stands overall, for its row in a list.
    pub state: State,
    /// When it next happens, where its owner says.
    pub next: Option<Timestamp>,
}

/// One time an operation happens, happened or will happen.
#[derive(Clone, Debug, PartialEq)]
pub struct Occurrence {
    pub key: OperationKey,
    /// The time a prompt's schedule gives a coming send, which with the
    /// prompt's id names it: its start, unless the send was moved. None for
    /// what has happened and for a timer.
    pub nominal: Option<Timestamp>,
    pub start: Timestamp,
    /// When it ended; the start for something instant (a send), now for
    /// something still running.
    pub end: Timestamp,
    pub state: State,
    /// What happened, in a few words ("Sent to 2 sessions", "exit 1").
    pub words: String,
    /// What its name says beside it on the week ("late", "not sent");
    /// empty for one that goes as planned.
    pub note: &'static str,
}

/// A day of an operation too frequent to mark one by one: how often, and
/// how its times in that day went, as its owner counted them.
#[derive(Clone, Debug, PartialEq)]
pub struct Band {
    pub key: OperationKey,
    /// The day, as the calendar's: its first instant and the next day's.
    pub from: Timestamp,
    pub until: Timestamp,
    pub name: String,
    /// How often, and the counts: "*:0/5 · 288 done · 2 failed".
    pub words: String,
    pub done: usize,
    pub failed: usize,
    /// How many did not go, in words ("3 not sent"); empty for none.
    pub unsent: String,
    /// How many of its failures are listed as occurrences: the newest
    /// ones, where the owner shortened the list.
    pub failures_listed: usize,
}

/// The window the page shows: its days, in the calendar's zone, and now.
#[derive(Clone, Debug)]
pub struct Window {
    pub days: Days,
    pub from: Timestamp,
    pub until: Timestamp,
    pub now: Timestamp,
}

impl Window {
    pub fn new(days: Days, now: Timestamp) -> Window {
        let (from, until) = days.span();
        Window {
            days,
            from,
            until,
            now,
        }
    }

    /// Each day's first instant and the next day's.
    pub fn each_day(&self) -> Vec<(Timestamp, Timestamp)> {
        (0..self.days.count)
            .map(|d| (self.days.start_of(d), self.days.start_of(d + 1)))
            .collect()
    }
}

/// What each node gave the page, as last read.
#[derive(Default)]
pub struct Read<'a> {
    pub prompts: Vec<(&'a str, &'a ScheduledPrompt)>,
    pub timers: Vec<(&'a str, &'a HostTimer)>,
    /// The zone each node reads a schedule's `Local` in, by node, where
    /// it says so.
    pub zones: BTreeMap<&'a str, &'a str>,
}

/// Every operation, its occurrences in the window, and its frequent days'
/// bands. Occurrences are oldest first, bands by day.
#[derive(Default, Debug)]
pub struct Ops {
    pub operations: Vec<Operation>,
    pub occurrences: Vec<Occurrence>,
    pub bands: Vec<Band>,
}

impl Ops {
    pub fn gather(read: &Read, window: Window) -> Ops {
        let mut ops = Ops::default();
        for (node, prompt) in &read.prompts {
            ops.prompt(node, prompt, read.zones.get(node).copied(), &window);
        }
        for (node, timer) in &read.timers {
            ops.timer(node, timer, &window);
        }
        ops.occurrences.sort_by_key(|o| (o.start, o.key.clone()));
        ops.operations.sort_by(|a, b| {
            a.next
                .is_none()
                .cmp(&b.next.is_none())
                .then(a.next.cmp(&b.next))
                .then(a.name.cmp(&b.name))
        });
        ops.bands
            .sort_by(|a, b| (a.from, &a.key).cmp(&(b.from, &b.key)));
        ops
    }

    pub fn operation(&self, key: &OperationKey) -> Option<&Operation> {
        self.operations.iter().find(|o| &o.key == key)
    }

    /// The operations shown: those of the kinds kept that the query
    /// matches by name, who and what (forgiving a slip).
    pub fn shown(&self, query: &str, kinds: &[Kind]) -> Vec<&Operation> {
        let kept: Vec<&Operation> = self
            .operations
            .iter()
            .filter(|o| kinds.contains(&o.key.kind))
            .collect();
        if query.trim().is_empty() {
            return kept;
        }
        let mut found = fuzzy::filter(query, &kept, |o| {
            vec![o.name.as_str(), o.who.as_str(), o.what.as_str()]
        });
        found.sort_by_key(|f| f.index);
        found.into_iter().map(|f| kept[f.index]).collect()
    }

    fn prompt(&mut self, node: &str, p: &ScheduledPrompt, zone: Option<&str>, w: &Window) {
        let key = OperationKey {
            node: node.into(),
            kind: Kind::Prompt,
            id: p.id.clone(),
        };
        // Its changed sends; ones that do not read leave no coming send
        // shown, as none can be told truly.
        let changes = p.send_changes();
        let unread = changes
            .as_ref()
            .err()
            .map(|e| format!("Its changed sends do not read: {e}"));
        let status = if !p.held.is_empty() {
            format!("Held: {}", p.held)
        } else if let Some(why) = &unread {
            why.clone()
        } else if !p.enabled {
            "Off".into()
        } else if p.paused {
            "Paused".into()
        } else {
            String::new()
        };
        let state = if !p.held.is_empty() || unread.is_some() {
            State::NeedsUser
        } else if !p.live() {
            State::Paused
        } else {
            match p.recent_sends.first() {
                Some(s) if s.status != SUCCESS => State::Failed,
                _ if p.next_send.is_some() => State::Coming,
                Some(_) => State::Done,
                None => State::Coming,
            }
        };
        let targets = p.targets.iter().map(Target::label).collect::<Vec<_>>();
        // The schedule as its node reads it, whatever zone this computer is
        // in, so a paused prompt's would-be sends stand where they would
        // go. Where the node does not say its zone, all that is known of a
        // `Local` cron is the next send the node itself gives.
        let known = schedule::as_read_on(&p.schedule, zone);
        let schedule = known.clone().unwrap_or_else(|| p.schedule.clone());
        let sends_by = known.unwrap_or_else(|| Schedule {
            kind: "once".into(),
            at: p.next_send,
            ..Schedule::default()
        });
        self.operations.push(Operation {
            key: key.clone(),
            name: p.name.clone(),
            who: targets.join(", "),
            what: p.prompt.clone(),
            when: form::describe(&schedule),
            status,
            state,
            next: p
                .next_send_on(zone, w.now)
                .ok()
                .flatten()
                .map(|send| send.effective),
        });
        for send in &p.recent_sends {
            if send.started_at < w.from || send.started_at >= w.until {
                continue;
            }
            let state = if send.status == SUCCESS {
                State::Done
            } else {
                State::Failed
            };
            let late = p.late(&send.id);
            let sent = crate::state::Scheduled::sent_words(send, p.targets.len());
            self.occurrences.push(Occurrence {
                key: key.clone(),
                nominal: None,
                start: send.started_at,
                end: send.finished_at.max(send.started_at),
                state,
                words: match late {
                    Some(due) => format!("{sent} Late: due {}", form::when(Some(due))),
                    None => sent,
                },
                note: if late.is_some() { "late" } else { "" },
            });
        }
        self.unsent(&key, p, w);
        // Coming sends as the schedule reads them with its changed sends,
        // from the node's next send, day by day in the calendar's days; a
        // day with more than the schedule lists is a band. A prompt that
        // will not send (paused, off, or held until the user acts) shows
        // its would-be sends, in the state that says why. Changed sends
        // belong to a cron schedule, whose sends it gives itself, so the
        // node's next send is not taken as one of them. Changes that do
        // not read show no coming send, as none can be told truly; its
        // days are still read for their bands of kept sends.
        let (changes, coming) = match changes {
            Ok(changes) => (changes, true),
            Err(_) => (schedule::SendChanges::default(), false),
        };
        let live = p.live() && p.held.is_empty();
        let days = w.each_day();
        let unsent = p.unsent();
        let missed: Vec<Timestamp> = unsent.iter().flat_map(|u| u.due.clone()).collect();
        let gaps: Vec<_> = unsent.iter().filter_map(|u| u.gap()).collect();
        let kept: Vec<Timestamp> = (p.recent_sends.iter().map(|s| s.started_at))
            .chain(missed.iter().copied())
            .collect();
        let first = if live && changes.is_empty() {
            p.next_send
        } else {
            None
        };
        let by_day = schedule::sends_by_day(&sends_by, &changes, first, &kept, w.now, &days);
        let mut sends = vec![];
        for (&(from, until), day) in days.iter().zip(by_day) {
            if coming {
                sends.extend(day.coming);
            }
            // A day in which more were missed than are named is a band too:
            // one its schedule, as it is now, sends on between those named.
            let more = gaps.iter().any(|&(a, b)| {
                let after = a + SignedDuration::from_secs(1);
                let (from, until) = (from.max(after), until.min(b));
                from < until
                    && !schedule::sends_between(&sends_by, Some(a), from, until, 1)
                        .0
                        .is_empty()
            });
            if day.frequent || more {
                let missed = missed.iter().filter(|t| from <= **t && **t < until);
                let unsent = match (more, missed.count()) {
                    (true, _) => "some not sent".into(),
                    (false, 0) => String::new(),
                    (false, n) => format!("{n} not sent"),
                };
                let kept = p
                    .recent_sends
                    .iter()
                    .filter(|s| from <= s.started_at && s.started_at < until);
                let failed = kept.clone().filter(|s| s.status != SUCCESS).count();
                let done = kept.count() - failed;
                self.band(&key, (from, until), (done, failed), unsent, failed);
            }
        }
        let (state, words) = if !p.held.is_empty() {
            (State::NeedsUser, format!("Held: {}", p.held))
        } else if !p.enabled {
            (State::Paused, "Would send, but off".into())
        } else if p.paused {
            (State::Paused, "Would send, but paused".into())
        } else {
            (State::Coming, "Will send".into())
        };
        for send in sends {
            self.occurrences.push(Occurrence {
                key: key.clone(),
                nominal: Some(send.nominal),
                start: send.effective,
                end: send.effective,
                state,
                words: words.clone(),
                note: "",
            });
        }
    }

    /// The times on the week when a prompt's send was due and none went:
    /// one that never went, or one that went later.
    fn unsent(&mut self, key: &OperationKey, p: &ScheduledPrompt, w: &Window) {
        let went = p.recent_sends.iter().filter_map(|send| {
            let how = match send.status == ERROR {
                true => "Tried late and failed",
                false => "Sent late",
            };
            let words = format!("{how}, {}", form::when(Some(send.started_at)));
            Some((p.late(&send.id)?, words, "late"))
        });
        let never = p.unsent().into_iter().flat_map(|u| u.due);
        let never = never.map(|due| (due, "Not sent".into(), "not sent"));
        for (due, words, note) in went.chain(never) {
            if due < w.from || due >= w.until {
                continue;
            }
            self.occurrences.push(Occurrence {
                key: key.clone(),
                nominal: None,
                start: due,
                end: due,
                state: State::Unsent,
                words,
                note,
            });
        }
    }

    fn timer(&mut self, node: &str, t: &HostTimer, w: &Window) {
        let key = OperationKey {
            node: node.into(),
            kind: Kind::Timer,
            id: t.unit.clone(),
        };
        let ms = |ms: u64| Timestamp::from_millisecond(ms as i64).ok();
        // A frequent day lists its newest past one too, so this is the
        // newest whatever the days are.
        let last_past = t
            .days
            .iter()
            .flat_map(|d| &d.activations)
            .rev()
            .find(|a| a.result != HostTimerResult::Coming);
        // Where Processes says it stands, where the node says; an older
        // node's, by its last start.
        let state = match (t.state, last_past.map(|a| a.result)) {
            (Some(ProcessState::Running | ProcessState::Starting | ProcessState::Stopping), _) => {
                State::Running
            }
            (Some(ProcessState::Failed), _) => State::Failed,
            (Some(_), _) if t.next.is_some() => State::Coming,
            (Some(_), _) => State::Done,
            (None, Some(HostTimerResult::Running)) => State::Running,
            (None, Some(HostTimerResult::Failed)) => State::Failed,
            (None, _) if t.next.is_some() => State::Coming,
            (None, Some(_)) => State::Done,
            (None, None) => State::Coming,
        };
        // A name systemd made up (`run-u12`) says nothing: the timer's
        // description, the command it was made for, says more, unless it
        // is a private workspace's. A name somebody gave it stands, as the
        // Processes page has it.
        let unit = t.unit.strip_suffix(".timer").unwrap_or(&t.unit);
        let made_up = t.transient && is_systemds_name(unit);
        let name = match made_up && !t.is_private && !t.description.is_empty() {
            true => t.description.clone(),
            false => unit.to_string(),
        };
        self.operations.push(Operation {
            key: key.clone(),
            name,
            who: match t.scope {
                HostTimerScope::User => format!("{} (user)", t.service),
                HostTimerScope::System => format!("{} (system)", t.service),
            },
            what: t.description.clone(),
            when: timer_words(&t.triggers),
            status: t
                .journal_error
                .as_ref()
                .map(|e| format!("Its past could not be read: {e}"))
                .unwrap_or_default(),
            state,
            next: t.next.and_then(ms),
        });
        // The node's days are the calendar's, as the page asks in its zone.
        for day in &t.days {
            let Some(index) = ms(day.start).and_then(|start| w.days.day_of(start)) else {
                continue;
            };
            for a in &day.activations {
                self.activation(&key, a, w);
            }
            if day.frequent {
                let failures_listed = day
                    .activations
                    .iter()
                    .filter(|a| a.result == HostTimerResult::Failed)
                    .count();
                self.band(
                    &key,
                    (w.days.start_of(index), w.days.start_of(index + 1)),
                    (day.done as usize, day.failed as usize),
                    String::new(),
                    failures_listed,
                );
            }
        }
    }

    /// One of a timer's activations, where it starts in the window.
    fn activation(&mut self, key: &OperationKey, a: &HostTimerActivation, w: &Window) {
        let ms = |ms: u64| Timestamp::from_millisecond(ms as i64).ok();
        let Some(start) = ms(a.start) else { return };
        if start < w.from || start >= w.until {
            return;
        }
        let ended = a.end.and_then(ms);
        let (state, end, words) = match a.result {
            HostTimerResult::Coming => (State::Coming, start, "Will start".to_string()),
            HostTimerResult::Running => (State::Running, w.now.max(start), "Running now".into()),
            HostTimerResult::Done => (
                State::Done,
                ended.unwrap_or(start).max(start),
                took("Done", start, ended),
            ),
            HostTimerResult::Failed => {
                let why = match (&a.failure, a.exit_status) {
                    (Some(f), Some(code)) if f == "exit-code" => format!("exit {code}"),
                    (Some(f), _) => f.clone(),
                    (None, Some(code)) => format!("exit {code}"),
                    (None, None) => "failed".into(),
                };
                (
                    State::Failed,
                    ended.unwrap_or(start).max(start),
                    took(&format!("Failed: {why}"), start, ended),
                )
            }
        };
        self.occurrences.push(Occurrence {
            key: key.clone(),
            nominal: None,
            start,
            end,
            state,
            words,
            note: "",
        });
    }

    /// A frequent day's band: how often its operation happens, and how
    /// many of its times in the day went well or failed.
    fn band(
        &mut self,
        key: &OperationKey,
        (from, until): (Timestamp, Timestamp),
        (done, failed): (usize, usize),
        unsent: String,
        failures_listed: usize,
    ) {
        let Some(op) = self.operation(key) else {
            return;
        };
        let mut words = op.when.clone();
        if done > 0 {
            words.push_str(&format!(" · {done} done"));
        }
        if failed > 0 {
            words.push_str(&format!(" · {failed} failed"));
        }
        if !unsent.is_empty() {
            words.push_str(&format!(" · {unsent}"));
        }
        let band = Band {
            key: key.clone(),
            from,
            until,
            name: op.name.clone(),
            words,
            done,
            failed,
            unsent,
            failures_listed,
        };
        self.bands.push(band);
    }

    /// The bands of the day that begins at `from`.
    pub fn bands_on(&self, from: Timestamp) -> impl Iterator<Item = &Band> {
        self.bands.iter().filter(move |b| b.from == from)
    }

    /// Whether an occurrence is drawn one by one: one on a day that is
    /// listed, or a failure (or a send held for the user) on a frequent
    /// day.
    pub fn marked(&self, o: &Occurrence) -> bool {
        matches!(o.state, State::Failed | State::NeedsUser)
            || !self
                .bands
                .iter()
                .any(|b| b.key == o.key && b.from <= o.start && o.start < b.until)
    }
}

/// A timer's triggers in words: its calendar specs as written, a
/// monotonic one as "5min after boot".
fn timer_words(triggers: &[String]) -> String {
    let words: Vec<String> = triggers
        .iter()
        .map(|t| {
            let (what, value) = t.split_once('=').unwrap_or(("", t));
            match what {
                "OnCalendar" => value.to_string(),
                "OnBootSec" | "OnStartupSec" => format!("{value} after boot"),
                "OnUnitActiveSec" => format!("{value} after its last start"),
                "OnUnitInactiveSec" => format!("{value} after its last end"),
                "OnActiveSec" => format!("{value} after it was started"),
                _ => t.clone(),
            }
        })
        .collect();
    if words.is_empty() {
        "No trigger".into()
    } else {
        words.join("; ")
    }
}

/// "Done in 4 s": what happened, and how long it took where it ended.
fn took(what: &str, start: Timestamp, end: Option<Timestamp>) -> String {
    let Some(end) = end else {
        return what.to_string();
    };
    let secs = end.duration_since(start).as_secs().max(0);
    let length = match secs {
        0 => return what.to_string(),
        s if s < 60 => format!("{s} s"),
        s if s < 3600 => format!("{} min", (s + 30) / 60),
        s => {
            let d = SignedDuration::from_secs(s);
            format!("{} h {} min", d.as_hours(), (s % 3600) / 60)
        }
    };
    format!("{what} in {length}")
}

/// `unit` is a name `systemd-run` makes up when given none: `run-u12`,
/// `run-r` and 32 hex digits, or `run-p12-i34`.
fn is_systemds_name(unit: &str) -> bool {
    let Some(rest) = unit.strip_prefix("run-") else {
        return false;
    };
    let number = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    match rest.split_at_checked(1) {
        Some(("u", n)) => number(n),
        Some(("r", id)) => id.len() == 32 && id.chars().all(|c| c.is_ascii_hexdigit()),
        Some(("p", n)) => n
            .split_once("-i")
            .is_some_and(|(p, i)| number(p) && number(i)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_host_contract::HostTimerDay;

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    /// The week of 2026-11-30 in UTC, at noon on its Thursday.
    fn window() -> Window {
        week_in(jiff::tz::TimeZone::UTC)
    }

    fn week_in(zone: jiff::tz::TimeZone) -> Window {
        Window::new(
            Days::new(jiff::civil::date(2026, 11, 30), 7, zone),
            at("2026-12-03T12:00:00Z"),
        )
    }

    fn prompt(json: &str) -> ScheduledPrompt {
        serde_json::from_str(json).unwrap()
    }

    fn daily() -> ScheduledPrompt {
        prompt(
            r#"{"id":"tsk_1","name":"standup","prompt":"Say what you did","targets":[{"session_name":"ops"}],
            "schedule":{"type":"cron","expression":"0 9 * * *","timezone":"UTC"},
            "enabled":true,"paused":false,"next_send":"2026-12-04T09:00:00Z",
            "created_at":"2026-11-01T00:00:00Z","updated_at":"2026-11-01T00:00:00Z",
            "recent_sends":[
              {"id":"s2","trigger":"schedule","started_at":"2026-12-03T09:00:00Z","finished_at":"2026-12-03T09:00:02Z","status":"error","message":"session is gone","targets":[]},
              {"id":"s1","trigger":"schedule","started_at":"2026-12-02T09:00:00Z","finished_at":"2026-12-02T09:00:01Z","status":"success","targets":[]}]}"#,
        )
    }

    /// A timer whose days, in UTC, are each listed: every activation.
    fn timer(activations: Vec<HostTimerActivation>) -> HostTimer {
        let mut days: Vec<HostTimerDay> = vec![];
        for a in activations {
            let start = a.start - a.start % 86_400_000;
            if days.last().is_none_or(|d| d.start != start) {
                days.push(HostTimerDay {
                    start,
                    done: 0,
                    failed: 0,
                    frequent: false,
                    activations: vec![],
                });
            }
            let day = days.last_mut().unwrap();
            day.done += u32::from(a.result == HostTimerResult::Done);
            day.failed += u32::from(a.result == HostTimerResult::Failed);
            day.activations.push(a);
        }
        HostTimer {
            unit: "landmass-backup.timer".into(),
            scope: HostTimerScope::System,
            state: None,
            transient: false,
            is_private: false,
            service: "landmass-backup.service".into(),
            description: "Back up the machine".into(),
            triggers: vec!["OnCalendar=*-*-* 05:30:00".into()],
            next: Some(at("2026-12-04T03:30:00Z").as_millisecond() as u64),
            last: None,
            days,
            commands: vec![],
            journal_error: None,
        }
    }

    fn activation(start: &str, end: Option<&str>, result: HostTimerResult) -> HostTimerActivation {
        HostTimerActivation {
            start: at(start).as_millisecond() as u64,
            end: end.map(|e| at(e).as_millisecond() as u64),
            result,
            exit_status: (result == HostTimerResult::Failed).then_some(2),
            failure: (result == HostTimerResult::Failed).then(|| "exit-code".into()),
            invocation: None,
        }
    }

    #[test]
    fn a_prompts_sends_are_its_past_and_its_schedule_its_coming() {
        let p = daily();
        let ops = Ops::gather(
            &Read {
                prompts: vec![("n", &p)],
                ..Read::default()
            },
            window(),
        );
        let states: Vec<(Timestamp, State)> =
            ops.occurrences.iter().map(|o| (o.start, o.state)).collect();
        assert_eq!(
            states,
            vec![
                (at("2026-12-02T09:00:00Z"), State::Done),
                (at("2026-12-03T09:00:00Z"), State::Failed),
                (at("2026-12-04T09:00:00Z"), State::Coming),
                (at("2026-12-05T09:00:00Z"), State::Coming),
                (at("2026-12-06T09:00:00Z"), State::Coming),
            ]
        );
        assert!(ops.occurrences[1].words.contains("session is gone"));
        assert_eq!(
            ops.operations[0].state,
            State::Failed,
            "its last send failed"
        );
        assert_eq!(ops.operations[0].when, "Daily at 09:00");
    }

    #[test]
    fn a_late_send_and_those_that_never_went_stand_where_they_were_due() {
        let mut p = daily();
        let sent = p.recent_sends.last().unwrap().clone();
        let due = at("2026-12-01T09:00:00Z");
        let late = ahjo_scheduled_contract::late::sent_words(
            SUCCESS,
            &sent.id,
            schedule::ScheduledSend::unchanged(due),
            sent.started_at,
        );
        let missed =
            ahjo_scheduled_contract::late::missed_words(&[at("2026-12-01T20:00:00Z")], "were lost");
        for (action, message) in [("scheduled-send", late), ("missed", missed.unwrap())] {
            p.audit.push(ahjo_scheduled_contract::AuditEntry {
                at: sent.started_at,
                actor: String::new(),
                action: action.into(),
                message,
            });
        }
        let ops = Ops::gather(
            &Read {
                prompts: vec![("n", &p)],
                ..Read::default()
            },
            window(),
        );
        let noted: Vec<_> = (ops.occurrences.iter())
            .filter(|o| !o.note.is_empty())
            .map(|o| (o.start, o.state, o.note))
            .collect();
        assert_eq!(
            noted,
            vec![
                (due, State::Unsent, "late"),
                (at("2026-12-01T20:00:00Z"), State::Unsent, "not sent"),
                (sent.started_at, State::Done, "late"),
            ]
        );
    }

    #[test]
    fn a_long_outage_is_a_band_on_each_of_its_days() {
        let mut p = daily();
        let start = at("2026-12-01T00:00:00Z");
        let due: Vec<_> = (0..288 * 2)
            .map(|n| start + jiff::SignedDuration::from_mins(5 * n))
            .collect();
        p.audit.push(ahjo_scheduled_contract::AuditEntry {
            at: at("2026-12-03T00:00:00Z"),
            actor: String::new(),
            action: "missed".into(),
            message: ahjo_scheduled_contract::late::missed_words(&due, "were lost").unwrap(),
        });
        let ops = Ops::gather(
            &Read {
                prompts: vec![("n", &p)],
                ..Read::default()
            },
            window(),
        );
        let bands: Vec<_> = (ops.bands.iter())
            .map(|b| (b.from, b.unsent.as_str()))
            .collect();
        assert_eq!(
            bands,
            vec![
                (start, "some not sent"),
                (at("2026-12-02T00:00:00Z"), "some not sent")
            ]
        );
        let single = |o: &&Occurrence| o.state == State::Unsent && ops.marked(o);
        assert_eq!(ops.occurrences.iter().filter(single).count(), 0);
    }

    /// Daily and down for a month: the first day's one send is named, so
    /// only the days after it say some were not sent.
    #[test]
    fn the_first_day_of_a_long_outage_names_its_one_send() {
        let mut p = daily();
        p.recent_sends.clear();
        let due: Vec<_> = (0..30)
            .map(|n| at("2026-11-30T09:00:00Z") + SignedDuration::from_hours(24 * n))
            .collect();
        p.audit.push(ahjo_scheduled_contract::AuditEntry {
            at: at("2026-12-30T00:00:00Z"),
            actor: String::new(),
            action: "missed".into(),
            message: ahjo_scheduled_contract::late::missed_words(&due, "were lost").unwrap(),
        });
        let ops = Ops::gather(
            &Read {
                prompts: vec![("n", &p)],
                ..Read::default()
            },
            window(),
        );
        let bands: Vec<_> = ops.bands.iter().map(|b| b.from).collect();
        assert!(!bands.contains(&due_day("2026-11-30")), "{bands:?}");
        assert!(bands.contains(&due_day("2026-12-01")), "{bands:?}");
    }

    fn due_day(date: &str) -> Timestamp {
        at(&format!("{date}T00:00:00Z"))
    }

    /// Hourly on weekdays, down from Friday 4 to Wednesday 9 December: the
    /// weekend, on which nothing was due, says nothing.
    #[test]
    fn a_day_with_nothing_due_in_a_long_outage_has_no_band() {
        let mut p = daily();
        p.schedule.expression = "0 9-17 * * 1-5".into();
        let due: Vec<_> = [4, 7, 8, 9]
            .iter()
            .flat_map(|day| (9..=17).map(move |h| at(&format!("2026-12-{day:02}T{h:02}:00:00Z"))))
            .collect();
        p.audit.push(ahjo_scheduled_contract::AuditEntry {
            at: at("2026-12-09T18:00:00Z"),
            actor: String::new(),
            action: "missed".into(),
            message: ahjo_scheduled_contract::late::missed_words(&due, "were lost").unwrap(),
        });
        let ops = Ops::gather(
            &Read {
                prompts: vec![("n", &p)],
                ..Read::default()
            },
            window(),
        );
        let bands: Vec<_> = (ops.bands.iter())
            .filter(|b| !b.unsent.is_empty())
            .map(|b| b.from)
            .collect();
        assert!(bands.contains(&at("2026-12-04T00:00:00Z")), "{bands:?}");
        for weekend in ["2026-12-05T00:00:00Z", "2026-12-06T00:00:00Z"] {
            assert!(!bands.contains(&at(weekend)), "{bands:?}");
        }
    }

    #[test]
    fn a_prompt_that_will_not_send_shows_its_would_be_sends_and_why() {
        let mut p = daily();
        p.paused = true;
        p.next_send = None;
        let ops = Ops::gather(
            &Read {
                prompts: vec![("n", &p)],
                ..Read::default()
            },
            window(),
        );
        let coming: Vec<State> = ops
            .occurrences
            .iter()
            .filter(|o| o.start > window().now)
            .map(|o| o.state)
            .collect();
        assert_eq!(coming, vec![State::Paused; 3]);
        assert_eq!(ops.operations[0].status, "Paused");

        let mut held = daily();
        held.held = "session ops is another session now".into();
        let ops = Ops::gather(
            &Read {
                prompts: vec![("n", &held)],
                ..Read::default()
            },
            window(),
        );
        assert_eq!(ops.operations[0].state, State::NeedsUser);
        let coming = |ops: &Ops| -> Vec<State> {
            ops.occurrences
                .iter()
                .filter(|o| o.start > window().now)
                .map(|o| o.state)
                .collect()
        };
        assert_eq!(
            coming(&ops),
            vec![State::NeedsUser; 3],
            "held until the user acts"
        );

        // Off, it is still drawn, its sends paused, not left out.
        let mut off = daily();
        off.enabled = false;
        off.next_send = None;
        let ops = Ops::gather(
            &Read {
                prompts: vec![("n", &off)],
                ..Read::default()
            },
            window(),
        );
        assert_eq!(coming(&ops), vec![State::Paused; 3]);
        assert_eq!(ops.operations[0].status, "Off");
    }

    /// A prompt "Local" to a UTC node goes at its nine o'clock, not at
    /// this computer's, paused as live: pausing does not move where its
    /// sends are drawn (ahjo-ky8r).
    #[test]
    fn a_local_prompts_sends_are_at_its_nodes_times_paused_or_not() {
        let helsinki = jiff::tz::TimeZone::get("Europe/Helsinki").unwrap();
        let coming = |paused: bool, zone: Option<&str>| -> Vec<Timestamp> {
            let mut p = daily();
            p.schedule.timezone = "Local".into();
            p.recent_sends.clear();
            p.paused = paused;
            if paused {
                p.next_send = None;
            }
            let ops = Ops::gather(
                &Read {
                    prompts: vec![("n", &p)],
                    zones: zone.map(|z| ("n", z)).into_iter().collect(),
                    ..Read::default()
                },
                week_in(helsinki.clone()),
            );
            ops.occurrences.iter().map(|o| o.start).collect()
        };
        let nines = [
            at("2026-12-04T09:00:00Z"),
            at("2026-12-05T09:00:00Z"),
            at("2026-12-06T09:00:00Z"),
        ];
        assert_eq!(coming(false, Some("UTC")), nines);
        assert_eq!(coming(true, Some("UTC")), nines);
        // With a send moved, which goes next is worked out in that zone.
        let mut moved = daily();
        moved.schedule.timezone = "Local".into();
        moved.changed_sends = serde_json::from_str(
            r#"[{"nominal":"2026-12-04T09:00:00Z","change":{"move_to":"2026-12-05T15:00:00Z"}}]"#,
        )
        .unwrap();
        let next = |zone| moved.next_send_on(zone, at("2026-12-03T12:00:00Z"));
        assert_eq!(
            next(Some("UTC")).unwrap().map(|s| s.effective),
            Some(at("2026-12-05T09:00:00Z"))
        );
        assert!(next(None).is_err());
        // A node that does not say its zone: only what it says itself.
        assert_eq!(coming(false, None), nines[..1]);
        assert_eq!(coming(true, None), []);
    }

    #[test]
    fn a_once_that_has_sent_has_nothing_coming() {
        let p = prompt(
            r#"{"id":"tsk_2","name":"review","prompt":"p","targets":[{"session_name":"ops"}],
            "schedule":{"type":"once","at":"2026-12-02T07:00:00Z","timezone":"UTC"},
            "enabled":true,"paused":false,
            "created_at":"2026-11-01T00:00:00Z","updated_at":"2026-11-01T00:00:00Z",
            "recent_sends":[{"id":"s1","trigger":"schedule","started_at":"2026-12-02T07:00:00Z","finished_at":"2026-12-02T07:00:01Z","status":"success","targets":[]}]}"#,
        );
        let ops = Ops::gather(
            &Read {
                prompts: vec![("n", &p)],
                ..Read::default()
            },
            window(),
        );
        assert_eq!(ops.occurrences.len(), 1);
        assert_eq!(ops.occurrences[0].state, State::Done);
        assert_eq!(ops.operations[0].state, State::Done);
    }

    #[test]
    fn a_timers_activations_keep_their_result_and_length() {
        let t = timer(vec![
            activation(
                "2026-12-02T03:30:00Z",
                Some("2026-12-02T03:34:00Z"),
                HostTimerResult::Done,
            ),
            activation(
                "2026-12-03T03:30:00Z",
                Some("2026-12-03T03:30:20Z"),
                HostTimerResult::Failed,
            ),
            activation("2026-12-04T03:30:00Z", None, HostTimerResult::Coming),
        ]);
        let ops = Ops::gather(
            &Read {
                timers: vec![("n", &t)],
                ..Read::default()
            },
            window(),
        );
        let seen: Vec<(State, &str)> = ops
            .occurrences
            .iter()
            .map(|o| (o.state, o.words.as_str()))
            .collect();
        assert_eq!(
            seen,
            vec![
                (State::Done, "Done in 4 min"),
                (State::Failed, "Failed: exit 2 in 20 s"),
                (State::Coming, "Will start"),
            ]
        );
        assert_eq!(ops.occurrences[0].end, at("2026-12-02T03:34:00Z"));
        let op = &ops.operations[0];
        assert_eq!(
            (op.name.as_str(), op.state),
            ("landmass-backup", State::Failed)
        );
        assert_eq!(op.when, "*-*-* 05:30:00");
    }

    #[test]
    fn the_nodes_state_is_the_operations_and_a_timer_systemd_named_is_titled_by_its_description() {
        // The node says its last run failed, though its window holds none.
        let mut failed = timer(vec![]);
        failed.state = Some(ProcessState::Failed);
        let mut made = timer(vec![]);
        made.unit = "run-u1.timer".into();
        made.transient = true;
        made.description = "/usr/bin/brain-reindex --all".into();
        made.state = Some(ProcessState::Waiting);
        let mut hidden = made.clone();
        hidden.unit = "run-u2.timer".into();
        hidden.is_private = true;
        let mut named = made.clone();
        named.unit = "run-read.timer".into();
        let ops = Ops::gather(
            &Read {
                timers: vec![("n", &failed), ("n", &made), ("n", &hidden), ("n", &named)],
                ..Read::default()
            },
            window(),
        );
        let mut seen: Vec<_> = ops
            .operations
            .iter()
            .map(|o| (o.key.id.as_str(), o.name.as_str(), o.state))
            .collect();
        seen.sort_by_key(|(id, _, _)| *id);
        assert_eq!(
            seen,
            vec![
                ("landmass-backup.timer", "landmass-backup", State::Failed),
                ("run-read.timer", "run-read", State::Coming),
                (
                    "run-u1.timer",
                    "/usr/bin/brain-reindex --all",
                    State::Coming
                ),
                ("run-u2.timer", "run-u2", State::Coming),
            ]
        );
    }

    #[test]
    fn search_forgives_a_slip_and_kinds_hide_only_their_own() {
        let p = daily();
        let t = timer(vec![]);
        let ops = Ops::gather(
            &Read {
                prompts: vec![("n", &p)],
                timers: vec![("n", &t)],
                ..Read::default()
            },
            window(),
        );
        let names = |q: &str, kinds: &[Kind]| -> Vec<String> {
            ops.shown(q, kinds).iter().map(|o| o.name.clone()).collect()
        };
        assert_eq!(names("standpu", &Kind::ALL), vec!["standup"]);
        assert_eq!(names("backup", &Kind::ALL), vec!["landmass-backup"]);
        assert_eq!(names("", &[Kind::Timer]), vec!["landmass-backup"]);
        assert_eq!(names("", &Kind::ALL).len(), 2);
    }

    /// Whether each day of the week holds a band of the operation `id`.
    fn banded(ops: &Ops, w: &Window, id: &str) -> Vec<bool> {
        w.each_day()
            .into_iter()
            .map(|(from, _)| ops.bands_on(from).any(|b| b.key.id == id))
            .collect()
    }

    #[test]
    fn an_operation_more_often_than_every_two_hours_is_a_band_with_its_failures_marked() {
        let p = prompt(
            r#"{"id":"tsk_3","name":"poll","prompt":"p","targets":[{"session_name":"ops"}],
            "schedule":{"type":"interval","every_minutes":30,"timezone":"UTC"},
            "enabled":true,"paused":false,"next_send":"2026-12-03T12:30:00Z",
            "created_at":"2026-11-01T00:00:00Z","updated_at":"2026-11-01T00:00:00Z",
            "recent_sends":[{"id":"s1","trigger":"schedule","started_at":"2026-12-03T11:30:00Z","finished_at":"2026-12-03T11:30:01Z","status":"error","targets":[]}]}"#,
        );
        let w = window();
        let ops = Ops::gather(
            &Read {
                prompts: vec![("n", &p)],
                ..Read::default()
            },
            w.clone(),
        );
        assert_eq!(
            banded(&ops, &w, "tsk_3"),
            [false, false, false, true, true, true, true]
        );
        let marked: Vec<State> = ops
            .occurrences
            .iter()
            .filter(|o| ops.marked(o))
            .map(|o| o.state)
            .collect();
        assert_eq!(marked, vec![State::Failed]);
        let words: Vec<&str> = ops.bands.iter().map(|b| b.words.as_str()).collect();
        assert_eq!(
            words[..2],
            ["Every 30 minutes · 1 failed", "Every 30 minutes"],
            "Thursday's band counts its failed send"
        );
    }

    #[test]
    fn an_every_minute_prompt_is_a_band_on_every_coming_day_at_a_bounded_cost() {
        // 10,080 sends a week; the cap that used to cut them at 2,000 left
        // the week's last days without a band.
        let p = prompt(
            r#"{"id":"tsk_m","name":"pulse","prompt":"p","targets":[{"session_name":"ops"}],
            "schedule":{"type":"cron","expression":"* * * * *","timezone":"UTC"},
            "enabled":true,"paused":false,"next_send":"2026-12-03T12:01:00Z",
            "created_at":"2026-11-01T00:00:00Z","updated_at":"2026-11-01T00:00:00Z","recent_sends":[]}"#,
        );
        let w = window();
        let ops = Ops::gather(
            &Read {
                prompts: vec![("n", &p)],
                ..Read::default()
            },
            w.clone(),
        );
        // Thursday (now) to Sunday, each with its band; nothing before now.
        assert_eq!(
            banded(&ops, &w, "tsk_m"),
            [false, false, false, true, true, true, true]
        );
        assert!(
            ops.occurrences.is_empty(),
            "a band, not its sends: {}",
            ops.occurrences.len()
        );
    }

    #[test]
    fn a_prompt_is_counted_in_the_calendars_days_not_utcs() {
        // Every quarter hour from 00:00 to 03:45 on Fridays in Helsinki:
        // sixteen in Friday's column, but split eight and eight across
        // two UTC days (Thursday 22:00 UTC onwards), which kept it marks
        // crowding one column.
        let p = prompt(
            r#"{"id":"tsk_h","name":"night","prompt":"p","targets":[{"session_name":"ops"}],
            "schedule":{"type":"cron","expression":"*/15 0-3 * * 5","timezone":"Europe/Helsinki"},
            "enabled":true,"paused":false,"next_send":"2026-12-03T22:00:00Z",
            "created_at":"2026-11-01T00:00:00Z","updated_at":"2026-11-01T00:00:00Z","recent_sends":[]}"#,
        );
        let w = week_in(jiff::tz::TimeZone::get("Europe/Helsinki").unwrap());
        let ops = Ops::gather(
            &Read {
                prompts: vec![("n", &p)],
                ..Read::default()
            },
            w.clone(),
        );
        assert_eq!(
            banded(&ops, &w, "tsk_h"),
            [false, false, false, false, true, false, false],
            "sixteen in one Helsinki day"
        );
        assert!(ops.occurrences.is_empty(), "a band, no marks");
    }

    #[test]
    fn an_interval_keeps_its_time_of_day_from_day_to_day() {
        // Daily from Thursday 15:00, the node says; and every two hours
        // from 13:07, which is marks, not a band.
        let p = |id: &str, every: u32, next: &str| {
            prompt(&format!(
                r#"{{"id":"{id}","name":"{id}","prompt":"p","targets":[{{"session_name":"ops"}}],
                "schedule":{{"type":"interval","every_minutes":{every},"timezone":"UTC"}},
                "enabled":true,"paused":false,"next_send":"{next}",
                "created_at":"2026-11-01T00:00:00Z","updated_at":"2026-11-01T00:00:00Z","recent_sends":[]}}"#
            ))
        };
        let (daily, two) = (
            p("tsk_d", 1440, "2026-12-03T15:00:00Z"),
            p("tsk_t", 120, "2026-12-03T13:07:00Z"),
        );
        let ops = Ops::gather(
            &Read {
                prompts: vec![("n", &daily), ("n", &two)],
                ..Read::default()
            },
            window(),
        );
        let times = |id: &str| -> Vec<String> {
            ops.occurrences
                .iter()
                .filter(|o| o.key.id == id)
                .map(|o| o.start.strftime("%a %H:%M").to_string())
                .collect()
        };
        assert_eq!(
            times("tsk_d"),
            ["Thu 15:00", "Fri 15:00", "Sat 15:00", "Sun 15:00"]
        );
        let two = times("tsk_t");
        assert_eq!(two.len(), 6 + 12 * 3, "Thursday from 13:07, then every day");
        assert!(two.iter().all(|t| t.ends_with(":07")), "{two:?}");
        assert!(ops.bands.is_empty());
    }

    #[test]
    fn a_timers_frequent_day_is_a_band_with_its_counts_and_a_listed_day_marks() {
        // The node says Thursday is frequent: 286 done, 2 failed, and
        // lists its failures and its newest; Friday it lists both times.
        let mut t = timer(vec![
            activation("2026-12-04T09:00:00Z", None, HostTimerResult::Coming),
            activation("2026-12-04T21:00:00Z", None, HostTimerResult::Coming),
        ]);
        let ms = |text: &str| at(text).as_millisecond() as u64;
        t.days.insert(
            0,
            HostTimerDay {
                start: ms("2026-12-03T00:00:00Z"),
                done: 286,
                failed: 2,
                frequent: true,
                activations: vec![
                    activation(
                        "2026-12-03T04:00:00Z",
                        Some("2026-12-03T04:00:05Z"),
                        HostTimerResult::Failed,
                    ),
                    activation(
                        "2026-12-03T09:00:00Z",
                        Some("2026-12-03T09:00:05Z"),
                        HostTimerResult::Failed,
                    ),
                    activation(
                        "2026-12-03T11:55:00Z",
                        Some("2026-12-03T11:55:05Z"),
                        HostTimerResult::Done,
                    ),
                ],
            },
        );
        let w = window();
        let ops = Ops::gather(
            &Read {
                timers: vec![("n", &t)],
                ..Read::default()
            },
            w.clone(),
        );
        assert_eq!(
            banded(&ops, &w, "landmass-backup.timer"),
            [false, false, false, true, false, false, false]
        );
        let band = &ops.bands[0];
        assert_eq!(band.words, "*-*-* 05:30:00 · 286 done · 2 failed");
        assert_eq!((band.failed, band.failures_listed), (2, 2));
        let marked: Vec<(String, State)> = ops
            .occurrences
            .iter()
            .filter(|o| ops.marked(o))
            .map(|o| (o.start.strftime("%a %H:%M").to_string(), o.state))
            .collect();
        assert_eq!(
            marked,
            [
                ("Thu 04:00".into(), State::Failed),
                ("Thu 09:00".into(), State::Failed),
                ("Fri 09:00".into(), State::Coming),
                ("Fri 21:00".into(), State::Coming),
            ],
            "the frequent day's failures and the listed day's every time"
        );
        assert_eq!(
            ops.operations[0].state,
            State::Coming,
            "its newest, after the failures, ended well"
        );
    }
}
