//! What a run's Limit cards allow, counted from its ledger, so replay and
//! every reader agree (Archon `run_limit_block.go`, `token_usage.go`).
//!
//! Attempts count a step's starts, or every step start of the run for a card on
//! the Input card; a start a restart cut short is not a round. Time counts
//! wall time while the covered step, or any step for the relay, has an
//! attempt running and the run is not blocked. Tokens count the `token_usage`
//! the executor recorded for the step, or for every step. A grant, recorded
//! on the `run_resumed` that gives it, adds one more allowance: a round, or
//! the card's time or tokens again.
use crate::RunEvent;
use ahjo_relay_model::{Limit, Relay};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::time::{Duration, SystemTime};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

pub(crate) const ATTEMPTS: &str = "attempts";
pub(crate) const TIME: &str = "time";
pub(crate) const TOKENS: &str = "tokens";
/// The code of the error, block or failure a spent limit records.
pub(crate) const LIMIT_REACHED: &str = "limit_reached";

/// A Limit card's knob as the run used it: `used` of `max`, `max` counting
/// the card's own value and every grant. Time is in whole seconds.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct LimitUse {
    pub kind: String,
    pub limit_id: String,
    /// The step the card covers, or the Input card for the relay.
    pub card_id: String,
    pub used: i64,
    pub max: i64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub granted: i64,
}
fn is_zero(n: &i64) -> bool {
    *n == 0
}
impl LimitUse {
    pub(crate) fn spent(&self) -> bool {
        self.used >= self.max
    }
    fn left(&self) -> i64 {
        self.max - self.used
    }
    /// The use a block, failure or error recorded, if any.
    pub(crate) fn recorded(event: &RunEvent) -> Option<Self> {
        serde_json::from_value(event.data.get("limit")?.clone()).ok()
    }
}

/// A time card's warning for the seats of an attempt: pasted once into each
/// seat at `at`. The relay's card warns only the seats working when it
/// first fires, once in the whole run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LimitWarning {
    pub limit_id: String,
    pub relay: bool,
    pub at: SystemTime,
    pub text: String,
}

pub(crate) fn card<'a>(relay: &'a Relay, limit_id: &str) -> Option<&'a Limit> {
    relay.limits.iter().find(|limit| limit.id == limit_id)
}
fn covering<'a>(relay: &'a Relay, node: &str) -> Option<&'a Limit> {
    relay.limits.iter().find(|limit| limit.scope == node)
}
fn is_relay_card(relay: &Relay, limit: &Limit) -> bool {
    relay.has_input_card(&limit.scope)
}
/// The cards that cover a step: its own, then the relay's.
fn covering_cards<'a>(relay: &'a Relay, node: &str) -> Vec<&'a Limit> {
    let own = covering(relay, node);
    let whole = (relay.input_cards.iter()).find_map(|input| covering(relay, &input.id));
    own.into_iter().chain(whole).collect()
}

fn text<'a>(event: &'a RunEvent, key: &str) -> &'a str {
    event.data.get(key).and_then(|v| v.as_str()).unwrap_or("")
}
fn number(value: Option<&serde_json::Value>) -> i64 {
    value.and_then(|v| v.as_i64()).unwrap_or(0)
}

/// What grants added to a card's knob.
pub(crate) fn granted(events: &[RunEvent], limit_id: &str, kind: &str) -> i64 {
    (events.iter())
        .filter(|event| event.kind == "run_resumed")
        .filter_map(|event| event.data.get("grant"))
        .filter(|grant| grant["limit_id"] == limit_id && grant["kind"] == kind)
        .map(|grant| number(grant.get("amount")))
        .sum()
}

fn use_of(
    events: &[RunEvent],
    limit: &Limit,
    kind: &str,
    knob: Option<i64>,
    used: i64,
) -> Option<LimitUse> {
    let knob = knob.filter(|value| *value > 0)?;
    let granted = granted(events, &limit.id, kind);
    Some(LimitUse {
        kind: kind.into(),
        limit_id: limit.id.clone(),
        card_id: limit.scope.clone(),
        used,
        max: knob + granted,
        granted,
    })
}

/// A stopped coordinator's mark: the error a restart records after a crash,
/// or the block a shutdown records.
fn coordinator_stopped(event: &RunEvent) -> bool {
    let code = text(event, "code");
    (event.kind == "error" && code == "coordinator_interrupted")
        || (event.kind == "run_blocked" && code == "coordinator_shutdown")
}

/// Whether the step started at `index` never produced its output because the
/// coordinator stopped, so the run started it again: a run reaches the same
/// limits wherever a restart falls.
pub(crate) fn cut_short_by_restart(events: &[RunEvent], index: usize) -> bool {
    let node = &events[index].card_id;
    let mut interrupted = false;
    for event in &events[index + 1..] {
        if &event.card_id == node && event.kind == "card_started" {
            return interrupted;
        }
        if &event.card_id == node && event.kind == "card_output" {
            return false;
        }
        interrupted |= coordinator_stopped(event);
    }
    interrupted
}

fn rounds_use(relay: &Relay, events: &[RunEvent], limit: &Limit) -> Option<LimitUse> {
    let whole = is_relay_card(relay, limit);
    let used = (events.iter().enumerate())
        .filter(|(_, event)| {
            event.kind == "card_started"
                && text(event, "card_kind") == "step"
                && (whole || event.card_id == limit.scope)
        })
        .filter(|(index, _)| !cut_short_by_restart(events, *index))
        .count() as i64;
    use_of(events, limit, ATTEMPTS, limit.attempts, used)
}

fn parse_time(timestamp: &str) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(timestamp, &Rfc3339).ok()
}

/// The whole seconds a card's time has counted by `now`: while the covered
/// step has an attempt running, or for the relay while any step has, and
/// the run is not blocked. An attempt runs from its `card_started` to its
/// output, its own error, its abandoned dispatch or the run's end.
fn time_used(relay: &Relay, events: &[RunEvent], limit: &Limit, now: OffsetDateTime) -> i64 {
    let whole = is_relay_card(relay, limit);
    let mut open = HashSet::new();
    // Attempts a spent quota stopped; they go on when the run does.
    let mut waiting = HashSet::new();
    let mut blocked = false;
    let mut used = time::Duration::ZERO;
    let mut last: Option<OffsetDateTime> = None;
    let count = |last: &mut Option<OffsetDateTime>,
                 used: &mut time::Duration,
                 at: Option<OffsetDateTime>,
                 counting: bool| {
        if let (Some(from), Some(to)) = (*last, at)
            && counting
            && to > from
        {
            *used += to - from;
        }
        if at.is_some() {
            *last = at;
        }
    };
    for event in events {
        if event.kind == "error" && text(event, "code") == "coordinator_interrupted" {
            // The time before a crash's restart was mostly downtime.
            last = None;
        }
        let counting = !open.is_empty() && !blocked;
        count(&mut last, &mut used, parse_time(&event.timestamp), counting);
        match event.kind.as_str() {
            "card_started"
                if (whole || event.card_id == limit.scope)
                    && text(event, "card_kind") == "step" =>
            {
                open.insert(event.card_id.clone());
            }
            "card_output" | "error" => {
                if open.remove(&event.card_id) && text(event, "code") == crate::quota::CODE {
                    waiting.insert(event.card_id.clone());
                }
            }
            "seat_result" if text(event, "status") == "abandoned" => {
                open.remove(&event.card_id);
                waiting.remove(&event.card_id);
            }
            "run_blocked" => blocked = true,
            "run_resumed" => {
                blocked = false;
                open.extend(waiting.drain());
            }
            "run_succeeded" | "run_failed" | "run_canceled" | "run_picked" => open.clear(),
            _ => {}
        }
    }
    let counting = !open.is_empty() && !blocked;
    count(&mut last, &mut used, Some(now), counting);
    used.whole_seconds()
}

fn time_use(
    relay: &Relay,
    events: &[RunEvent],
    limit: &Limit,
    now: OffsetDateTime,
) -> Option<LimitUse> {
    let used = time_used(relay, events, limit, now);
    use_of(events, limit, TIME, limit.seconds, used)
}

fn tokens_use(relay: &Relay, events: &[RunEvent], limit: &Limit) -> Option<LimitUse> {
    let whole = is_relay_card(relay, limit);
    let used = (events.iter())
        .filter(|event| event.kind == "token_usage" && (whole || event.card_id == limit.scope))
        .map(|event| number(event.data.get("tokens")))
        .sum();
    use_of(events, limit, TOKENS, limit.tokens, used)
}

/// The limit that starting `node` now would pass: the step's own card first,
/// then the relay's, attempts before time before tokens. `None` means it may
/// start.
pub(crate) fn spent_before(
    relay: &Relay,
    events: &[RunEvent],
    node: &str,
    now: OffsetDateTime,
) -> Option<LimitUse> {
    covering_cards(relay, node).into_iter().find_map(|limit| {
        [
            rounds_use(relay, events, limit),
            time_use(relay, events, limit, now),
            tokens_use(relay, events, limit),
        ]
        .into_iter()
        .flatten()
        .find(LimitUse::spent)
    })
}

/// What the time cards covering a step allow it from `now`: the use of the
/// card that runs out first, and the warnings its seats get.
pub(crate) fn time_budget(
    relay: &Relay,
    events: &[RunEvent],
    node: &str,
    now: OffsetDateTime,
) -> (Option<LimitUse>, Vec<LimitWarning>) {
    let mut first: Option<LimitUse> = None;
    let mut warnings = Vec::new();
    let clock = SystemTime::now();
    for limit in covering_cards(relay, node) {
        let Some(use_) = time_use(relay, events, limit, now) else {
            continue;
        };
        let left = use_.left();
        if first.as_ref().is_none_or(|first| left < first.left()) {
            first = Some(use_);
        }
        let whole = is_relay_card(relay, limit);
        let Some(warn) = limit.warn_seconds.filter(|warn| *warn > 0) else {
            continue;
        };
        if whole
            && warned(events, &limit.id)
            && !crate::seats::telling::warning_untold(events, node, &limit.id)
        {
            continue;
        }
        let warn_left = left.min(warn).max(0);
        warnings.push(LimitWarning {
            limit_id: limit.id.clone(),
            relay: whole,
            at: clock + Duration::from_secs((left - warn_left).max(0) as u64),
            text: warning_text(relay, limit, warn_left),
        });
    }
    (first, warnings)
}

/// The tokens card covering a step that has the fewest left: the step's own
/// or the relay's.
pub(crate) fn token_budget(relay: &Relay, events: &[RunEvent], node: &str) -> Option<LimitUse> {
    (covering_cards(relay, node).into_iter())
        .filter_map(|limit| tokens_use(relay, events, limit))
        .min_by_key(LimitUse::left)
}

/// The relay card's tokens, which every attempt working at once shares.
pub(crate) fn relay_tokens(relay: &Relay, events: &[RunEvent]) -> Option<LimitUse> {
    let limit = (relay.input_cards.iter()).find_map(|input| covering(relay, &input.id))?;
    tokens_use(relay, events, limit)
}

fn warned(events: &[RunEvent], limit_id: &str) -> bool {
    (events.iter())
        .any(|event| event.kind == "limit_warning" && text(event, "limit_id") == limit_id)
}

/// Whether the ledger refuses a seat's warning: each seat of an attempt gets
/// a card's warning once, and the relay's card warns only the attempts that
/// were working when it first fired.
pub(crate) fn warning_refused(events: &[RunEvent], warning: &RunEvent) -> bool {
    let limit = text(warning, "limit_id");
    let started = (events.iter())
        .filter(|e| {
            e.kind == "card_started" && e.card_id == warning.card_id && e.attempt == warning.attempt
        })
        .map(|e| e.seq)
        .next_back()
        .unwrap_or(0);
    let mut first = 0;
    for event in events {
        if event.kind != "limit_warning" || text(event, "limit_id") != limit {
            continue;
        }
        if first == 0 {
            first = event.seq;
        }
        if event.card_id == warning.card_id
            && event.attempt == warning.attempt
            && event.seat_id == warning.seat_id
        {
            return true;
        }
    }
    warning.data.get("relay").and_then(|v| v.as_bool()) == Some(true)
        && (started == 0 || (first > 0 && started > first))
}

fn warning_text(relay: &Relay, limit: &Limit, left: i64) -> String {
    let whose = if is_relay_card(relay, limit) {
        "the relay's"
    } else {
        "this step's"
    };
    let ending = match limit.when_spent {
        ahjo_relay_model::WhenSpent::Best => {
            "picks the best judged attempt, or fails if none is eligible"
        }
        ahjo_relay_model::WhenSpent::Stop => "waits for the user",
        _ => "fails, keeping the attempts as evidence",
    };
    format!(
        "Ahjo: {} left of {whose} working time (Limit card {}). When it runs out the step stops and the run {ending}. Finish your output now.",
        duration_words(left),
        relay.card_name(&limit.id)
    )
}

/// What a spent limit stopped, plainly: "Review ran out of attempts (3)",
/// "The relay ran out of attempts (20, 1 of them granted)", "Review ran
/// out of time (30 min)", "Review ran out of tokens (51,230 of 50,000)".
pub(crate) fn reason(relay: &Relay, use_: &LimitUse) -> String {
    let who = if relay.has_input_card(&use_.card_id) {
        "The relay"
    } else {
        relay.card_name(&use_.card_id)
    };
    let (what, mut amount, granted) = match use_.kind.as_str() {
        TIME => (
            "time",
            duration_words(use_.max),
            format!("{} of it granted", duration_words(use_.granted)),
        ),
        TOKENS => (
            "tokens",
            format!("{} of {}", thousands(use_.used), thousands(use_.max)),
            format!("{} of them granted", thousands(use_.granted)),
        ),
        _ => (
            "attempts",
            use_.max.to_string(),
            format!("{} of them granted", use_.granted),
        ),
    };
    if use_.granted > 0 {
        amount = format!("{amount}, {granted}");
    }
    format!("{who} ran out of {what} ({amount})")
}

/// What a grant gives a spent limit: one round, or the card's time or tokens
/// again. `None` when the card no longer sets that knob.
pub(crate) fn grant_amount(relay: &Relay, use_: &LimitUse) -> Option<i64> {
    let limit = card(relay, &use_.limit_id)?;
    match use_.kind.as_str() {
        ATTEMPTS => Some(1),
        TIME => limit.seconds.filter(|value| *value > 0),
        TOKENS => limit.tokens.filter(|value| *value > 0),
        _ => None,
    }
}

/// Whole seconds said plainly: "45 s", "5 min", "1 h 30 min".
pub(crate) fn duration_words(seconds: i64) -> String {
    if seconds < 60 {
        return format!("{seconds} s");
    }
    let parts = [
        (seconds / 3600, "h"),
        (seconds % 3600 / 60, "min"),
        (seconds % 60, "s"),
    ];
    let words: Vec<_> = (parts.iter())
        .filter(|(count, _)| *count > 0)
        .map(|(count, unit)| format!("{count} {unit}"))
        .collect();
    words.join(" ")
}

fn thousands(count: i64) -> String {
    let digits = count.unsigned_abs().to_string();
    let mut words = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            words.push(',');
        }
        words.push(digit);
    }
    if count < 0 {
        format!("-{words}")
    } else {
        words
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn relay(cards: &str) -> Relay {
        Relay::parse(&format!(
            "schema = 9\nid = \"m\"\nslug = \"m\"\ntitle = \"M\"\nrev = 1\n[[input_card]]\nid = \"inp\"\ntitle = \"In\"\n[[step]]\nid = \"work\"\nformation = \"solo\"\ntitle = \"Review\"\n{cards}"
        ))
        .unwrap()
    }
    fn event(seq: u64, ts: &str, kind: &str, node: &str, data: serde_json::Value) -> RunEvent {
        RunEvent {
            seq,
            timestamp: ts.into(),
            kind: kind.into(),
            card_id: node.into(),
            data: data.as_object().unwrap().clone(),
            ..Default::default()
        }
    }
    fn at(ts: &str) -> OffsetDateTime {
        parse_time(ts).unwrap()
    }

    #[test]
    fn words_read_as_the_engine_says_them() {
        assert_eq!(duration_words(45), "45 s");
        assert_eq!(duration_words(300), "5 min");
        assert_eq!(duration_words(5400), "1 h 30 min");
        assert_eq!(duration_words(90), "1 min 30 s");
        assert_eq!(thousands(50_000), "50,000");
        assert_eq!(thousands(1_234_567), "1,234,567");
        let m = relay("[[limit]]\nid = \"lim\"\ntitle = \"Cap\"\nscope = \"inp\"\nattempts = 20\n");
        let use_ = LimitUse {
            kind: ATTEMPTS.into(),
            limit_id: "lim".into(),
            card_id: "inp".into(),
            used: 20,
            max: 20,
            granted: 1,
        };
        assert_eq!(
            reason(&m, &use_),
            "The relay ran out of attempts (20, 1 of them granted)"
        );
        let tokens = LimitUse {
            kind: TOKENS.into(),
            card_id: "work".into(),
            used: 51_230,
            max: 50_000,
            granted: 0,
            ..use_
        };
        assert_eq!(
            reason(&m, &tokens),
            "Review ran out of tokens (51,230 of 50,000)"
        );
    }

    #[test]
    fn rounds_count_starts_but_not_one_a_restart_cut_short() {
        let m = relay("[[limit]]\nid = \"lim\"\ntitle = \"Cap\"\nscope = \"work\"\nattempts = 2\n");
        let t = "2026-01-01T00:00:00Z";
        let started = json!({"card_kind":"step"});
        let mut events = vec![
            event(1, t, "card_started", "work", started.clone()),
            event(2, t, "error", "", json!({"code":"coordinator_interrupted"})),
            event(3, t, "card_started", "work", started.clone()),
            event(4, t, "card_output", "work", json!({})),
        ];
        let now = at(t);
        assert_eq!(spent_before(&m, &events, "work", now), None);
        events.push(event(5, t, "card_started", "work", started));
        let spent = spent_before(&m, &events, "work", now).unwrap();
        assert_eq!((spent.used, spent.max), (2, 2));
        events.push(event(
            6,
            t,
            "run_resumed",
            "",
            json!({"grant":{"limit_id":"lim","kind":"attempts","amount":1}}),
        ));
        assert_eq!(spent_before(&m, &events, "work", now), None);
    }

    #[test]
    fn time_counts_on_once_a_quota_is_back_but_not_while_the_run_waited() {
        let m =
            relay("[[limit]]\nid = \"lim\"\ntitle = \"Clock\"\nscope = \"work\"\nseconds = 600\n");
        let spent = json!({"code":crate::quota::CODE});
        let events = vec![
            event(
                1,
                "2026-01-01T00:00:00Z",
                "card_started",
                "work",
                json!({"card_kind":"step"}),
            ),
            event(2, "2026-01-01T00:00:20Z", "error", "work", spent),
            event(3, "2026-01-01T00:00:21Z", "run_blocked", "", json!({})),
            event(4, "2026-01-01T03:00:00Z", "run_resumed", "", json!({})),
        ];
        let limit = card(&m, "lim").unwrap();
        assert_eq!(
            time_used(&m, &events, limit, at("2026-01-01T03:00:30Z")),
            50
        );
    }

    #[test]
    fn time_counts_only_while_the_step_runs_and_the_run_is_not_blocked() {
        let m = relay(
            "[[limit]]\nid = \"lim\"\ntitle = \"Clock\"\nscope = \"work\"\nseconds = 60\nwarn_seconds = 10\n",
        );
        let events = vec![
            event(
                1,
                "2026-01-01T00:00:00Z",
                "card_started",
                "work",
                json!({"card_kind":"step"}),
            ),
            event(2, "2026-01-01T00:00:20Z", "card_output", "work", json!({})),
            event(
                3,
                "2026-01-01T00:05:00Z",
                "card_started",
                "work",
                json!({"card_kind":"step"}),
            ),
            event(4, "2026-01-01T00:05:10Z", "run_blocked", "", json!({})),
            event(5, "2026-01-01T00:09:00Z", "run_resumed", "", json!({})),
        ];
        let limit = card(&m, "lim").unwrap();
        assert_eq!(
            time_used(&m, &events, limit, at("2026-01-01T00:09:05Z")),
            35
        );
        let (first, warnings) = time_budget(&m, &events, "work", at("2026-01-01T00:09:05Z"));
        assert_eq!(first.unwrap().used, 35);
        assert_eq!(warnings.len(), 1);
        assert!(
            warnings[0]
                .text
                .contains("10 s left of this step's working time")
        );
        // Unset means fail (AH160).
        assert!(
            warnings[0].text.contains("the run fails"),
            "{}",
            warnings[0].text
        );
    }

    #[test]
    fn tokens_count_recorded_usage_and_the_relay_card_counts_every_step() {
        let m =
            relay("[[limit]]\nid = \"lim\"\ntitle = \"Budget\"\nscope = \"inp\"\ntokens = 100\n");
        let t = "2026-01-01T00:00:00Z";
        let events = vec![
            event(1, t, "token_usage", "work", json!({"tokens":60})),
            event(2, t, "token_usage", "other", json!({"tokens":50})),
        ];
        let spent = spent_before(&m, &events, "work", at(t)).unwrap();
        assert_eq!(
            (spent.kind.as_str(), spent.used, spent.max),
            (TOKENS, 110, 100)
        );
        assert_eq!(token_budget(&m, &events, "work").unwrap().used, 110);
    }

    #[test]
    fn a_relay_warning_no_seat_was_told_yet_is_still_due() {
        let m = relay(
            "[[limit]]\nid = \"lim\"\ntitle = \"Clock\"\nscope = \"inp\"\nseconds = 600\nwarn_seconds = 600\n",
        );
        let t = "2026-01-01T00:00:00Z";
        let mut events = Vec::new();
        let mut due_after = |kind: &str, data: serde_json::Value| {
            let mut e = event(events.len() as u64 + 1, t, kind, "work", data);
            e.attempt = 1;
            e.seat_id = "seat".into();
            events.push(e);
            time_budget(&m, &events, "work", at(t)).1.len()
        };
        due_after("card_started", json!({"card_kind":"step"}));
        let claim = json!({"limit_id":"lim","relay":true,"pastes_recorded":true});
        assert_eq!(due_after("limit_warning", claim), 1);
        let paste = |status: &str| json!({"claim":"limit_warning","about":"lim","status":status});
        assert_eq!(due_after("seat_note", paste("pasting")), 0);
        assert_eq!(due_after("seat_note", paste("refused")), 1);
        assert_eq!(due_after("seat_note", paste("pasting")), 0);
    }

    #[test]
    fn a_relay_warning_reaches_only_the_attempts_working_when_it_fired() {
        let started = |seq, node: &str| {
            let mut e = event(seq, "", "card_started", node, json!({}));
            e.attempt = 1;
            e
        };
        let warning = |seq, node: &str, seat: &str| {
            let mut e = event(
                seq,
                "",
                "limit_warning",
                node,
                json!({"limit_id":"lim","relay":true}),
            );
            e.attempt = 1;
            e.seat_id = seat.into();
            e
        };
        let events = vec![
            started(1, "a"),
            started(2, "b"),
            warning(3, "a", "s"),
            started(4, "c"),
        ];
        assert!(warning_refused(&events, &warning(5, "a", "s")));
        assert!(!warning_refused(&events, &warning(5, "b", "s")));
        assert!(warning_refused(&events, &warning(5, "c", "s")));
    }
}
