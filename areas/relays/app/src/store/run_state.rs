//! Where a run is, read from its ledger events: each step's state, the
//! places it is now (Archon's `stepsRunState.ts`, ported as it is), and
//! the run bar's words for them.

use ahjo_relays_contract::{PublicEvent as RunEvent, RunProjection as Run};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardState {
    Running,
    Done,
    Blocked,
    Waiting,
    Failed,
    Canceled,
}

/// Each node's state, the seq it last changed at, its latest attempt, and
/// which nodes are gates.
#[derive(Default, Debug)]
pub struct Projection {
    pub states: HashMap<String, CardState>,
    changed_at: HashMap<String, u64>,
    pub attempts: HashMap<String, i64>,
    gates: HashSet<String>,
}

impl Projection {
    fn set(&mut self, node: &str, state: CardState, seq: u64) {
        self.states.insert(node.to_string(), state);
        self.changed_at.insert(node.to_string(), seq);
    }

    /// Whose the problem recorded at `seq` is, once card `id` has gone on
    /// since: "Attempt 1". None while the problem is how the card stands.
    pub fn earlier_problem(&self, events: &[RunEvent], id: &str, seq: u64) -> Option<String> {
        let went_on = matches!(
            self.states.get(id),
            Some(CardState::Done | CardState::Running)
        ) && self.changed_at.get(id).is_some_and(|at| *at > seq);
        if !went_on {
            return None;
        }
        let attempt = events
            .iter()
            .find(|e| e.seq == seq)
            .map_or(0, |e| e.attempt);
        Some(match attempt {
            0 => "Earlier".into(),
            n => format!("Attempt {n}"),
        })
    }
}

fn sorted(events: &[RunEvent]) -> Vec<&RunEvent> {
    let mut v: Vec<&RunEvent> = events.iter().collect();
    v.sort_by_key(|e| e.seq);
    v
}

/// What a running step's seat last reported about itself when that is not
/// plain work: an agent that ended its turn without finishing, or the one
/// nudge the coordinator sent it. Blank once the seat works or finishes.
/// While a turn that corrects a rejected answer runs, it says why the
/// answer was rejected (ahjo-bch6).
pub fn seat_note(events: &[RunEvent], node: &str) -> Option<String> {
    let mine: Vec<&RunEvent> = sorted(events)
        .into_iter()
        .filter(|e| e.card_id == node)
        .collect();
    let last = mine.last()?;
    match last.kind.as_str() {
        "seat_state" if last.state != "working" && !last.detail.is_empty() => {
            return Some(last.detail.clone());
        }
        "seat_idle_recovery" if !last.detail.is_empty() => return Some(last.detail.clone()),
        _ => {}
    }
    let turn = mine.iter().rposition(|e| e.kind == "seat_dispatch")?;
    let dispatch = mine[turn];
    (dispatch.phase.ends_with("correction")
        && !dispatch.detail.is_empty()
        && !mine[turn..].iter().any(|e| e.kind == "seat_result"))
    .then(|| format!("Output rejected: {}; asked to correct it", dispatch.detail))
}

/// A recorded problem as it reads now: a block the run has since resumed
/// from no longer tells the user to resume it.
pub fn problem_now(events: &[RunEvent], seq: u64, reason: &str) -> String {
    let resumed = events
        .iter()
        .any(|e| e.kind == "run_resumed" && e.seq > seq);
    let reason = without_kept(events, reason);
    match reason.split_once("; resume") {
        Some((what, _)) if resumed => format!("{what}; resumed"),
        _ => reason,
    }
}

/// The sentences saying where a stopped step's work was kept.
fn kept(events: &[RunEvent]) -> impl Iterator<Item = &RunEvent> {
    events
        .iter()
        .filter(|e| e.kind == "workspace_kept" && !e.detail.is_empty())
}

/// `text` without the sentences saying where work was kept, which the
/// engine adds to a stopped run's reason: the run shows each kept branch
/// on a line of its own.
pub fn without_kept(events: &[RunEvent], text: &str) -> String {
    let mut out = text.to_owned();
    for e in kept(events) {
        out = out.replace(e.detail.as_str(), "");
    }
    out.trim_end().to_owned()
}

/// The branches stopped steps' work was kept on, in the order kept.
pub fn kept_branches(events: &[RunEvent]) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for e in kept(events) {
        let branch = e
            .detail
            .split_once(" on branch ")
            .and_then(|(_, rest)| rest.split_whitespace().next())
            .map(|b| b.trim_end_matches('.').to_owned());
        if let Some(b) = branch.filter(|b| !b.is_empty() && !out.contains(b)) {
            out.push(b);
        }
    }
    out
}

/// Honest per-node state from the ledger, in the engine's vocabulary.
pub fn project(events: &[RunEvent]) -> Projection {
    let mut p = Projection::default();
    // A block holds the node only until the run resumes.
    let mut before_block: Vec<(String, Option<CardState>)> = vec![];
    // A gate answered while blocked keeps waiting until the resume routes it.
    let mut blocked = false;
    let mut answered_blocked: Vec<String> = vec![];
    for e in sorted(events) {
        let seq = e.seq;
        match e.kind.as_str() {
            "run_resumed" => {
                for (id, prior) in before_block.drain(..) {
                    match prior {
                        Some(s) => p.set(&id, s, seq),
                        None => {
                            p.states.remove(&id);
                            p.changed_at.insert(id, seq);
                        }
                    }
                }
                for id in answered_blocked.drain(..) {
                    p.set(&id, CardState::Running, seq);
                }
                blocked = false;
                continue;
            }
            "run_canceled" => {
                let open: Vec<String> = p
                    .states
                    .iter()
                    .filter(|(_, s)| {
                        matches!(
                            s,
                            CardState::Running | CardState::Waiting | CardState::Blocked
                        )
                    })
                    .map(|(id, _)| id.clone())
                    .collect();
                for id in open {
                    p.set(&id, CardState::Canceled, seq);
                }
                continue;
            }
            "run_blocked" => blocked = true,
            _ => {}
        }
        if matches!(
            e.kind.as_str(),
            "run_succeeded" | "run_picked" | "run_failed"
        ) {
            for end in &e.end_ids {
                p.set(end, CardState::Done, seq);
            }
        }
        let node = if e.card_id.is_empty() {
            e.gate_id.as_str()
        } else {
            e.card_id.as_str()
        };
        if node.is_empty() {
            // A block or failure naming no node stops whatever was in flight.
            if e.kind == "run_blocked" || e.kind == "run_failed" {
                let running: Vec<String> = p
                    .states
                    .iter()
                    .filter(|(_, s)| **s == CardState::Running)
                    .map(|(id, _)| id.clone())
                    .collect();
                for id in running {
                    let block = e.kind == "run_blocked";
                    if block && !before_block.iter().any(|(b, _)| *b == id) {
                        before_block.push((id.clone(), Some(CardState::Running)));
                    }
                    let to = if block {
                        CardState::Blocked
                    } else {
                        CardState::Failed
                    };
                    p.set(&id, to, seq);
                }
            }
            continue;
        }
        if !e.gate_id.is_empty() {
            p.gates.insert(e.gate_id.clone());
        }
        if e.attempt > 0 && (e.kind == "card_started" || e.kind == "seat_dispatch") {
            p.attempts.insert(node.to_string(), e.attempt);
        }
        match e.kind.as_str() {
            "card_started" | "seat_dispatch" | "gate_evaluating" => {
                p.set(node, CardState::Running, seq)
            }
            "user_input_requested" | "card_waiting" => p.set(node, CardState::Waiting, seq),
            "user_verdict_recorded" => {
                if blocked {
                    answered_blocked.push(node.to_string());
                } else {
                    p.set(node, CardState::Running, seq);
                }
            }
            "card_output" => {
                let s = if e.status == "blocked" {
                    CardState::Blocked
                } else {
                    CardState::Done
                };
                p.set(node, s, seq);
            }
            "gate_verdict" => {
                let s = if e.verdict == "fail" {
                    CardState::Failed
                } else {
                    CardState::Done
                };
                p.set(node, s, seq);
            }
            "pick_started" => {
                p.set(node, CardState::Done, seq);
                if !e.gate_id.is_empty() {
                    let g = e.gate_id.clone();
                    p.set(&g, CardState::Running, seq);
                }
            }
            "error" | "run_blocked" => {
                if !before_block.iter().any(|(b, _)| b == node) {
                    before_block.push((node.to_string(), p.states.get(node).copied()));
                }
                p.set(node, CardState::Blocked, seq);
            }
            "run_failed" => p.set(node, CardState::Failed, seq),
            _ => {}
        }
    }
    p
}

/// The gates waiting for a verdict, oldest first: a request waits until a
/// verdict on its gate, a newer evaluation of it, or the run's end.
pub fn open_user_gates(events: &[RunEvent]) -> Vec<String> {
    let mut open: Vec<String> = vec![];
    for e in sorted(events) {
        let gate = if e.gate_id.is_empty() {
            &e.card_id
        } else {
            &e.gate_id
        };
        match e.kind.as_str() {
            "user_input_requested" => {
                open.retain(|g| g != gate);
                open.push(gate.clone());
            }
            "user_verdict_recorded" | "gate_evaluating" => open.retain(|g| g != gate),
            "run_succeeded" | "run_picked" | "run_failed" | "run_canceled" => open.clear(),
            _ => {}
        }
    }
    open
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointKind {
    Waiting,
    Running,
    Blocked,
    Failed,
    Canceled,
}

/// A place a run is now: a node it waits at, runs, or stopped on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Point {
    pub kind: PointKind,
    /// Blank when the ledger names no node.
    pub card: String,
    pub gate: bool,
    pub attempt: i64,
    /// The block's reason in plain words, for a block.
    pub reason: String,
    /// What the ledger recorded, when that says more than `reason` (an
    /// agent's whole answer): shown on asking.
    pub raw: String,
    /// A running gate whose user verdict the run is about to route.
    pub answered: bool,
    pub picking: bool,
}

impl Point {
    fn new(kind: PointKind, node: &str, gate: bool) -> Self {
        Self {
            kind,
            card: node.to_string(),
            gate,
            attempt: 0,
            reason: String::new(),
            raw: String::new(),
            answered: false,
            picking: false,
        }
    }
}

/// Every place a run is now, the one most needing the user first:
/// each gate waiting for them, then each step and gate running. A blocked
/// run names its block first; a failed or canceled run where it stopped.
pub fn points(run: &Run) -> Vec<Point> {
    let p = project(&run.events);
    let events = sorted(&run.events);
    let latest = |state: CardState| -> String {
        p.states
            .iter()
            .filter(|(_, s)| **s == state)
            .max_by_key(|(id, _)| (p.changed_at.get(*id).copied().unwrap_or(0), (*id).clone()))
            .map(|(id, _)| id.clone())
            .unwrap_or_default()
    };
    let waiting_ids: Vec<String> = if run.waiting_gates.is_empty() {
        open_user_gates(&run.events)
    } else {
        run.waiting_gates
            .iter()
            .map(|g| g.gate_id.clone())
            .collect()
    };
    let waiting: Vec<Point> = waiting_ids
        .iter()
        .map(|id| Point::new(PointKind::Waiting, id, true))
        .collect();
    let mut answered = HashSet::new();
    let mut picking = HashSet::new();
    for e in &events {
        let gate = if e.gate_id.is_empty() {
            e.card_id.clone()
        } else {
            e.gate_id.clone()
        };
        match e.kind.as_str() {
            "user_verdict_recorded" => {
                answered.insert(gate);
            }
            "pick_started" if !e.gate_id.is_empty() => {
                picking.insert(e.gate_id.clone());
            }
            "gate_verdict" | "gate_evaluating" => {
                answered.remove(&gate);
                picking.remove(&gate);
            }
            _ => {}
        }
    }
    let mut running: Vec<(&String, u64)> = p
        .states
        .iter()
        .filter(|(id, s)| **s == CardState::Running && !waiting_ids.contains(id))
        .map(|(id, _)| (id, p.changed_at.get(id).copied().unwrap_or(0)))
        .collect();
    running.sort_by_key(|(id, at)| (*at, (*id).clone()));
    let running: Vec<Point> = running
        .into_iter()
        .map(|(id, _)| {
            let mut pt = Point::new(PointKind::Running, id, p.gates.contains(id));
            pt.attempt = p.attempts.get(id).copied().unwrap_or(0);
            pt.answered = answered.contains(id);
            pt.picking = !pt.answered && picking.contains(id);
            pt
        })
        .collect();
    match run.status.as_str() {
        "waiting_user" | "running" => waiting.into_iter().chain(running).collect(),
        "blocked" => {
            let block = events.iter().rev().find(|e| e.kind == "run_blocked");
            let node = block
                .map(|b| {
                    if b.gate_id.is_empty() {
                        b.card_id.clone()
                    } else {
                        b.gate_id.clone()
                    }
                })
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| latest(CardState::Blocked));
            let mut pt = Point::new(PointKind::Blocked, &node, p.gates.contains(&node));
            pt.reason = block
                .map(|b| {
                    if b.detail.is_empty() {
                        b.code.replace('_', " ")
                    } else {
                        ahjo_relays_contract::plain_reason(&without_kept(&run.events, &b.detail))
                    }
                })
                .unwrap_or_else(|| run.block_code.replace('_', " "));
            if let Some(b) = block
                && b.detail.trim().lines().count() > 1
            {
                pt.raw = b.detail.trim().to_owned();
            }
            std::iter::once(pt)
                .chain(waiting.into_iter().filter(|w| w.card != node))
                .collect()
        }
        "failed" => {
            let node = latest(CardState::Failed);
            vec![Point::new(
                PointKind::Failed,
                &node,
                p.gates.contains(&node),
            )]
        }
        "canceled" => {
            let before: Vec<RunEvent> = run
                .events
                .iter()
                .filter(|e| e.kind != "run_canceled")
                .cloned()
                .collect();
            let node = open_user_gates(&before)
                .into_iter()
                .next()
                .unwrap_or_else(|| latest(CardState::Canceled));
            vec![Point::new(
                PointKind::Canceled,
                &node,
                p.gates.contains(&node),
            )]
        }
        _ => vec![],
    }
}

/// The run bar's words for a point; `title` names its node.
pub fn phrase(point: &Point, title: &str) -> String {
    let at = if title.is_empty() { &point.card } else { title };
    match point.kind {
        PointKind::Waiting => format!("waiting for you at {at}"),
        PointKind::Running if point.answered => format!("routing your answer at {at}"),
        PointKind::Running if point.picking => format!("picking the best attempt at {at}"),
        PointKind::Running if point.gate => format!("evaluating {at}"),
        PointKind::Running if point.attempt > 1 => {
            format!("running {at} (attempt {})", point.attempt)
        }
        PointKind::Running => format!("running {at}"),
        PointKind::Blocked => {
            let mut s = if at.is_empty() {
                "blocked".to_string()
            } else {
                format!("blocked at {at}")
            };
            if !point.reason.is_empty() {
                s.push_str(&format!(": {}", point.reason));
            }
            s
        }
        PointKind::Failed if at.is_empty() => String::new(),
        PointKind::Failed => format!("failed at {at}"),
        PointKind::Canceled if at.is_empty() => String::new(),
        PointKind::Canceled => format!("stopped at {at}"),
    }
}

/// What earlier runs produced that could fill an input of `kind`: the
/// latest first, each value once, at most `most`, as (label, value).
/// What finished runs produced of `kind`, newest first and each value once,
/// labelled so two alike read apart: the run's number and time and the
/// value's excerpt, and its relay when not `here`.
pub fn earlier_outputs<'a>(
    runs: impl IntoIterator<Item = &'a Run>,
    kind: &str,
    here: &str,
    most: usize,
) -> Vec<(String, String)> {
    let runs: Vec<&Run> = runs.into_iter().collect();
    // A run's number is its place in its relay, as the navigator counts.
    let started = |run: &Run| {
        crate::store::words::parse_time(&run.started_at).map(|time| time.unix_timestamp_nanos())
    };
    let number = |run: &Run| {
        runs.iter()
            .filter(|other| {
                other.relay_slug == run.relay_slug
                    && (started(other), &other.run_id) <= (started(run), &run.run_id)
            })
            .count()
    };
    let mut done: Vec<&Run> = runs.iter().copied().filter(|run| run.r#final).collect();
    done.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    let now = time::OffsetDateTime::now_utc();
    let mut found: Vec<(String, String)> = Vec::new();
    for run in done {
        for output in run.outputs.iter().filter(|o| o.kind == kind) {
            if found.len() < most && !found.iter().any(|(_, value)| value == &output.value) {
                let relay = if run.relay_slug == here {
                    String::new()
                } else {
                    format!("{} ", run.relay_slug)
                };
                let label = format!(
                    "{relay}run {} · {} · {}",
                    number(run),
                    crate::store::words::short_time(&run.updated_at, now),
                    crate::store::words::output_excerpt(output)
                );
                found.push((label, output.value.clone()));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_run(status: &str) -> Run {
        serde_json::from_value(serde_json::json!({"run_id":"r", "status":status, "final":false, "resume_allowed":false, "epoch":1, "relay_slug":"m", "relay_id":"m", "relay_rev":1, "input_card_id":"i", "issue":"", "cwd":"", "repository":"", "base":"", "context_paths":[], "inputs":[], "outputs":[], "event_count":0, "started_by":"", "started_at":"", "updated_at":"", "ended_by":"", "waiting_gates":[], "events":[]})).unwrap()
    }

    fn ev(seq: u64, kind: &str, node: &str) -> RunEvent {
        serde_json::from_value(serde_json::json!({"seq":seq, "type":kind, "card_id":node})).unwrap()
    }

    fn gate(seq: u64, kind: &str, g: &str) -> RunEvent {
        RunEvent {
            gate_id: g.into(),
            ..ev(seq, kind, g)
        }
    }

    #[test]
    fn a_stopped_runs_reason_leaves_its_kept_branch_to_a_line_of_its_own() {
        let kept = "What Build wrote in attempt 1 is kept on branch ahjo/run-r1-kept/build-1 of demo/site.";
        let events = vec![RunEvent {
            detail: kept.into(),
            ..ev(4, "workspace_kept", "fmn_b")
        }];
        let reason = format!("fmn_b: the agent's session ended (executor_error). {kept}");
        assert_eq!(
            ahjo_relays_contract::plain_reason(&without_kept(&events, &reason)),
            "The agent's session ended"
        );
        assert_eq!(kept_branches(&events), ["ahjo/run-r1-kept/build-1"]);
        assert_eq!(
            problem_now(&events, 5, &reason),
            "fmn_b: the agent's session ended (executor_error)."
        );
    }

    #[test]
    fn a_problem_a_card_went_on_from_is_said_with_its_attempt() {
        let at = |attempt, e: RunEvent| RunEvent { attempt, ..e };
        let verdict = |seq, attempt, word: &str| RunEvent {
            verdict: word.into(),
            ..at(attempt, gate(seq, "gate_verdict", "g"))
        };
        let mut events = vec![
            at(1, ev(1, "card_started", "a")),
            at(1, ev(2, "card_output", "a")),
            verdict(3, 1, "fail"),
        ];
        let said = |events: &[RunEvent], id: &str| project(events).earlier_problem(events, id, 3);
        assert_eq!(said(&events, "g"), None, "how the gate stands");
        events.push(at(2, ev(4, "card_started", "a")));
        assert_eq!(said(&events, "a").as_deref(), Some("Attempt 1"));
        events.push(at(2, ev(5, "card_output", "a")));
        events.push(verdict(6, 2, "pass"));
        assert_eq!(said(&events, "g").as_deref(), Some("Attempt 1"));
        assert_eq!(said(&events, "a").as_deref(), Some("Attempt 1"));
    }

    #[test]
    fn a_waiting_gate_comes_before_running_steps() {
        let mut run = test_run("waiting_user");
        run.events = vec![
            ev(1, "run_started", ""),
            ev(2, "card_started", "a"),
            ev(3, "card_output", "a"),
            ev(4, "card_started", "b"),
            gate(5, "gate_evaluating", "g"),
            gate(6, "user_input_requested", "g"),
        ];
        let pts = points(&run);
        assert_eq!(pts[0].kind, PointKind::Waiting);
        assert_eq!(pts[0].card, "g");
        assert_eq!(pts[1].card, "b");
        let p = project(&run.events);
        assert_eq!(p.states["a"], CardState::Done);
        assert_eq!(p.states["g"], CardState::Waiting);
        assert_eq!(
            phrase(&pts[0], "User verdict"),
            "waiting for you at User verdict"
        );
    }

    #[test]
    fn a_resumed_block_no_longer_asks_for_a_resume() {
        let reason = "Ahjo shut down while the run was going; resume to continue";
        let blocked = vec![ev(1, "run_started", ""), ev(4, "run_blocked", "")];
        assert_eq!(problem_now(&blocked, 4, reason), reason);
        let resumed = [blocked, vec![ev(5, "run_resumed", "")]].concat();
        assert_eq!(
            problem_now(&resumed, 4, reason),
            "Ahjo shut down while the run was going; resumed"
        );
    }

    #[test]
    fn a_block_holds_its_node_until_resume() {
        let mut blocked = ev(4, "run_blocked", "b");
        blocked.code = "invalid_judge_result".into();
        let mut events = vec![
            ev(1, "run_started", ""),
            ev(2, "card_started", "a"),
            ev(3, "card_started", "b"),
            blocked,
        ];
        let mut run = test_run("blocked");
        run.events = events.clone();
        let pts = points(&run);
        assert_eq!(pts[0].kind, PointKind::Blocked);
        assert_eq!(phrase(&pts[0], "B"), "blocked at B: invalid judge result");
        events.push(ev(5, "run_resumed", ""));
        assert_eq!(project(&events).states["b"], CardState::Running);
    }

    #[test]
    fn an_answer_closes_the_request_and_a_cancel_stops_open_work() {
        let events = vec![
            gate(1, "user_input_requested", "g"),
            gate(2, "user_verdict_recorded", "g"),
        ];
        assert!(open_user_gates(&events).is_empty());
        let mut run = test_run("canceled");
        run.events = vec![
            ev(1, "card_started", "a"),
            gate(2, "user_input_requested", "g"),
            ev(3, "run_canceled", ""),
        ];
        assert_eq!(points(&run)[0].card, "g");
        assert_eq!(project(&run.events).states["a"], CardState::Canceled);
    }

    #[test]
    fn a_seat_that_stopped_short_says_so_until_it_works_again() {
        let stopped = RunEvent {
            state: "turn_ended_without_sentinel".into(),
            detail: "the agent ended a turn without the completion sentinel".into(),
            ..ev(2, "seat_state", "work")
        };
        let mut events = vec![ev(1, "adapter_send", "work"), stopped];
        assert_eq!(
            seat_note(&events, "work").as_deref(),
            Some("the agent ended a turn without the completion sentinel")
        );
        events.push(RunEvent {
            state: "working".into(),
            ..ev(3, "seat_state", "work")
        });
        assert_eq!(seat_note(&events, "work"), None);
    }

    #[test]
    fn a_turn_correcting_a_rejected_answer_says_why() {
        let correction = RunEvent {
            phase: "output-correction".into(),
            detail: "invalid_output_ref: /w is not a regular file".into(),
            ..ev(3, "seat_dispatch", "work")
        };
        let mut events = vec![
            RunEvent {
                phase: "initial".into(),
                ..ev(1, "seat_dispatch", "work")
            },
            ev(2, "seat_result", "work"),
            correction,
            RunEvent {
                state: "working".into(),
                ..ev(4, "seat_state", "work")
            },
        ];
        assert_eq!(
            seat_note(&events, "work").as_deref(),
            Some(
                "Output rejected: invalid_output_ref: /w is not a regular file; asked to correct it"
            )
        );
        events.push(ev(5, "seat_result", "work"));
        assert_eq!(seat_note(&events, "work"), None);
    }

    #[test]
    fn earlier_outputs_offer_finished_runs_latest_first_by_kind() {
        let output = |name: &str, kind: &str, value: &str| serde_json::json!({"name":name,"kind":kind,"value":value,"card_id":"s","port_id":"out","attempt":1});
        let mut old = test_run("succeeded");
        old.r#final = true;
        old.updated_at = "2026-11-10T10:00:00Z".into();
        old.outputs = serde_json::from_value(serde_json::json!([
            output("plan", "file", "/w/plan.txt"),
            output("note", "text", "hello")
        ]))
        .unwrap();
        let mut new = test_run("succeeded");
        new.r#final = true;
        new.relay_slug = "review".into();
        new.updated_at = "2026-11-11T10:00:00Z".into();
        new.outputs = serde_json::from_value(serde_json::json!([
            output("review", "file", "/w/review.txt"),
            output("plan", "file", "/w/plan.txt")
        ]))
        .unwrap();
        let mut going = test_run("running");
        going.outputs = new.outputs.clone();
        going.outputs[0].value = "/w/partial.txt".into();
        old.run_id = "r-old".into();
        old.started_at = "2026-11-10T09:59:00Z".into();
        new.started_at = "2026-11-11T09:59:00Z".into();
        let files = earlier_outputs([&old, &new, &going], "file", "m", 5);
        let values: Vec<_> = files.iter().map(|(_, value)| value.as_str()).collect();
        assert_eq!(values, ["/w/review.txt", "/w/plan.txt"]);
        // Each reads apart: another relay's run says whose, with its
        // number, time and the file's name.
        assert!(files[0].0.starts_with("review run 1 · "), "{}", files[0].0);
        assert!(files[0].0.ends_with(" · review.txt"), "{}", files[0].0);
        let mut again = old.clone();
        again.run_id = "r-again".into();
        again.started_at = "2026-11-10T10:30:00Z".into();
        again.outputs[1].value = "hello again".into();
        let texts = earlier_outputs([&old, &again], "text", "m", 5);
        assert!(texts.iter().any(|(label, _)| label.starts_with("run 1 · ")));
        assert!(texts.iter().any(|(label, _)| label.starts_with("run 2 · ")));
        assert_eq!(earlier_outputs([&old, &new], "text", "m", 5).len(), 1);
        assert_eq!(earlier_outputs([&old, &new], "file", "m", 1).len(), 1);
    }
}
