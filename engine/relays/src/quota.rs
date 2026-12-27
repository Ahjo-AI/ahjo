//! A seat whose agent stopped because its harness's quota is spent. The run
//! blocks, keeps the seat, and Ahjo resumes it once the quota is back: when
//! the harness said it would be, or [`RETRY`] later where it said no time to
//! come.
//!
//! A seat's error is text all the way from the node the seat is on, so the
//! text carries when to go on in its code: `seat_quota_spent[<time>]: <why>`,
//! and `[try <time>]` where the harness told no time. Those tries end after
//! [`TRIES`], and then the run waits for a person.
use crate::RunEvent;
use serde_json::{Map, Value, json};
use time::{Duration, OffsetDateTime, format_description::well_known::Rfc3339};

/// The code of the seat's error and of the run's block.
pub(crate) const CODE: &str = "seat_quota_spent";
/// Why the run waits, as its block says it.
const REASON: &str = "the agent's quota is spent";
/// When to try again where the harness told no time to come.
const RETRY: Duration = Duration::minutes(30);
/// How often in a row that is tried: six hours.
const TRIES: u64 = 12;
/// A seat stopped again this soon after a try did no work: its quota is
/// still spent, not spent anew.
const STILL_SPENT: Duration = Duration::minutes(5);
/// Before the time of the next try, in the code.
const TRY: &str = "try ";
/// The tries before a block, in its data; only where the time is not known.
const TRIED: &str = "quota_tries";
/// How long after the time it told, so that a clock a little ahead of the
/// provider's does not ask too early.
const MARGIN: Duration = Duration::seconds(10);

/// The error of a seat whose harness said at `said_at` that its quota is
/// spent `until` then.
pub(crate) fn error(until: Option<OffsetDateTime>, said_at: Option<OffsetDateTime>) -> String {
    let said_at = said_at.unwrap_or_else(OffsetDateTime::now_utc);
    let (before, at) = match until {
        Some(until) if until > said_at => ("", until + MARGIN),
        _ => (TRY, said_at + RETRY),
    };
    let at = at.format(&Rfc3339).expect("UTC time formats");
    format!("{CODE}[{before}{at}]: {REASON}")
}

/// When to go on after a spent quota.
struct Back {
    at: OffsetDateTime,
    /// The harness said so; otherwise it is only when to try.
    known: bool,
}

/// What this error says of a spent quota, if that is what stopped the seat:
/// only other codes stand before this one, so an agent's words that quote it
/// do not count.
fn back(error: &str) -> Option<Back> {
    let (before, rest) = error.split_once(CODE)?;
    if before.split(": ").any(|code| code.contains(' ')) {
        return None;
    }
    let (at, _) = rest.strip_prefix('[')?.split_once(']')?;
    let known = !at.starts_with(TRY);
    let at = OffsetDateTime::parse(at.trim_start_matches(TRY), &Rfc3339).ok()?;
    Some(Back { at, known })
}

/// When a run stopped by this error goes on, if the quota stopped it.
pub(crate) fn resume_at(error: &str) -> Option<OffsetDateTime> {
    back(error).map(|back| back.at)
}

/// What an `error` event says a quota stopped, and until when.
fn said(event: &RunEvent) -> Option<OffsetDateTime> {
    (event.kind == "error").then_some(())?;
    ["detail", "reason"]
        .iter()
        .find_map(|key| resume_at(event.data.get(*key)?.as_str()?))
}

/// Whether a quota stopped this dispatch's step.
pub(crate) fn stopped(events: &[RunEvent], dispatch: &RunEvent) -> bool {
    (events.iter().rev())
        .find(|event| event.kind == "error" && event.card_id == dispatch.card_id)
        .is_some_and(|event| event.seq > dispatch.seq && said(event).is_some())
}

/// Whether a seat stopped so may be asked to go on: its quota is back.
pub(crate) fn is_back(error: &str) -> bool {
    resume_at(error).is_some_and(|at| at <= OffsetDateTime::now_utc())
}

/// Makes `block` that of a run which waits for its quota and which Ahjo
/// resumes itself, if a spent quota is all that stopped it: each of `reasons`
/// is one, and anything else needs a person. So does a quota whose end nobody
/// knows once it was tried [`TRIES`] times.
pub(crate) fn wait(block: &mut Map<String, Value>, events: &[RunEvent], reasons: &[String]) {
    let backs: Option<Vec<_>> = reasons.iter().map(|reason| back(reason)).collect();
    let Some(backs) = backs.filter(|backs| !backs.is_empty()) else {
        return;
    };
    let tries = tries(events);
    let goes_on = backs.iter().filter(|back| back.known || tries < TRIES);
    let says = match goes_on.map(|back| back.at).min() {
        Some(at) => {
            let at = at.format(&Rfc3339).expect("UTC time formats");
            json!({"code":CODE,"reason":REASON,"resume_policy":"restart","resume_at":at})
        }
        None => {
            let reason = format!(
                "{REASON} and was still spent each of the {TRIES} times Ahjo tried again, half an hour apart. Resume to try once more"
            );
            json!({"code":CODE,"reason":reason,"resume_policy":"explicit"})
        }
    };
    block.extend(says.as_object().unwrap().clone());
    block.insert("resume_allowed".into(), true.into());
    if backs.iter().any(|back| !back.known) {
        block.insert(TRIED.into(), tries.into());
    }
    block.remove("detail");
}

/// How often in a row Ahjo has tried a quota whose end nobody knows, and
/// found it still spent. A person's resume begins again, and so does work.
fn tries(events: &[RunEvent]) -> u64 {
    let Some(last) = events
        .iter()
        .rposition(|e| e.kind == "run_blocked" && e.data.get("code") == Some(&CODE.into()))
    else {
        return 0;
    };
    let before = events[last].data.get(TRIED).and_then(Value::as_u64);
    let since = &events[last + 1..];
    let resumes = || since.iter().filter(|e| e.kind == "run_resumed");
    let (Some(before), true) = (
        before,
        resumes().all(|e| crate::run_resume::by_ahjo(&e.actor)),
    ) else {
        return 0;
    };
    let Some(tried) = resumes().find(|e| e.actor == crate::run_resume::QUOTA_BACK) else {
        return before;
    };
    let time = |event: &RunEvent| OffsetDateTime::parse(&event.timestamp, &Rfc3339).ok();
    let stopped = (since.iter()).find(|e| e.seq > tried.seq && said(e).is_some());
    let worked = match (time(tried), stopped.and_then(time)) {
        (Some(tried), Some(stopped)) => stopped - tried > STILL_SPENT,
        _ => false,
    } || since
        .iter()
        .any(|e| e.kind == "card_output" && e.seq > tried.seq);
    if worked { 0 } else { before + 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> Option<OffsetDateTime> {
        Some(OffsetDateTime::parse(text, &Rfc3339).unwrap())
    }

    #[test]
    fn a_run_goes_on_when_the_harness_said_or_half_an_hour_later() {
        let said = at("2026-12-01T10:00:00Z");
        let goes_on = |until| resume_at(&error(until, said));
        assert_eq!(
            goes_on(at("2026-12-01T12:00:00Z")),
            at("2026-12-01T12:00:10Z")
        );
        assert_eq!(goes_on(None), at("2026-12-01T10:30:00Z"));
        // The time it told had passed as it told it.
        assert_eq!(
            goes_on(at("2026-12-01T09:59:00Z")),
            at("2026-12-01T10:30:00Z")
        );
        assert_eq!(resume_at("seat_stuck: the agent did not"), None);
        let spent = error(None, said);
        let judge = format!("fmn_work: invalid_judge_result[gate_review]: {spent}");
        assert_eq!(resume_at(&judge), at("2026-12-01T10:30:00Z"));
        let quoted = format!("seat_idle_without_sentinel: it stopped. It last said: {spent}");
        assert_eq!(resume_at(&quoted), None);
        assert!(is_back(&error(None, said)));
        assert!(!is_back(&error(None, None)));
    }

    /// The tries end only for a quota that was still spent each time.
    #[test]
    fn tries_are_counted_until_a_person_resumes_or_the_seat_works() {
        let event = |at: &str, kind: &str, actor: &str, data: Value| RunEvent {
            kind: kind.into(),
            actor: actor.into(),
            timestamp: format!("2026-12-01T{at}Z"),
            data: data.as_object().unwrap().clone(),
            ..Default::default()
        };
        let spent = error(None, at("2026-12-01T10:00:00Z"));
        let blocked = json!({"code":CODE,"quota_tries":7});
        let after = |actor: &str, stopped: &str, between: &[&str]| {
            let mut events = vec![
                event("10:00:00", "run_blocked", "", blocked.clone()),
                event("10:30:00", "run_resumed", actor, json!({})),
            ];
            events.extend(
                between
                    .iter()
                    .map(|kind| event("10:31:00", kind, "", json!({}))),
            );
            events.push(event(stopped, "error", "", json!({"detail":spent})));
            for (at, event) in events.iter_mut().enumerate() {
                event.seq = at as u64 + 1;
            }
            tries(&events)
        };
        let timer = crate::run_resume::QUOTA_BACK;
        assert_eq!(after(timer, "10:30:20", &[]), 8);
        assert_eq!(after("user", "10:30:20", &[]), 0);
        assert_eq!(after(timer, "11:10:00", &[]), 0);
        assert_eq!(after(timer, "10:31:20", &["card_output"]), 0);
    }
}
