//! What the attempts window says about a step's attempts (Archon's
//! `attemptsModel.ts`): each attempt's outcome in the gate's own words, the
//! attempt the loop settled on, the one the window opens on, and which two
//! stand side by side.

use super::prices::Prices;
use ahjo_relays_contract::{AttemptSeat, AttemptVerdict, RunProjection, StepAttempt, StepAttempts};
use std::collections::HashSet;
use time::OffsetDateTime;

/// Something read over HTTP for a window.
#[derive(Clone, Debug)]
pub enum Fetched<T> {
    Loading,
    Ready(T),
    Failed(String),
}

/// The attempts window: one step of one run.
#[derive(Clone, Debug)]
pub struct AttemptsWindow {
    pub node: String,
    pub run: String,
    pub step: String,
    pub title: String,
    pub data: Fetched<StepAttempts>,
    /// The run's event count the attempts were read at; a run that moved on
    /// is read again.
    pub read_at: usize,
    /// The attempt the keys are on.
    pub focus: Option<i64>,
    /// Two attempts side by side, earlier on the left, and which side has
    /// the keys.
    pub compare: Option<(i64, i64)>,
    pub side: usize,
}

impl AttemptsWindow {
    pub fn new(node: &str, run: &str, step: &str, title: &str, read_at: usize) -> Self {
        Self {
            node: node.into(),
            run: run.into(),
            step: step.into(),
            title: title.into(),
            data: Fetched::Loading,
            read_at,
            focus: None,
            compare: None,
            side: 1,
        }
    }

    pub fn attempts(&self) -> &[StepAttempt] {
        match &self.data {
            Fetched::Ready(s) => &s.attempts,
            _ => &[],
        }
    }

    pub fn numbers(&self) -> Vec<i64> {
        self.attempts().iter().map(|a| a.attempt).collect()
    }

    /// Takes a fresh read: opens on the judge's pick, the settled attempt or
    /// the latest, then follows new attempts unless the user stepped back.
    pub fn read(&mut self, step: StepAttempts, recommended: Option<i64>) {
        let before = self.numbers().last().copied();
        self.data = Fetched::Ready(step);
        let numbers = self.numbers();
        let latest = numbers.last().copied();
        self.focus = match self.focus {
            Some(f) if numbers.contains(&f) => {
                if Some(f) == before && latest != Some(f) {
                    latest
                } else {
                    Some(f)
                }
            }
            _ => opening(self.attempts(), recommended),
        };
        if let Some((a, b)) = self.compare
            && !(numbers.contains(&a) && numbers.contains(&b))
        {
            self.compare = None;
        }
    }

    /// The attempt the keys are on: the focused one, or a side's.
    pub fn chosen(&self) -> Option<i64> {
        match self.compare {
            Some((a, b)) => Some(if self.side == 0 { a } else { b }),
            None => self.focus,
        }
    }

    /// Side by side on, around the focused attempt; or off, keeping the
    /// side with the keys as the focus.
    pub fn toggle_compare(&mut self) {
        let numbers = self.numbers();
        if let Some(pair) = self.compare.take() {
            self.focus = Some(if self.side == 0 { pair.0 } else { pair.1 });
            return;
        }
        let Some(focus) = self.focus else { return };
        if numbers.len() < 2 {
            return;
        }
        let pair = compare_pair(&numbers, focus);
        self.side = if pair.0 == focus { 0 } else { 1 };
        self.compare = Some(pair);
    }

    /// Puts `attempt` where the keys are: the focus, or the keys' side.
    pub fn choose(&mut self, attempt: i64) {
        match &mut self.compare {
            Some(pair) if self.side == 0 => pair.0 = attempt,
            Some(pair) => pair.1 = attempt,
            None => self.focus = Some(attempt),
        }
    }

    /// The arrow keys: one attempt along, passing over the other side's.
    pub fn step(&mut self, delta: i64) {
        let numbers = self.numbers();
        let Some(at) = self.chosen().or(numbers.last().copied()) else {
            return;
        };
        let other = self
            .compare
            .map(|(a, b)| if self.side == 0 { b } else { a });
        let next = step_past(&numbers, at, delta, other);
        self.choose(next);
    }
}

/// How an attempt ended, as its gates judged it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Picked,
    Pass,
    Fail,
    Waiting,
    Judging,
    Running,
    Stopped,
    Done,
}

pub fn outcome_word(o: Outcome) -> &'static str {
    match o {
        Outcome::Picked => "picked",
        Outcome::Pass => "✓ pass",
        Outcome::Fail => "✕ fail",
        Outcome::Waiting => "waiting for you",
        Outcome::Judging => "judging",
        Outcome::Running => "running",
        Outcome::Stopped => "stopped",
        Outcome::Done => "done",
    }
}

/// Who still decides on a run's attempts.
#[derive(Clone, Debug, Default)]
pub struct Deciding {
    /// The gates that wait for the user.
    pub waiting: HashSet<String>,
    /// The run is blocked or over: no judge works on it.
    pub is_stopped: bool,
}

impl Deciding {
    pub fn of(run: &RunProjection) -> Self {
        Self {
            waiting: (run.waiting_gates.iter())
                .map(|gate| gate.gate_id.clone())
                .collect(),
            is_stopped: run.r#final || run.status == "blocked",
        }
    }

    /// What `gate` is at while its verdict is pending.
    fn pending(&self, gate: &str) -> Outcome {
        if self.waiting.contains(gate) {
            Outcome::Waiting
        } else if self.is_stopped {
            Outcome::Stopped
        } else {
            Outcome::Judging
        }
    }
}

pub fn outcome(a: &StepAttempt, deciding: &Deciding) -> Outcome {
    if a.picked.is_some() {
        return Outcome::Picked;
    }
    if a.status == "running" {
        return Outcome::Running;
    }
    let pending = |v: &AttemptVerdict| v.pending.then(|| deciding.pending(&v.gate_id));
    let mut pending: Vec<_> = a.verdicts.iter().filter_map(pending).collect();
    if let Some(any) = pending.pop() {
        return if pending.contains(&Outcome::Waiting) {
            Outcome::Waiting
        } else {
            any
        };
    }
    if a.verdicts.iter().any(|v| v.verdict == "fail") {
        return Outcome::Fail;
    }
    if a.verdicts.iter().any(|v| v.verdict == "pass") {
        return Outcome::Pass;
    }
    if a.status == "stopped" {
        Outcome::Stopped
    } else {
        Outcome::Done
    }
}

/// The attempt the loop settled on: the one picked, else the latest that
/// passed.
pub fn settled(attempts: &[StepAttempt]) -> Option<i64> {
    if let Some(p) = attempts.iter().find(|a| a.picked.is_some()) {
        return Some(p.attempt);
    }
    let none = Deciding::default();
    (attempts.iter().rev())
        .find(|a| outcome(a, &none) == Outcome::Pass)
        .map(|a| a.attempt)
}

/// The judge's pick, then the settled attempt, then the latest, or the
/// latest with output when the latest stopped before its own.
pub fn opening(attempts: &[StepAttempt], recommended: Option<i64>) -> Option<i64> {
    if let Some(r) = recommended.filter(|r| attempts.iter().any(|a| a.attempt == *r)) {
        return Some(r);
    }
    let latest = attempts.last()?;
    settled(attempts).or_else(|| {
        if latest.status == "stopped" && latest.outputs.is_empty() {
            (attempts.iter().rev())
                .find(|a| !a.outputs.is_empty())
                .map(|a| a.attempt)
                .or(Some(latest.attempt))
        } else {
            Some(latest.attempt)
        }
    })
}

/// The focused attempt and the one before it, or after it when it is first.
pub fn compare_pair(numbers: &[i64], focus: i64) -> (i64, i64) {
    let at = numbers.iter().position(|n| *n == focus).unwrap_or(0);
    if numbers.len() < 2 {
        let only = numbers.first().copied().unwrap_or(focus);
        return (only, only);
    }
    if at > 0 {
        (numbers[at - 1], numbers[at])
    } else {
        (numbers[0], numbers[1])
    }
}

/// One attempt along, held at the ends.
fn step_to(numbers: &[i64], current: i64, delta: i64) -> i64 {
    if numbers.is_empty() {
        return current;
    }
    let last = numbers.len() as i64 - 1;
    let from = match numbers.iter().position(|n| *n == current) {
        Some(i) => i as i64,
        None if delta > 0 => -1,
        None => last + 1,
    };
    numbers[(from + delta).clamp(0, last) as usize]
}

/// A step that passes over the attempt on the other side; held at the ends.
fn step_past(numbers: &[i64], current: i64, delta: i64, other: Option<i64>) -> i64 {
    let next = step_to(numbers, current, delta);
    if Some(next) != other {
        return next;
    }
    let beyond = step_to(numbers, next, delta);
    if beyond == next { current } else { beyond }
}

/// A verdict as one line: "Review · ✕ fail · you".
pub fn verdict_headline(v: &AttemptVerdict, deciding: &Deciding) -> String {
    let gate = if v.gate_title.is_empty() {
        &v.gate_id
    } else {
        &v.gate_title
    };
    if v.pending {
        let word = outcome_word(deciding.pending(&v.gate_id));
        return format!("{gate} · {word}");
    }
    if v.superseded {
        return format!("{gate} · evaluated again before your answer");
    }
    let word = match v.verdict.as_str() {
        "pass" => outcome_word(Outcome::Pass),
        "fail" => outcome_word(Outcome::Fail),
        other => other,
    };
    let decider = if ahjo_relays_contract::is_user(&v.decided_by) {
        "you"
    } else {
        ""
    };
    [gate.as_str(), word, decider]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

/// Who picked: you, the only candidate (Ahjo took it), or the judge by
/// its step's title.
pub fn picker_words(decided_by: &str, title_of: impl Fn(&str) -> String) -> String {
    match decided_by {
        "" => String::new(),
        "ahjo" => "the only candidate".into(),
        d if ahjo_relays_contract::is_user(d) => "you".into(),
        d => match title_of(d) {
            t if t.is_empty() || t == d => "the judge".into(),
            t => t,
        },
    }
}

/// "10:42 · 4m 12s", or "10:42 · 38s so far" while it runs.
pub fn timing(a: &StepAttempt, now: OffsetDateTime) -> String {
    use super::words::{parse_time, short_time, span};
    let Some(started) = parse_time(&a.started_at) else {
        return String::new();
    };
    let clock = short_time(&a.started_at, now);
    if let Some(ended) = parse_time(&a.ended_at) {
        return format!("{clock} · {}", span((ended - started).whole_seconds()));
    }
    if a.status == "running" {
        return format!("{clock} · {} so far", span((now - started).whole_seconds()));
    }
    clock
}

/// Who worked one seat of an attempt, then what it spent once a turn
/// finished: `Builder · Claude claude-opus-5-5 · high`
/// and `1.2k in · 5.0k cache write · 240k cache read · 3.1k out · 4m 12s`,
/// then the turns that leaves out, and what it cost or the model that has
/// no price in the settings. A turn still at work is no turn left out.
pub fn seat_lines(
    seat: &AttemptSeat,
    prices: &Prices,
    attempt: &StepAttempt,
) -> (String, Option<String>) {
    use super::words::{agent_name, harness_name, span};
    let mut who = vec![agent_name(&seat.agent)];
    let harness = harness_name(&seat.harness);
    who.push(if seat.model.is_empty() {
        harness
    } else {
        format!("{harness} {}", seat.model)
    });
    if !seat.effort.is_empty() {
        who.push(seat.effort.clone());
    }
    let mut parts = vec![];
    if let Some(t) = seat.tokens {
        parts = vec![
            format!("{} in", count(t.input)),
            format!("{} cache write", count(t.cache_write)),
            format!("{} cache read", count(t.cache_read)),
            format!("{} out", count(t.output)),
        ];
    }
    match (seat.tokens, seat.uncounted_turns) {
        (_, 0) => {}
        _ if attempt.status == "running" => {}
        (None, _) => parts.push("tokens not known".into()),
        (Some(_), 1) => parts.push("1 turn\u{2019}s tokens not known".into()),
        (Some(_), n) => parts.push(format!("{n} turns\u{2019} tokens not known")),
    }
    if seat.wall_ms > 0 && !parts.is_empty() {
        parts.push(span((seat.wall_ms / 1000) as i64));
    }
    parts.extend(prices.seat(seat, attempt).price_words());
    let spent = (!parts.is_empty()).then(|| parts.join(" · "));
    (who.join(" · "), spent)
}

/// A token count at a glance: `812`, `5.0k`, `240k`, `1.2M`.
fn count(n: i64) -> String {
    match n {
        ..1000 => n.to_string(),
        1000..10_000 => format!("{:.1}k", n as f64 / 1000.),
        10_000..1_000_000 => format!("{}k", (n + 500) / 1000),
        _ => format!("{:.1}M", n as f64 / 1_000_000.),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_relays_contract::{AttemptOutput, AttemptPick};

    fn output() -> AttemptOutput {
        serde_json::from_value(
            serde_json::json!({"port_id":"out", "kind":"text", "text":{"text":"", "bytes":0}}),
        )
        .unwrap()
    }
    fn verdict(gate: &str, verdict: &str, pending: bool) -> AttemptVerdict {
        serde_json::from_value(serde_json::json!({"gate_id":gate,"gate_title":"Review","evaluation_seq":1,"verdict":verdict,"decided_by":"user","pending":pending,"reason":{"text":"","bytes":0},"evidence":[]})).unwrap()
    }
    fn make_pick() -> AttemptPick {
        serde_json::from_value(serde_json::json!({"gate_id":"gate","seq":1,"reason":{"text":"","bytes":0},"decided_by":"user","candidates":[],"trigger":""})).unwrap()
    }
    fn attempt(n: i64, status: &str, v: &str) -> StepAttempt {
        serde_json::from_value(serde_json::json!({"attempt":n,"status":status,"started_seq":1,"started_at":"","outputs":[output()],"verdicts": if v.is_empty() { vec![] } else { vec![verdict("gate",v,false)] }})).unwrap()
    }
    fn step(attempts: Vec<StepAttempt>) -> StepAttempts {
        StepAttempts {
            step_id: "s".into(),
            title: "Work".into(),
            judge_of: vec![],
            outputs: vec![],
            attempts,
        }
    }

    #[test]
    fn a_seats_turn_is_not_said_to_be_unknown_while_it_works() {
        let said = |status: &str, seat: serde_json::Value| {
            let seat = serde_json::from_value(seat).unwrap();
            seat_lines(&seat, &Prices::default(), &attempt(1, status, "")).1
        };
        let first = serde_json::json!({"seat_id":"s","harness":"claude","uncounted_turns":1});
        assert_eq!(said("running", first.clone()), None);
        assert_eq!(said("stopped", first).as_deref(), Some("tokens not known"));
        let later = serde_json::json!({"seat_id":"s","harness":"claude","uncounted_turns":1,
            "tokens":{"input":1,"cache_write":2,"cache_read":3,"output":4}});
        let counted = "1 in · 2 cache write · 3 cache read · 4 out";
        assert_eq!(said("running", later.clone()).as_deref(), Some(counted));
        assert_eq!(
            said("stopped", later),
            Some(format!("{counted} · 1 turn\u{2019}s tokens not known"))
        );
    }
    #[test]
    fn an_attempt_reads_as_its_gates_judged_it() {
        let none = Deciding::default();
        assert_eq!(outcome(&attempt(1, "done", "fail"), &none), Outcome::Fail);
        assert_eq!(outcome(&attempt(1, "done", ""), &none), Outcome::Done);
        assert_eq!(outcome(&attempt(1, "running", ""), &none), Outcome::Running);
        let mut asked = attempt(1, "done", "");
        asked.verdicts.push(verdict("gate", "", true));
        assert_eq!(outcome(&asked, &none), Outcome::Judging);
        let waiting = Deciding {
            waiting: HashSet::from(["gate".to_string()]),
            is_stopped: false,
        };
        assert_eq!(outcome(&asked, &waiting), Outcome::Waiting);
        let mut picked = attempt(2, "done", "fail");
        picked.picked = Some(make_pick());
        assert_eq!(outcome(&picked, &none), Outcome::Picked);
        assert_eq!(
            verdict_headline(&attempt(1, "done", "fail").verdicts[0], &none),
            "Review · ✕ fail · you"
        );
    }

    #[test]
    fn the_window_opens_on_the_judge_s_pick_then_the_settled_then_the_latest() {
        let three = vec![
            attempt(1, "done", "fail"),
            attempt(2, "done", "pass"),
            attempt(3, "done", "fail"),
        ];
        assert_eq!(opening(&three, Some(1)), Some(1));
        assert_eq!(opening(&three, Some(9)), Some(2));
        let mut stopped = vec![attempt(1, "done", "fail"), attempt(2, "stopped", "")];
        stopped[1].outputs.clear();
        assert_eq!(opening(&stopped, None), Some(1));
        let mut picked = three.clone();
        picked[2].picked = Some(make_pick());
        assert_eq!(settled(&picked), Some(3));
    }

    #[test]
    fn side_by_side_puts_the_focus_beside_the_one_before_and_the_keys_pass_over_the_other() {
        assert_eq!(compare_pair(&[1, 2, 3], 3), (2, 3));
        assert_eq!(compare_pair(&[1, 2, 3], 1), (1, 2));
        let mut w = AttemptsWindow::new("n", "r", "s", "Work", 0);
        w.read(
            step(vec![
                attempt(1, "done", "fail"),
                attempt(2, "done", "fail"),
                attempt(3, "done", "fail"),
            ]),
            None,
        );
        assert_eq!(w.focus, Some(3));
        w.toggle_compare();
        assert_eq!((w.compare, w.side), (Some((2, 3)), 1));
        // The right side steps left over the left side's attempt 2.
        w.step(-1);
        assert_eq!(w.compare, Some((2, 1)));
        w.step(1);
        assert_eq!(w.compare, Some((2, 3)));
        w.toggle_compare();
        assert_eq!((w.compare, w.focus), (None, Some(3)));
    }

    #[test]
    fn a_fresh_read_follows_a_new_attempt_unless_the_user_stepped_back() {
        let mut w = AttemptsWindow::new("n", "r", "s", "Work", 0);
        let read = |n: i64| step((1..=n).map(|i| attempt(i, "done", "fail")).collect());
        w.read(read(2), None);
        w.read(read(3), None);
        assert_eq!(w.focus, Some(3));
        w.choose(1);
        w.read(read(4), None);
        assert_eq!(w.focus, Some(1));
    }
}
