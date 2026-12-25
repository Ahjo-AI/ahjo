//! Units that failed or were restarted, from the user's and the system's
//! journal, and the machine's boots, from the journal's list of boots.
//!
//! Only the lines systemd's catalog marks as a unit failing, its main
//! process exiting badly and its restart being scheduled are read, by
//! their message ids and the window's times. The lines of one run of a
//! unit (its invocation id) are one event: a failure that systemd answers
//! with a restart is one restart, not a failure and a restart. Only
//! systemd's own lines are read, so no program can log one as if it were
//! systemd's. No scope is read: systemd never restarts one, a heavy job's
//! is Host's records' to tell ([`super::records`]), which know whose it
//! is, and the rest are a terminal's or a command's, which come and go.

use std::collections::{BTreeMap, BTreeSet};

use ahjo_host_contract::{
    Process, ProcessManager,
    events::{EventSourceRead, MachineEvent, MachineEventKind, MachineEventSource},
};
use serde::Deserialize;

use super::{Read, Window, row_of, span, whose};
use crate::host::processes::{Processes, name_of, private::Private};
use crate::host::units::{
    self, Manager,
    journal::{journal_line, message},
};

/// The message ids read: a unit failed, its main process exited badly,
/// systemd scheduled its restart.
const MESSAGES: [&str; 3] = [message::FAILED, message::EXITED, message::RESTART];

/// How much earlier than the window the journal is read, so that a run
/// whose first line is just before it is still seen as one and left out
/// whole, and a run is told the same way whatever window reads it.
const MARGIN: u64 = 3_600_000;

/// Whether `unit` is a scope: a group of processes something else
/// started, which systemd neither starts nor restarts.
fn is_scope(unit: &str) -> bool {
    unit.ends_with(".scope")
}

/// One of the two journals.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Scope {
    User,
    System,
}

impl Scope {
    fn manager(self) -> Manager {
        match self {
            Scope::User => Manager::Own,
            Scope::System => Manager::System,
        }
    }

    fn process_manager(self) -> ProcessManager {
        match self {
            Scope::User => ProcessManager::User,
            Scope::System => ProcessManager::System,
        }
    }

    /// The arguments that pick the journal: `--user` is said by the call
    /// for the user's manager, and `--system` here, as without it a user
    /// who may not read the system's journal is shown nothing as if there
    /// were nothing.
    fn picks(self) -> &'static [&'static str] {
        match self {
            Scope::User => &[],
            Scope::System => &["--system"],
        }
    }

    /// The match for systemd's own lines in this journal: the system
    /// manager is process 1, the user's runs as its `init.scope`.
    fn systemds(self) -> &'static str {
        match self {
            Scope::User => "_SYSTEMD_USER_UNIT=init.scope",
            Scope::System => "_PID=1",
        }
    }

    /// The fields naming the unit and its run in this journal.
    fn fields(self) -> (&'static str, &'static str) {
        match self {
            Scope::User => ("USER_UNIT", "USER_INVOCATION_ID"),
            Scope::System => ("UNIT", "INVOCATION_ID"),
        }
    }

    fn word(self) -> &'static str {
        match self {
            Scope::User => "the user's journal",
            Scope::System => "the system's journal",
        }
    }
}

/// One run of a unit that went wrong, from its lines.
#[derive(Clone, Debug, Default, PartialEq)]
struct Occurrence {
    unit: String,
    /// Its first line's cursor and time.
    cursor: String,
    at: u64,
    failed: bool,
    restarted: bool,
    /// systemd's result: `exit-code`, `signal`, `oom-kill`.
    result: Option<String>,
    /// The restart counter systemd gave the restart.
    restarts: Option<u32>,
    /// What systemd said, line by line, oldest first.
    said: Vec<String>,
}

/// What the journal gave, before the units are matched to the process
/// list and told private or not.
pub(super) struct Journal {
    window: Window,
    units: bool,
    boots: bool,
    /// Each journal's runs that went wrong, or why it was not read.
    occurrences: Vec<(Scope, Result<Vec<Occurrence>, String>)>,
    /// Each journal's list of boots, or why it was not read.
    lists: Vec<(Scope, Result<Vec<Boot>, String>)>,
}

/// One boot as `journalctl --list-boots` gives it, times in µs.
#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Boot {
    boot_id: String,
    first_entry: u64,
    last_entry: u64,
}

/// Reads the journals for `window`: their runs that went wrong when
/// `units` is asked, and their lists of boots, which say how far back
/// each reaches, when `units` or `boots` is.
pub(super) async fn read(window: Window, units: bool, boots: bool) -> Journal {
    let scopes = [Scope::User, Scope::System];
    let (lists, occurrences) = tokio::join!(
        async {
            match units || boots {
                true => {
                    futures_util::future::join_all(
                        scopes.map(|s| async move { (s, boots_of(s).await) }),
                    )
                    .await
                }
                false => vec![],
            }
        },
        async {
            match units {
                true => {
                    futures_util::future::join_all(
                        scopes.map(|s| async move { (s, runs(s, window).await) }),
                    )
                    .await
                }
                false => vec![],
            }
        },
    );
    Journal {
        window,
        units,
        boots,
        occurrences,
        lists,
    }
}

async fn call(scope: Scope, args: &[&str]) -> Result<String, String> {
    let mut all: Vec<&str> = scope.picks().to_vec();
    all.extend(args);
    let c = units::call(&scope.manager(), "journalctl", &all)?;
    Ok(units::read(c, "journalctl", units::SYSTEMCTL).await?.0)
}

async fn boots_of(scope: Scope) -> Result<Vec<Boot>, String> {
    let out = call(scope, &["--list-boots", "--output=json", "--no-pager"]).await?;
    serde_json::from_str(&out).map_err(|e| format!("the list of boots does not read: {e}"))
}

/// The runs that began in `window` of `scope`'s units that failed or
/// were restarted.
async fn runs(scope: Scope, window: Window) -> Result<Vec<Occurrence>, String> {
    let (unit_field, invocation_field) = scope.fields();
    let since = format!("--since=@{}", window.from.saturating_sub(MARGIN) / 1000);
    let until = format!(
        "--until=@{}",
        window.until.saturating_add(MARGIN).div_ceil(1000)
    );
    let fields = format!(
        "--output-fields=MESSAGE_ID,MESSAGE,{unit_field},{invocation_field},UNIT_RESULT,N_RESTARTS"
    );
    let ids: Vec<String> = MESSAGES
        .iter()
        .map(|id| format!("MESSAGE_ID={id}"))
        .collect();
    let mut args = vec![
        "--output=json",
        "--no-pager",
        since.as_str(),
        until.as_str(),
        fields.as_str(),
    ];
    args.extend(ids.iter().map(String::as_str));
    args.push(scope.systemds());
    let out = call(scope, &args).await?;
    let mut runs = occurrences(&out, unit_field, invocation_field);
    runs.retain(|o| window.holds(o.at));
    Ok(runs)
}

/// The journal's lines (`--output=json`) as runs that went wrong, oldest
/// first. Lines with no unit are not a unit's; a line with no invocation
/// id is a run of its own. A scope is not read here.
fn occurrences(out: &str, unit_field: &str, invocation_field: &str) -> Vec<Occurrence> {
    let mut runs: BTreeMap<(String, String), Occurrence> = BTreeMap::new();
    for line in out.lines() {
        let Ok(entry) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let field = |name: &str| entry[name].as_str();
        let (Some(unit), Some(cursor), Some(id)) =
            (field(unit_field), field("__CURSOR"), field("MESSAGE_ID"))
        else {
            continue;
        };
        if is_scope(unit) {
            continue;
        }
        let Some(at) = field("__REALTIME_TIMESTAMP").and_then(|t| t.parse::<u64>().ok()) else {
            continue;
        };
        let at = at / 1000;
        let run = field(invocation_field).unwrap_or(cursor);
        let one = runs
            .entry((unit.to_owned(), run.to_owned()))
            .or_insert_with(|| Occurrence {
                unit: unit.to_owned(),
                cursor: cursor.to_owned(),
                at,
                ..Occurrence::default()
            });
        if at < one.at {
            (one.at, one.cursor) = (at, cursor.to_owned());
        }
        match id {
            message::FAILED => {
                one.failed = true;
                one.result = field("UNIT_RESULT")
                    .map(str::to_owned)
                    .or(one.result.take());
            }
            message::RESTART => {
                one.restarted = true;
                one.restarts = field("N_RESTARTS").and_then(|n| n.parse().ok());
            }
            _ => {}
        }
        if let Some(said) = journal_line(line) {
            one.said.push(said.text);
        }
    }
    let mut out: Vec<Occurrence> = runs
        .into_values()
        .filter(|o| o.failed || o.restarted)
        .collect();
    out.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.cursor.cmp(&b.cursor)));
    out
}

impl Journal {
    /// The events: each run that went wrong, named by its process list's
    /// row where it has one, and the boots; with how far back each
    /// source reaches.
    pub(super) async fn into_events(self, processes: &Processes, rows: &[Process]) -> Vec<Read> {
        let mut reads = Vec::new();
        let oldest = |scope: Scope| {
            self.lists
                .iter()
                .find(|(s, _)| *s == scope)
                .and_then(|(_, list)| list.as_ref().ok())
                .and_then(|list| list.iter().map(|b| b.first_entry / 1000).min())
        };
        if self.units {
            // What systemd said of a public unit can still name a private
            // workspace: those words are hidden.
            let hidden = processes.hidden_in_logs().await;
            let mut events = Vec::new();
            let mut not_read = Vec::new();
            let mut reaches = Vec::new();
            for (scope, read) in &self.occurrences {
                match read {
                    Ok(runs) => {
                        let names: BTreeSet<&str> = runs.iter().map(|o| o.unit.as_str()).collect();
                        let names: Vec<&str> = names.into_iter().collect();
                        let private = processes.private_units(&scope.manager(), &names).await;
                        events.extend(runs.iter().map(|o| {
                            let is_private = private.as_ref().map_or(true, |p| p.contains(&o.unit));
                            event(*scope, o, rows, is_private, &hidden)
                        }));
                        // Each journal reaches as far as its own list of
                        // boots goes back.
                        match oldest(*scope) {
                            Some(at) => reaches.push(at),
                            None => not_read.push(format!(
                                "how far back {} reaches could not be read",
                                scope.word()
                            )),
                        }
                    }
                    Err(e) => not_read.push(format!("{}: {e}", scope.word())),
                }
            }
            if !events.is_empty() {
                not_read.extend(hidden.sessions_unread());
            }
            reads.push(Read {
                events,
                source: EventSourceRead {
                    source: MachineEventSource::SystemdJournal,
                    // The journals read hold all from the later of their starts.
                    holds_from: self.window.short(reaches.into_iter().max()),
                    not_read: (!not_read.is_empty()).then(|| not_read.join("; ")),
                },
            });
        }
        if self.boots {
            reads.push(self.boots());
        }
        reads
    }

    /// The machine's boots, from both journals' lists.
    fn boots(&self) -> Read {
        let mut boots: BTreeMap<&str, (u64, u64)> = BTreeMap::new();
        let mut not_read = Vec::new();
        for (scope, list) in &self.lists {
            match list {
                Ok(list) => {
                    for b in list {
                        let (first, last) = boots
                            .entry(b.boot_id.as_str())
                            .or_insert((b.first_entry, b.last_entry));
                        *first = (*first).min(b.first_entry);
                        *last = (*last).max(b.last_entry);
                    }
                }
                Err(e) => not_read.push(format!("{}: {e}", scope.word())),
            }
        }
        if boots.is_empty() && not_read.len() == self.lists.len() {
            return Read::not_read(MachineEventSource::BootList, not_read.join("; "));
        }
        let mut boots: Vec<(&str, u64, u64)> = boots
            .into_iter()
            .map(|(id, (first, last))| (id, first / 1000, last / 1000))
            .collect();
        boots.sort_by_key(|b| b.1);
        let oldest = boots.first().map(|b| b.1);
        let newest = boots.last().map(|b| b.0);
        // The oldest boot the journal keeps may have begun before its
        // first line: what came before was rotated away, so its first line
        // is not its start.
        let events = boots
            .iter()
            .skip(1)
            .map(|&(id, first, last)| {
                let short: String = id.chars().take(8).collect();
                let lasted = match Some(id) == newest {
                    true => "It is the boot running now.".to_owned(),
                    false => format!("It ran {}, to its last journal line.", span(last - first)),
                };
                MachineEvent {
                    id: format!("boot:{id}"),
                    source: MachineEventSource::BootList,
                    at: first,
                    kind: MachineEventKind::Boot,
                    unit: None,
                    manager: None,
                    process: None,
                    owner: None,
                    text: format!("The machine started (boot {short})"),
                    detail: format!("The machine started: boot {id}. {lasted}"),
                    is_private: false,
                }
            })
            .collect();
        Read {
            events,
            source: EventSourceRead {
                source: MachineEventSource::BootList,
                holds_from: self.window.short(oldest),
                not_read: (!not_read.is_empty()).then(|| not_read.join("; ")),
            },
        }
    }
}

/// The event for one run that went wrong. A private workspace's unit is
/// named with its state, and nothing it or systemd logged of it; what
/// systemd logged of another says nothing of a private workspace
/// ([`Private::scrub_log`]).
fn event(
    scope: Scope,
    o: &Occurrence,
    rows: &[Process],
    is_private: bool,
    hidden: &Private,
) -> MachineEvent {
    let manager = scope.process_manager();
    let row = row_of(rows, &manager, &o.unit);
    let name = row.map_or_else(|| name_of(&o.unit), |r| r.name.clone());
    let kind = match o.restarted {
        true => MachineEventKind::Restart,
        false => MachineEventKind::Failure,
    };
    let state = match (o.failed, o.restarted) {
        (true, true) => "failed and was restarted",
        (false, true) => "was restarted",
        _ => "failed",
    };
    let of = format!("{} of {} systemd", o.unit, whose(&manager));
    let (text, detail) = match is_private {
        true => (
            format!("{name} {state}"),
            format!(
                "{of} {state}. It is a private workspace's unit (or that could not be told): \
                 what it logged is not shown."
            ),
        ),
        false => {
            // The row names the result only where it says more than that
            // the run failed; the detail tells how it ended.
            let text = match (o.failed, o.restarted, telling(o.result.as_deref())) {
                (true, true, Some(word)) => format!("{name} failed ({word}) and was restarted"),
                (true, true, None) => format!("{name} failed and was restarted"),
                (_, true, _) => format!("{name} {state}"),
                (_, _, Some(word)) => format!("{name} failed: {word}"),
                _ => format!("{name} failed"),
            };
            let count = o
                .restarts
                .map(|n| format!(" It was restart {n} in a row."))
                .unwrap_or_default();
            // How it ended, said once and plainly; systemd's own lines
            // only where they add to that.
            let how = plain(o).map(|how| format!(" {how}.")).unwrap_or_default();
            let rest: Vec<String> = (o.said.iter())
                .filter(|l| !routine(l))
                .map(|l| hidden.scrub_log(l))
                .collect();
            let said = match rest.is_empty() {
                true => String::new(),
                false => format!(" systemd also said: {}", rest.join(" ")),
            };
            (text, format!("{of} {state}.{how}{count}{said}"))
        }
    };
    MachineEvent {
        id: format!("journal:{}", o.cursor),
        source: MachineEventSource::SystemdJournal,
        at: o.at,
        kind,
        unit: Some(o.unit.clone()),
        manager: Some(manager.clone()),
        process: row.map(|r| r.id.clone()),
        // A private workspace's unit is told by its name and state alone,
        // as the setup's history and the records tell theirs.
        owner: row.and_then(|r| r.owner.clone()).filter(|_| !is_private),
        text,
        detail,
        is_private,
    }
}

/// How a run ended, in words: `Exited with status 1`, `Killed by
/// SIGKILL`, from systemd's line on its main process, else its result.
fn plain(o: &Occurrence) -> Option<String> {
    let status = |line: &str, code: &str| {
        let rest = line.split(&format!("code={code}, status=")).nth(1)?;
        Some(rest.trim_end_matches('.').to_owned())
    };
    for line in &o.said {
        if let Some(s) = status(line, "exited") {
            let n = s.split('/').next().unwrap_or(&s);
            return Some(format!("Exited with status {n}"));
        }
        for (code, words) in [("killed", "Killed by"), ("dumped", "Dumped core on")] {
            if let Some(s) = status(line, code) {
                let signal = s.split('/').nth(1).unwrap_or(&s);
                return Some(format!("{words} SIG{signal}"));
            }
        }
    }
    let words = match o.result.as_deref()? {
        "signal" => "Killed by a signal",
        "core-dump" => "Dumped core",
        "oom-kill" => "Killed for running out of memory",
        "timeout" => "Timed out",
        "watchdog" => "Stopped by its watchdog",
        "start-limit-hit" => "Started too often in a row to start again",
        "resources" => "Could not get what it needs to start",
        "exit-code" => "Exited with an error",
        _ => return None,
    };
    Some(words.to_owned())
}

/// A result's word for the row, where it says more than that the run
/// failed: `killed for memory`, `timed out`. None for a plain failure.
pub(super) fn telling(result: Option<&str>) -> Option<&'static str> {
    Some(match result? {
        "signal" => "killed",
        "core-dump" => "dumped core",
        "oom-kill" => "killed for memory",
        "timeout" => "timed out",
        "watchdog" => "stopped by its watchdog",
        "start-limit-hit" => "started too often",
        "resources" => "could not start",
        _ => return None,
    })
}

/// Whether systemd's line only says what [`plain`] and the event say
/// already: how its process ended, its result, its restart, its cost.
fn routine(line: &str) -> bool {
    [
        "Main process exited",
        "Failed with result",
        "Scheduled restart job",
        "Consumed ",
        "Deactivated successfully",
        "Failed to start",
        "Start request repeated too quickly",
        "Unit entered failed state",
    ]
    .iter()
    .any(|routine| line.contains(routine))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn line(
        cursor: &str,
        at: u64,
        id: &str,
        unit: &str,
        run: &str,
        more: serde_json::Value,
    ) -> String {
        let mut e = json!({
            "__CURSOR": cursor,
            "__REALTIME_TIMESTAMP": (at * 1000).to_string(),
            "MESSAGE_ID": id,
            "USER_UNIT": unit,
            "USER_INVOCATION_ID": run,
            "MESSAGE": format!("{unit}: line {cursor}"),
        });
        e.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        e.to_string()
    }

    #[test]
    fn how_a_run_ended_is_said_once_and_plainly() {
        let run = |said: &[&str], result: Option<&str>| Occurrence {
            said: said.iter().map(|l| l.to_string()).collect(),
            result: result.map(str::to_owned),
            ..Occurrence::default()
        };
        let exited = run(
            &[
                "x.service: Main process exited, code=exited, status=1/FAILURE",
                "x.service: Failed with result 'exit-code'.",
            ],
            Some("exit-code"),
        );
        assert_eq!(plain(&exited).as_deref(), Some("Exited with status 1"));
        assert!(exited.said.iter().all(|l| routine(l)));
        let killed = run(
            &["x.service: Main process exited, code=killed, status=9/KILL"],
            Some("signal"),
        );
        assert_eq!(plain(&killed).as_deref(), Some("Killed by SIGKILL"));
        let oom = run(&[], Some("oom-kill"));
        assert_eq!(
            plain(&oom).as_deref(),
            Some("Killed for running out of memory")
        );
        assert!(!routine("x.service: cannot open the database"));
    }

    #[test]
    fn a_private_units_event_names_no_owner() {
        let row: Process = serde_json::from_value(json!({
            "id": "user/desk@hideaway.service",
            "manager": "user",
            "unit": "desk@hideaway.service",
            "name": "hideaway desk",
            "kind": "service",
            "owner": "hideaway-project",
            "state": "failed",
            "controllable": true,
        }))
        .unwrap();
        let o = Occurrence {
            unit: "desk@hideaway.service".into(),
            cursor: "c1".into(),
            failed: true,
            said: vec!["desk@hideaway.service: cannot open /hideaway/notes".into()],
            ..Occurrence::default()
        };
        let rows = [row];
        let hidden = Private::of_roots(vec!["/hideaway".into()]);
        let told = event(Scope::User, &o, &rows, true, &hidden);
        assert_eq!(told.owner, None);
        assert!(!told.detail.contains("cannot open"), "{}", told.detail);
        // The same unit, were it not private, is told with its owner, and
        // what systemd said of it names no private workspace.
        let open = event(Scope::User, &o, &rows, false, &hidden);
        assert_eq!(open.owner.as_deref(), Some("hideaway-project"));
        assert!(
            open.detail
                .ends_with("systemd also said: [private] cannot open [private]"),
            "{}",
            open.detail
        );
    }

    #[test]
    fn a_run_is_one_occurrence_whatever_lines_it_logged() {
        let out = [
            line("c1", 1000, message::EXITED, "web.service", "a", json!({})),
            line(
                "c2",
                1001,
                message::FAILED,
                "web.service",
                "a",
                json!({"UNIT_RESULT": "exit-code"}),
            ),
            line(
                "c3",
                1100,
                message::RESTART,
                "web.service",
                "a",
                json!({"N_RESTARTS": "2"}),
            ),
            line(
                "c4",
                2000,
                message::FAILED,
                "backup.service",
                "b",
                json!({"UNIT_RESULT": "signal"}),
            ),
            // Exited badly and never failed or restarted: not an event.
            line("c5", 3000, message::EXITED, "quiet.service", "c", json!({})),
        ]
        .join("\n");
        let runs = occurrences(&out, "USER_UNIT", "USER_INVOCATION_ID");
        let seen: Vec<_> = runs
            .iter()
            .map(|o| {
                (
                    o.cursor.as_str(),
                    o.at,
                    o.failed,
                    o.restarted,
                    o.result.as_deref(),
                    o.restarts,
                    o.said.len(),
                )
            })
            .collect();
        assert_eq!(
            seen,
            [
                ("c1", 1000, true, true, Some("exit-code"), Some(2), 3),
                ("c4", 2000, true, false, Some("signal"), None, 1),
            ]
        );
    }
}
