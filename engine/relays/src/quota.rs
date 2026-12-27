//! A seat whose agent stopped because its harness's quota is spent. The run
//! blocks, keeps the seat, and Ahjo resumes it once the quota is back: when
//! the harness said it would be, or [`RETRY`] later where it said no time to
//! come.
//!
//! A seat's error is text all the way from the node the seat is on, so the
//! text carries when to go on in its code: `seat_quota_spent[<time>]: <why>`.
use crate::RunEvent;
use serde_json::{Map, Value, json};
use time::{Duration, OffsetDateTime, format_description::well_known::Rfc3339};

/// The code of the seat's error and of the run's block.
pub(crate) const CODE: &str = "seat_quota_spent";
/// Why the run waits, as its block says it.
const REASON: &str = "the agent's quota is spent";
/// When to try again where the harness told no time to come.
const RETRY: Duration = Duration::minutes(30);
/// How long after the time it told, so that a clock a little ahead of the
/// provider's does not ask too early.
const MARGIN: Duration = Duration::seconds(10);

/// The error of a seat whose harness said at `said_at` that its quota is
/// spent `until` then.
pub(crate) fn error(until: Option<OffsetDateTime>, said_at: Option<OffsetDateTime>) -> String {
    let said_at = said_at.unwrap_or_else(OffsetDateTime::now_utc);
    let at = match until {
        Some(until) if until > said_at => until + MARGIN,
        _ => said_at + RETRY,
    };
    let at = at.format(&Rfc3339).expect("UTC time formats");
    format!("{CODE}[{at}]: {REASON}")
}

/// When a run stopped by this error goes on, if the quota stopped it: only
/// other codes stand before this one, so an agent's words that quote it do
/// not count.
pub(crate) fn resume_at(error: &str) -> Option<OffsetDateTime> {
    let (before, rest) = error.split_once(CODE)?;
    if before.split(": ").any(|code| code.contains(' ')) {
        return None;
    }
    let (at, _) = rest.strip_prefix('[')?.split_once(']')?;
    OffsetDateTime::parse(at, &Rfc3339).ok()
}

/// What an `error` event says a quota stopped, and until when.
fn said(event: &RunEvent) -> Option<OffsetDateTime> {
    (event.kind == "error").then_some(())?;
    ["detail", "reason"]
        .iter()
        .find_map(|key| resume_at(event.data.get(*key)?.as_str()?))
}

/// The first time a quota that stopped a seat since the run last went on is
/// back.
pub(crate) fn earliest(events: &[RunEvent]) -> Option<OffsetDateTime> {
    (events.iter().rev())
        .take_while(|event| !matches!(event.kind.as_str(), "run_resumed" | "run_started"))
        .filter_map(said)
        .min()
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

/// Makes `block` that of a run Ahjo resumes itself at `at`.
pub(crate) fn wait(block: &mut Map<String, Value>, at: OffsetDateTime) {
    let at = at.format(&Rfc3339).expect("UTC time formats");
    let waits = json!({"code":CODE,"reason":REASON,"resume_allowed":true,"resume_policy":"restart","resume_at":at});
    block.extend(waits.as_object().unwrap().clone());
    block.remove("detail");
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
}
