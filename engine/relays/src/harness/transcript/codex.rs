use super::super::adapter::{Pointer, Turn, TurnState};
use super::{changed, matches_sentinel, native_pointer, s, text};
use ahjo_term::waiting::harness::Harness;
use serde_json::Value;
use std::io;

/// The quota a finished turn's error says is spent.
fn quota_spent(row: &Value) -> Option<TurnState> {
    let error = &row["payload"]["error"];
    (s(error, "codex_error_info") == "usage_limit_exceeded").then(|| {
        let said_at = super::written_at(row);
        TurnState::QuotaSpent {
            until: said_at
                .and_then(|at| back_at(s(error, "message"), at, &jiff::tz::TimeZone::system())),
            said_at,
        }
    })
}

/// Codex tells a time to the minute and drops its seconds, so the quota is
/// back for certain only once that minute is over.
const MINUTE: i64 = 60;
/// How long after that minute the same words still mean it, and not the next
/// day's: a try goes out ten seconds after the minute, and its seat has to
/// take the prompt and be refused, which takes a few minutes at the most.
const JUST_PAST: i64 = 5 * MINUTE;

/// When Codex's words, `… or try again at 4:45 PM.` or `… at Dec 18th, 2026
/// 2:38 AM.`, say the quota is back, in the local time it writes: the end of
/// the next such minute after it said so. Of one just past, it is back now:
/// at the end of the minute Codex said so in, so tries stay a minute apart.
fn back_at(
    words: &str,
    said_at: time::OffsetDateTime,
    zone: &jiff::tz::TimeZone,
) -> Option<time::OffsetDateTime> {
    use jiff::civil::{DateTime, Time};
    let (_, told) = words.split_once("try again at ")?;
    let told = told.trim_end().trim_end_matches('.');
    let said_at = said_at.unix_timestamp();
    let end_of = |minute: DateTime| -> Option<i64> {
        let start = minute.to_zoned(zone.clone()).ok()?.timestamp();
        Some(start.as_second() + MINUTE)
    };
    let end = if let Ok(time) = Time::strptime("%I:%M %p", told) {
        // The first whose minute is not long past; just after midnight that
        // may be yesterday's.
        let said = jiff::Timestamp::from_second(said_at).ok()?;
        let today = said.to_zoned(zone.clone()).date();
        [today.yesterday(), Ok(today), today.tomorrow()]
            .into_iter()
            .filter_map(|day| end_of(day.ok()?.to_datetime(time)))
            .find(|end| end + JUST_PAST > said_at)?
    } else {
        // `18th` is no day a date format knows.
        let (day, rest) = told.split_once(',')?;
        let day = day.trim_end_matches(|c: char| c.is_ascii_alphabetic());
        end_of(DateTime::strptime("%b %d, %Y %I:%M %p", format!("{day},{rest}")).ok()?)?
    };
    let just_past = end <= said_at && end + JUST_PAST > said_at;
    let back = if just_past {
        said_at - said_at.rem_euclid(MINUTE) + MINUTE
    } else {
        end
    };
    time::OffsetDateTime::from_unix_timestamp(back).ok()
}

pub(super) fn read_codex(rows: &[Value], pointer: &Pointer, sentinel: &str) -> io::Result<Turn> {
    let mut turn = Turn::default();
    let Some(first) = rows.first() else {
        return Ok(turn);
    };
    if s(first, "type") != "session_meta"
        || std::path::Path::new(s(&first["payload"], "cwd")) != pointer.cwd
    {
        return Ok(turn);
    }
    turn.session_id = s(&first["payload"], "id").into();
    if turn.session_id.is_empty() {
        return Err(changed("Codex transcript has no native session identity"));
    }
    let start = rows
        .iter()
        .rposition(|r| native_pointer(Harness::Codex, r, &pointer.text));
    let Some(start) = start else {
        return Ok(turn);
    };
    let mut context_id = String::new();
    let mut turn_id = String::new();
    let mut answer = String::new();
    for (index, r) in rows.iter().enumerate() {
        let kind = s(r, "type");
        let p = &r["payload"];
        if kind == "turn_context" {
            context_id = s(p, "turn_id").into();
            if index >= start
                && turn.consumed
                && !turn.model.is_empty()
                && (s(p, "model") != turn.model || s(p, "effort") != turn.effort)
            {
                return Err(changed("Codex model or effort changed"));
            }
            turn.model = s(p, "model").into();
            turn.effort = s(p, "effort").into();
            turn_id = context_id.clone();
        }
        if index < start {
            continue;
        }
        if native_pointer(Harness::Codex, r, &pointer.text) {
            turn.consumed = true;
            turn_id.clear();
            answer.clear();
            continue;
        }
        // Whatever the conversation does next, the agent is at work again.
        if matches!(turn.state, TurnState::QuotaSpent { .. })
            && matches!(kind, "response_item" | "turn_context")
        {
            turn.state = TurnState::Pending;
        }
        if kind == "event_msg"
            && s(p, "type") == "task_complete"
            && turn.consumed
            && let Some(spent) = quota_spent(r)
        {
            turn.state = spent;
            continue;
        }
        if kind == "response_item" && s(p, "type") == "message" {
            let role = s(p, "role");
            let kinds = &p["internal_chat_message_metadata_passthrough"]["content_item_kinds"];
            let has = |needle| {
                kinds
                    .as_array()
                    .is_some_and(|a| a.iter().any(|v| v == needle))
            };
            if role == "user" && (kinds.as_array().is_none_or(Vec::is_empty) || has("user.text")) {
                turn.user_turns += 1;
            }
            if role == "developer" && has("model_switch.instructions") {
                return Err(changed("Codex model changed"));
            }
            if role == "assistant"
                && (s(p, "channel") == "final" || s(p, "phase") == "final_answer")
            {
                answer = text(&p["content"]);
                turn.state = TurnState::Pending;
            }
        }
        if kind == "event_msg" && s(p, "type") == "turn_aborted" {
            turn.user_turns += 1;
            answer.clear();
        }
        if kind == "event_msg" && s(p, "type") == "task_complete" && !answer.is_empty() {
            if turn_id.is_empty() {
                turn_id = context_id.clone();
            }
            if s(p, "turn_id") != turn_id {
                continue;
            }
            if matches_sentinel(&answer, sentinel) {
                turn.state = TurnState::Completed { text: answer };
                return Ok(turn);
            }
            turn.last_reply.clone_from(&answer);
            turn.state = TurnState::EndedWithoutSentinel;
        }
    }
    Ok(turn)
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::format_description::well_known::Rfc3339;

    #[test]
    fn the_time_codex_tells_is_the_next_such_local_time() {
        let zone = jiff::tz::TimeZone::fixed(jiff::tz::offset(2));
        let at = |text: &str| time::OffsetDateTime::parse(text, &Rfc3339).unwrap();
        let back = |told: &str| {
            let words = format!("Your plan is used up. Upgrade or try again at {told}.");
            back_at(&words, at("2026-12-01T14:00:00Z"), &zone)
        };
        assert_eq!(back("4:45 PM"), Some(at("2026-12-01T14:46:00Z")));
        assert_eq!(back("3:10 AM"), Some(at("2026-12-02T01:11:00Z")));
        assert_eq!(
            back("Dec 18th, 2026 2:38 AM"),
            Some(at("2026-12-18T00:39:00Z"))
        );
        assert_eq!(back("some time"), None);
    }

    /// Codex writes 02:38:51 as 2:38 AM, and may say so again when asked in
    /// that minute or soon after it.
    #[test]
    fn a_minute_codex_tells_again_is_not_tomorrows() {
        let zone = jiff::tz::TimeZone::UTC;
        let at = |text: &str| time::OffsetDateTime::parse(text, &Rfc3339).unwrap();
        for told in ["2:38 AM", "Dec 18th, 2026 2:38 AM"] {
            let words = format!("Your plan is used up. Upgrade or try again at {told}.");
            for (said, back) in [
                ("02:37:59", "02:39:00"),
                ("02:38:10", "02:39:00"),
                ("02:39:00", "02:40:00"),
                ("02:42:30", "02:43:00"),
            ] {
                let day = |time: &str| at(&format!("2026-12-18T{time}Z"));
                let told = back_at(&words, day(said), &zone);
                assert_eq!(told, Some(day(back)), "{words} said at {said}");
            }
        }
    }
}
