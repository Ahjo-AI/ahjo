//! Each node's processes as last read, and CHROTE's rules for showing a
//! change: a row says what was asked ("starting…") until the node answers,
//! and a failure stays in systemd's words until the next action on that
//! row.
//!
//! An action whose end is not known (the node said `unconfirmed`, or did
//! not answer in time) or that left its process moving is followed: that
//! one process is read again a few times, further apart each time, until
//! it settles. One that has not settled by then says so and is left to
//! Refresh. Nothing is read on a timer otherwise.

use std::collections::{BTreeMap, HashMap};

use ahjo_core::Error;
use ahjo_host_contract::commands::{ProcessActed, ProcessShown, ProcessesListed};
use ahjo_host_contract::{DISTRIBUTION, Outcome, SERVICE_UNCONFIRMED};
pub use ahjo_host_contract::{Process, ProcessKind, ProcessState};

/// How long after an action, or the read before, each follow-up read waits;
/// the row is left to Refresh after the last.
pub const FOLLOW: [u64; 5] = [1_000, 2_000, 4_000, 8_000, 16_000];

/// What the app knows of how an action ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Ended {
    /// It did as told and the process has settled where the change aims.
    Done,
    /// It did as told, but the process settled elsewhere (a unit that
    /// failed as it started): the row shows that, and nothing claims the
    /// change.
    Elsewhere,
    /// systemd's words.
    Failed(String),
    /// Not known yet, or the process is still moving: read it again.
    Follow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Start,
    Stop,
    Restart,
}

impl Change {
    pub fn verb(self) -> &'static str {
        match self {
            Change::Start => "start",
            Change::Stop => "stop",
            Change::Restart => "restart",
        }
    }
    /// The action's name where it is offered: a timer's or path unit's
    /// start runs its job now.
    pub fn label(self, kind: ProcessKind) -> &'static str {
        match (self, kind) {
            (Change::Start, ProcessKind::Timer | ProcessKind::Path) => "Run now",
            (Change::Start, _) => "Start",
            (Change::Stop, ProcessKind::Timer | ProcessKind::Path) => "Stop this run",
            (Change::Stop, _) => "Stop",
            (Change::Restart, _) => "Restart",
        }
    }
    /// What the row says while the change runs.
    pub fn word(self) -> &'static str {
        match self {
            Change::Start => "starting…",
            Change::Stop => "stopping…",
            Change::Restart => "restarting…",
        }
    }
    /// Whether `p` has settled where the change aims: a stopped service
    /// after a stop; after a start, one that runs or, for a timer's or
    /// path unit's job, that ran and is waiting again.
    fn reached(self, p: &Process) -> bool {
        use ProcessState::*;
        match self {
            Change::Stop => !matches!(p.state, Running | Starting | Stopping | Failed),
            Change::Start | Change::Restart => {
                matches!(p.state, Running | Waiting | Watching)
            }
        }
    }
}

/// The actions a process offers in its state, the one most wanted first: a
/// running service restarts or stops, a failed or stopped one starts; a
/// timer or path unit runs its job now, or stops the run under way. One the
/// node does not control, or that is changing, offers none; one that holds
/// sessions or runs the node never stops.
pub fn actions(p: &Process) -> Vec<Change> {
    use ProcessState::*;
    if !p.controllable {
        return vec![];
    }
    let looping = p.sub == "auto-restart";
    let mut out = match (p.kind, p.state) {
        (ProcessKind::Service, Running) => vec![Change::Restart, Change::Stop],
        // Stopping is what ends the restarts of one that keeps dying.
        (ProcessKind::Service, Failed) if looping => vec![Change::Start, Change::Stop],
        (ProcessKind::Service, Failed | Stopped) => vec![Change::Start],
        (ProcessKind::Timer | ProcessKind::Path, Running) => vec![Change::Stop],
        (ProcessKind::Timer | ProcessKind::Path, Waiting | Watching | Failed | Stopped) => {
            vec![Change::Start]
        }
        _ => vec![],
    };
    if !p.stoppable() {
        out.retain(|c| *c == Change::Start);
    }
    out
}

/// One node's processes as last read.
#[derive(Default)]
pub struct NodeProcesses {
    pub list: Option<Vec<Process>>,
    /// What the node could not read, in its words (one manager's units).
    pub errors: Vec<String>,
    /// Why the last read failed, in the node's words.
    pub error: Option<String>,
    pub reading: bool,
    /// Another read was requested while the current one was in flight.
    pub reread: bool,
    /// When the last read landed, Unix ms.
    pub read_at: Option<u64>,
    /// Rows whose change runs, until the node answers.
    pub changing: HashMap<String, Change>,
    /// A row's last failure, until the next action on it.
    pub failures: HashMap<String, String>,
    /// Rows whose action's end is not known yet, and what the row says
    /// meanwhile; cleared when a read finds the process settled.
    pub unsettled: HashMap<String, String>,
}

#[derive(Default)]
pub struct Processes {
    pub nodes: BTreeMap<String, NodeProcesses>,
}

impl Processes {
    pub fn process(&self, node: &str, id: &str) -> Option<&Process> {
        self.nodes.get(node)?.row(id)
    }

    /// The process whose work `id` is: its own row, or the timer's or path
    /// unit's whose service it is (`system/backup.service`, shown as
    /// `system/backup.timer`), as `service read` finds it.
    pub fn working(&self, node: &str, id: &str) -> Option<&Process> {
        let rows = self.nodes.get(node)?;
        rows.row(id).or_else(|| {
            rows.list.iter().flatten().find(|p| {
                p.starts
                    .as_ref()
                    .is_some_and(|s| ahjo_host_contract::process_id(&p.manager, s) == id)
            })
        })
    }
}

/// Whether a process needs the user: failed by its last run.
pub fn failing(p: &Process) -> bool {
    p.state == ProcessState::Failed
}

/// A state as a row says it: a failed one that systemd keeps restarting
/// says so.
pub fn state_word(p: &Process) -> &'static str {
    if p.state == ProcessState::Failed && p.sub == "auto-restart" {
        "keeps restarting"
    } else {
        p.state.word()
    }
}

/// Memory as a row has room for: `0.18 GB`, `24 MB`.
pub fn memory(bytes: u64) -> String {
    const MB: f64 = 1e6;
    let b = bytes as f64;
    if b >= 100. * MB {
        format!("{:.2} GB", b / 1e9)
    } else {
        format!("{:.0} MB", (b / MB).max(1.))
    }
}

/// The cards a node's processes stand in: one for each owner, the
/// processes no project owns together, and the Windows side's last.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Card {
    Owner(String),
    Unknown,
    Windows,
}

impl Card {
    pub fn of(p: &Process) -> Card {
        match (&p.kind, &p.owner) {
            (ProcessKind::Windows, _) => Card::Windows,
            (_, Some(owner)) => Card::Owner(owner.clone()),
            (_, None) => Card::Unknown,
        }
    }

    pub fn title(&self) -> String {
        match self {
            Card::Owner(owner) if owner == DISTRIBUTION => "System".into(),
            Card::Owner(owner) => owner.clone(),
            Card::Unknown => "Owner not known".into(),
            Card::Windows => "Windows side".into(),
        }
    }

    pub fn key(&self) -> String {
        match self {
            Card::Owner(owner) => format!("owner-{owner}"),
            Card::Unknown => "unknown".into(),
            Card::Windows => "windows".into(),
        }
    }
}

/// A card and its rows: those shown, failing first and then by name, and
/// those set up but off, folded under them.
pub struct Grouped<'a> {
    pub card: Card,
    pub shown: Vec<&'a Process>,
    pub off: Vec<&'a Process>,
}

impl Grouped<'_> {
    pub fn failing(&self) -> usize {
        self.shown.iter().filter(|p| failing(p)).count()
    }
}

/// A node's cards in the page's order: one with a failing process first,
/// then the larger, then by name; the owner not known and the Windows side
/// last.
pub fn cards(list: &[Process]) -> Vec<Grouped<'_>> {
    let mut by: BTreeMap<Card, Vec<&Process>> = BTreeMap::new();
    for p in list {
        by.entry(Card::of(p)).or_default().push(p);
    }
    let mut out: Vec<Grouped> = by
        .into_iter()
        .map(|(card, mut rows)| {
            rows.sort_by_key(|p| (!failing(p), p.name.to_lowercase()));
            let (off, shown) = rows.into_iter().partition(|p| p.off);
            Grouped { card, shown, off }
        })
        .collect();
    out.sort_by_key(|g| {
        let last = match g.card {
            Card::Owner(_) => 0,
            Card::Unknown => 1,
            Card::Windows => 2,
        };
        (
            last,
            g.failing() == 0,
            std::cmp::Reverse(g.shown.len()),
            g.card.title().to_lowercase(),
        )
    });
    out
}

impl NodeProcesses {
    /// A list read landed, or the node refused it.
    pub fn listed(&mut self, answer: Result<ProcessesListed, Error>, now: u64) {
        self.reading = false;
        match answer {
            Ok(l) => {
                self.unsettled
                    .retain(|id, _| l.processes.iter().any(|p| p.id == *id && p.state.moving()));
                self.list = Some(l.processes);
                self.errors = l.errors;
                self.error = None;
                self.read_at = Some(now);
            }
            Err(error) => self.error = Some(error.message),
        }
    }

    /// The state shown for a row: the change asked for while it runs.
    pub fn shown(&self, p: &Process) -> &'static str {
        match self.changing.get(&p.id) {
            Some(c) => c.word(),
            None => state_word(p),
        }
    }

    /// An action answered: the row takes the node's read of it. A node
    /// that did not answer in time may still be acting.
    pub fn answered(
        &mut self,
        id: &str,
        change: Change,
        answer: Result<ProcessActed, Error>,
    ) -> Ended {
        self.changing.remove(id);
        let ended = match answer {
            Err(error) if error.code == "unanswered" => {
                self.unsettled.insert(
                    id.into(),
                    format!(
                        "The node did not answer the {}; reading it again.",
                        change.verb()
                    ),
                );
                Ended::Follow
            }
            Err(error) if error.code == SERVICE_UNCONFIRMED => {
                self.unsettled.insert(id.into(), error.message);
                Ended::Follow
            }
            Err(error) => Ended::Failed(error.message),
            Ok(answer) => {
                self.put(answer.process);
                if answer.outcome == Outcome::Unconfirmed {
                    self.unsettled.insert(id.into(), answer.errors.join("; "));
                    Ended::Follow
                } else if !answer.errors.is_empty() {
                    Ended::Failed(answer.errors.join("; "))
                } else if self.moving(id) {
                    Ended::Follow
                } else if self.row(id).is_some_and(|p| change.reached(p)) {
                    Ended::Done
                } else {
                    Ended::Elsewhere
                }
            }
        };
        match &ended {
            Ended::Failed(f) => {
                self.failures.insert(id.to_string(), f.clone());
            }
            _ => {
                self.failures.remove(id);
            }
        }
        ended
    }

    /// A follow-up read of one process landed. Returns whether to read it
    /// again: it is still moving, or the read failed, and `last` is not
    /// set. After the last read the row says what it last knew, as of `at`.
    pub fn followed(
        &mut self,
        id: &str,
        answer: Result<ProcessShown, Error>,
        last: bool,
        at: &str,
    ) -> bool {
        let error = match answer {
            Ok(answer) => {
                self.put(answer.process);
                if !self.moving(id) {
                    self.unsettled.remove(id);
                    return false;
                }
                None
            }
            Err(error) => Some(error.message),
        };
        if !last {
            return true;
        }
        let note = match error {
            None => format!(
                "Still {} at {at}; Refresh reads it again.",
                self.row(id).map_or("moving", |p| p.state.word())
            ),
            Some(error) => format!("Not read since the action ({error}); Refresh reads it again."),
        };
        self.unsettled.insert(id.into(), note);
        false
    }

    pub fn row(&self, id: &str) -> Option<&Process> {
        self.list.iter().flatten().find(|r| r.id == id)
    }

    /// The process named by its id, or the one a unit is part of: a
    /// timer's service, as another page knows it, is its timer's row.
    pub fn owner(&self, id_or_unit: &str) -> Option<&Process> {
        self.row(id_or_unit).or_else(|| {
            self.list.iter().flatten().find(|p| {
                p.kind != ProcessKind::Windows
                    && (p.unit == id_or_unit || p.starts.as_deref() == Some(id_or_unit))
            })
        })
    }

    fn moving(&self, id: &str) -> bool {
        self.row(id).is_some_and(|p| p.state.moving())
    }

    fn put(&mut self, p: Process) {
        if let Some(list) = &mut self.list
            && let Some(row) = list.iter_mut().find(|r| r.id == p.id)
        {
            *row = p;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_host_contract::ProcessManager;

    fn process(id: &str, kind: ProcessKind, state: ProcessState) -> Process {
        let unit = id.split_once('/').map_or(id, |(_, u)| u).to_owned();
        Process {
            id: id.into(),
            manager: ProcessManager::User,
            name: unit.trim_end_matches(".service").into(),
            unit,
            kind,
            owner: Some("web".into()),
            description: String::new(),
            state,
            sub: String::new(),
            result: String::new(),
            memory: None,
            starts: None,
            triggers: vec![],
            off: false,
            controllable: true,
            refusal: None,
            holds_sessions: false,
            holds_node: false,
            since: None,
            restarts: 0,
        }
    }

    fn node(list: Vec<Process>) -> NodeProcesses {
        let mut n = NodeProcesses::default();
        n.listed(
            Ok(ProcessesListed {
                node: "n".into(),
                processes: list,
                errors: vec![],
            }),
            1,
        );
        n
    }

    fn acted(p: Process) -> ProcessActed {
        ProcessActed {
            node: "n".into(),
            process: p,
            errors: vec![],
            outcome: Outcome::Done,
        }
    }

    const WEB: &str = "user/web.service";

    #[test]
    fn a_service_a_timer_starts_is_worked_by_the_timers_row() {
        let mut timer = process(
            "user/backup.timer",
            ProcessKind::Timer,
            ProcessState::Failed,
        );
        timer.starts = Some("backup.service".into());
        let mut all = Processes::default();
        all.nodes.insert(
            "n".into(),
            node(vec![
                timer,
                process(WEB, ProcessKind::Service, ProcessState::Running),
            ]),
        );
        let working = |id: &str| all.working("n", id).map(|p| p.id.as_str());
        assert_eq!(working("user/backup.service"), Some("user/backup.timer"));
        assert_eq!(working(WEB), Some(WEB));
        assert_eq!(working("system/backup.service"), None, "another manager's");
        assert_eq!(working("user/gone.service"), None);
    }

    #[test]
    fn a_row_says_starting_until_the_node_answers_and_a_failure_stays() {
        let mut n = node(vec![process(
            WEB,
            ProcessKind::Service,
            ProcessState::Stopped,
        )]);
        n.changing.insert(WEB.into(), Change::Start);
        assert_eq!(n.shown(n.row(WEB).unwrap()), "starting…");
        let running = process(WEB, ProcessKind::Service, ProcessState::Running);
        assert_eq!(
            n.answered(WEB, Change::Start, Ok(acted(running))),
            Ended::Done
        );
        assert!(n.changing.is_empty());
        assert_eq!(n.row(WEB).unwrap().state, ProcessState::Running);
        let failed = n.answered(
            WEB,
            Change::Restart,
            Err(Error::new("service_failed", "Job failed; See journal")),
        );
        assert_eq!(failed, Ended::Failed("Job failed; See journal".into()));
        assert_eq!(n.failures[WEB], "Job failed; See journal");
        let stopped = process(WEB, ProcessKind::Service, ProcessState::Stopped);
        assert_eq!(
            n.answered(WEB, Change::Stop, Ok(acted(stopped))),
            Ended::Done
        );
        assert!(!n.failures.contains_key(WEB), "the next action clears it");
    }

    #[test]
    fn an_unknown_end_is_followed_until_it_settles_or_is_left_to_refresh() {
        let mut n = node(vec![process(
            WEB,
            ProcessKind::Service,
            ProcessState::Stopped,
        )]);
        assert_eq!(
            n.answered(WEB, Change::Restart, Err(Error::new("unanswered", "50 s"))),
            Ended::Follow
        );
        assert!(n.unsettled.contains_key(WEB) && !n.failures.contains_key(WEB));
        let shown = |state| {
            Ok(ProcessShown {
                node: "n".into(),
                process: process(WEB, ProcessKind::Service, state),
            })
        };
        assert!(n.followed(WEB, shown(ProcessState::Starting), false, "01:00"));
        assert!(!n.followed(WEB, shown(ProcessState::Starting), true, "01:00"));
        assert!(n.unsettled[WEB].starts_with("Still starting at"));
        assert!(!n.followed(WEB, shown(ProcessState::Running), false, "01:01"));
        assert!(n.unsettled.is_empty());
    }

    #[test]
    fn a_start_that_fails_is_not_claimed() {
        let mut n = node(vec![process(
            WEB,
            ProcessKind::Service,
            ProcessState::Stopped,
        )]);
        let failed = process(WEB, ProcessKind::Service, ProcessState::Failed);
        assert_eq!(
            n.answered(WEB, Change::Start, Ok(acted(failed))),
            Ended::Elsewhere
        );
        // A timer's run that finished at once is done: it waits again.
        let timer = "user/backup.timer";
        let mut n = node(vec![process(
            timer,
            ProcessKind::Timer,
            ProcessState::Waiting,
        )]);
        let waiting = process(timer, ProcessKind::Timer, ProcessState::Waiting);
        assert_eq!(
            n.answered(timer, Change::Start, Ok(acted(waiting))),
            Ended::Done
        );
    }

    #[test]
    fn each_state_offers_its_actions_and_a_session_keeper_never_stops() {
        use ProcessState::*;
        let service = |state| process(WEB, ProcessKind::Service, state);
        assert_eq!(actions(&service(Running)), [Change::Restart, Change::Stop]);
        assert_eq!(actions(&service(Stopped)), [Change::Start]);
        assert_eq!(actions(&service(Failed)), [Change::Start]);
        let mut looping = service(Failed);
        looping.sub = "auto-restart".into();
        assert_eq!(actions(&looping), [Change::Start, Change::Stop]);
        assert_eq!(state_word(&looping), "keeps restarting");
        assert_eq!(actions(&service(Starting)), []);
        let timer = |state| process("user/b.timer", ProcessKind::Timer, state);
        assert_eq!(actions(&timer(Waiting)), [Change::Start]);
        assert_eq!(Change::Start.label(ProcessKind::Timer), "Run now");
        assert_eq!(actions(&timer(Running)), [Change::Stop]);
        let mut keeper = service(Running);
        keeper.holds_sessions = true;
        assert_eq!(actions(&keeper), [], "neither stop nor restart");
        keeper.state = Stopped;
        assert_eq!(actions(&keeper), [Change::Start]);
        let mut system = service(Running);
        system.controllable = false;
        assert_eq!(actions(&system), []);
    }

    #[test]
    fn cards_put_failing_first_fold_what_is_off_and_end_with_windows() {
        use ProcessState::*;
        let mut a = process("user/a.service", ProcessKind::Service, Running);
        a.owner = Some("big".into());
        let mut b = process("user/b.service", ProcessKind::Service, Running);
        b.owner = Some("big".into());
        let mut off = process("user/c.service", ProcessKind::Service, Stopped);
        off.owner = Some("big".into());
        off.off = true;
        let mut failed = process("user/z.timer", ProcessKind::Timer, Failed);
        failed.owner = Some("small".into());
        let mut ok = process("user/y.timer", ProcessKind::Timer, Waiting);
        ok.owner = Some("small".into());
        let mut lost = process("user/t.timer", ProcessKind::Timer, Waiting);
        lost.owner = None;
        let mut win = process("windows/W", ProcessKind::Windows, Recorded);
        win.owner = Some("big".into());
        let list = vec![win, lost, a, b, off, ok, failed];
        let cards = cards(&list);
        let titles: Vec<String> = cards.iter().map(|c| c.card.title()).collect();
        assert_eq!(titles, ["small", "big", "Owner not known", "Windows side"]);
        assert_eq!(
            cards[0].shown[0].unit, "z.timer",
            "failing first in its card"
        );
        assert_eq!(cards[1].shown.len(), 2);
        assert_eq!(cards[1].off.len(), 1, "set up but off folds");
    }

    #[test]
    fn a_unit_names_the_row_it_is_part_of() {
        let mut timer = process(
            "user/backup.timer",
            ProcessKind::Timer,
            ProcessState::Waiting,
        );
        timer.starts = Some("backup.service".into());
        let n = node(vec![
            timer,
            process(WEB, ProcessKind::Service, ProcessState::Running),
        ]);
        assert_eq!(
            n.owner("backup.service").map(|p| p.id.as_str()),
            Some("user/backup.timer")
        );
        assert_eq!(n.owner("web.service").map(|p| p.id.as_str()), Some(WEB));
        assert_eq!(n.owner(WEB).map(|p| p.id.as_str()), Some(WEB));
        assert!(n.owner("other.service").is_none());
    }

    #[test]
    fn memory_reads_in_a_few_characters() {
        assert_eq!(memory(184_000_000), "0.18 GB");
        assert_eq!(memory(24_300_000), "24 MB");
        assert_eq!(memory(10), "1 MB");
    }
}
