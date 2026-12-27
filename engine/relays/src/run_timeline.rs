//! A run in time, read from its ledger: each step's attempts while they
//! worked, a gate's wait for the user, the run's blocks until a resume, and
//! the moments between. The ledger is the only witness: what an agent did
//! inside its turn (a queue, a CI watch) is its conversation's to tell.
use crate::RunEvent;
use ahjo_relay_model::old_user_gates::{ANSWERED, ASKED};
use ahjo_relay_model::{
    MarkKind, RunTimeline, SpanEnd, SpanKind, TimelineMark, TimelineSpan, named_paths, plain_reason,
};
use serde_json::Value;
use std::collections::BTreeMap;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// How close an output must follow a seat's second dispatch for the
/// dispatch to be the engine reattaching, not the brief sent again.
const REATTACH_MS: u64 = 5_000;

impl crate::Coordinator {
    /// Run `id` in time.
    pub fn timeline(&self, id: &str) -> Result<RunTimeline, crate::Error> {
        Ok(project_timeline(id, &self.run_events(id)?))
    }
}

/// An attempt working now.
struct Open {
    attempt: i64,
    /// Since when, or `None` while the run stands blocked.
    from: Option<Clock>,
    /// A seat that had answered and was dispatched again: the mark it
    /// makes unless an output follows at once.
    sent_again: Option<TimelineMark>,
    answered: bool,
}

/// A time as Unix milliseconds and as the RFC 3339 text that says it.
#[derive(Clone)]
struct Clock {
    text: String,
    ms: u64,
}

/// An RFC 3339 time as Unix milliseconds.
fn ms_of(at: &str) -> Option<u64> {
    OffsetDateTime::parse(at, &Rfc3339)
        .map(|at| (at.unix_timestamp_nanos() / 1_000_000).max(0) as u64)
        .ok()
}

impl Clock {
    fn at(ms: u64) -> Self {
        let text = OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
            .ok()
            .and_then(|at| at.format(&Rfc3339).ok())
            .unwrap_or_default();
        Self { text, ms }
    }

    fn pair(&self) -> (&str, u64) {
        (&self.text, self.ms)
    }
}

/// Run `run_id`'s timeline from its ledger `events`.
pub fn project_timeline(run_id: &str, events: &[RunEvent]) -> RunTimeline {
    let mut timeline = RunTimeline {
        run_id: run_id.to_owned(),
        ..Default::default()
    };
    // An event whose time cannot be read stands at the one before it; one
    // before any readable time, at the first readable time.
    let Some(mut floor) = events.iter().find_map(|event| ms_of(&event.timestamp)) else {
        timeline.unreadable = events.len() as u64;
        return timeline;
    };
    let start = Clock::at(floor);
    timeline.started_at.clone_from(&start.text);
    timeline.started_ms = start.ms;
    let mut open: BTreeMap<String, Open> = BTreeMap::new();
    let mut waits: BTreeMap<String, Clock> = BTreeMap::new();
    let mut block: Option<TimelineSpan> = None;
    for event in events {
        let read = ms_of(&event.timestamp);
        if read.is_none() {
            timeline.unreadable += 1;
        }
        // A ledger's clock can step back a little across a restart: time
        // here only goes on.
        floor = read.unwrap_or(floor).max(floor);
        let now = Clock::at(floor);
        let card = event.card_id.as_str();
        let mark = |kind: MarkKind, card: &str| {
            TimelineMark::new(kind, card, event.attempt, event.seq, now.pair())
        };
        match event.kind.as_str() {
            "card_started" if !card.is_empty() && text(event, "card_kind") != "input_card" => {
                if let Some(old) = open.remove(card) {
                    close(&mut timeline, card, old, &now, SpanEnd::Replaced);
                }
                open.insert(
                    card.to_owned(),
                    Open {
                        attempt: event.attempt,
                        from: block.is_none().then(|| now.clone()),
                        sent_again: None,
                        answered: false,
                    },
                );
            }
            "seat_result" if !card.is_empty() => {
                let status = text(event, "status");
                if let Some(work) = open.get_mut(card) {
                    work.answered |= status == "ok";
                }
                timeline.marks.push(TimelineMark {
                    status,
                    ..mark(MarkKind::Answered, card)
                });
            }
            "seat_dispatch" if !card.is_empty() => {
                if let Some(work) = open.get_mut(card)
                    && work.answered
                    && work.sent_again.is_none()
                {
                    work.sent_again = Some(mark(MarkKind::SentAgain, card));
                }
            }
            "card_output" if !card.is_empty() => {
                if let Some(work) = open.remove(card) {
                    let end = if text(event, "status") == "failed" {
                        SpanEnd::Failed
                    } else {
                        SpanEnd::Done
                    };
                    close(&mut timeline, card, work, &now, end);
                }
            }
            "error" | "seat_failed" | "judge_attempt_failed" => {
                let detail = plain_reason(&reason_of(event));
                timeline.marks.push(TimelineMark {
                    status: text(event, "code"),
                    paths: named_paths(&detail),
                    detail,
                    ..mark(MarkKind::Problem, card)
                });
            }
            "gate_verdict" => {
                let detail = plain_reason(&text(event, "reason"));
                // The attempt it judged, as the gate's input names it.
                let origin = event.data.get("input_ref").and_then(|r| r.get("origin"));
                let judged = origin
                    .and_then(|o| o.get("card_id"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let attempt = origin
                    .and_then(|o| o.get("attempt"))
                    .and_then(Value::as_i64)
                    .unwrap_or(event.attempt);
                timeline.marks.push(TimelineMark {
                    status: text(event, "verdict"),
                    paths: named_paths(&detail),
                    detail,
                    judged: judged.to_owned(),
                    attempt,
                    ..mark(MarkKind::Verdict, &event.gate_id)
                });
            }
            ASKED if !event.gate_id.is_empty() => {
                waits.entry(event.gate_id.clone()).or_insert(now.clone());
            }
            ANSWERED if !event.gate_id.is_empty() => {
                if let Some(from) = waits.remove(&event.gate_id) {
                    timeline.spans.push(TimelineSpan::new(
                        SpanKind::WaitForUser,
                        &event.gate_id,
                        0,
                        from.pair(),
                        now.pair(),
                        SpanEnd::Done,
                    ));
                }
            }
            "run_blocked" => {
                for (card, work) in &mut open {
                    if let Some(from) = work.from.take() {
                        timeline.spans.push(TimelineSpan::new(
                            SpanKind::Work,
                            card,
                            work.attempt,
                            from.pair(),
                            now.pair(),
                            SpanEnd::Blocked,
                        ));
                    }
                }
                if block.is_none() {
                    let reason = plain_reason(&reason_of(event));
                    block = Some(TimelineSpan {
                        code: text(event, "code"),
                        paths: named_paths(&reason),
                        reason,
                        seq: event.seq,
                        ..TimelineSpan::new(
                            SpanKind::Blocked,
                            card,
                            0,
                            now.pair(),
                            ("", now.ms),
                            SpanEnd::Going,
                        )
                    });
                }
            }
            "run_resumed" => {
                if let Some(mut span) = block.take() {
                    end_at(&mut span, &now, SpanEnd::Done);
                    span.resumed_by.clone_from(&event.actor);
                    span.resume_reason = text(event, "reason");
                    timeline.spans.push(span);
                }
                for work in open.values_mut() {
                    work.from.get_or_insert_with(|| now.clone());
                }
            }
            "run_succeeded" | "run_failed" | "run_picked" | "run_canceled" => {
                let ended = SpanEnd::RunEnded;
                for (card, work) in std::mem::take(&mut open) {
                    close(&mut timeline, &card, work, &now, ended);
                }
                for (gate, from) in std::mem::take(&mut waits) {
                    timeline.spans.push(TimelineSpan::new(
                        SpanKind::WaitForUser,
                        &gate,
                        0,
                        from.pair(),
                        now.pair(),
                        ended,
                    ));
                }
                if let Some(mut span) = block.take() {
                    end_at(&mut span, &now, ended);
                    timeline.spans.push(span);
                }
                timeline.marks.push(TimelineMark {
                    status: event.kind.trim_start_matches("run_").to_owned(),
                    detail: plain_reason(&text(event, "reason")),
                    actor: event.actor.clone(),
                    ..mark(MarkKind::Ended, "")
                });
                timeline.ended_at.clone_from(&now.text);
                timeline.ended_ms = now.ms;
            }
            _ => {}
        }
    }
    // What still goes on is drawn up to the last event; the reader
    // stretches it to now.
    timeline.last_ms = floor;
    let last = ("", floor);
    for (card, work) in std::mem::take(&mut open) {
        if let Some(from) = &work.from {
            timeline.spans.push(TimelineSpan::new(
                SpanKind::Work,
                &card,
                work.attempt,
                from.pair(),
                last,
                SpanEnd::Going,
            ));
        }
        timeline.marks.extend(work.sent_again);
    }
    for (gate, from) in waits {
        timeline.spans.push(TimelineSpan::new(
            SpanKind::WaitForUser,
            &gate,
            0,
            from.pair(),
            last,
            SpanEnd::Going,
        ));
    }
    if let Some(mut span) = block {
        span.until_ms = floor;
        span.ms = floor - span.from_ms;
        timeline.spans.push(span);
    }
    let of = |kinds: &[SpanKind]| {
        union(
            timeline
                .spans
                .iter()
                .filter(|span| kinds.contains(&span.kind))
                .map(|span| (span.from_ms, span.until_ms)),
        )
    };
    let worked = of(&[SpanKind::Work]);
    let blocked = of(&[SpanKind::Blocked]);
    let busy = of(&[SpanKind::Work, SpanKind::Blocked]);
    let waited = of(&[SpanKind::WaitForUser]);
    timeline.worked_ms = length(&worked);
    timeline.blocked_ms = length(&blocked);
    // A wait while a step worked or the run stood blocked is counted there.
    timeline.waited_ms = length(&waited) - length(&overlap(&waited, &busy));
    timeline.spans.sort_by_key(|span| span.from_ms);
    timeline.marks.sort_by_key(|mark| mark.at_ms);
    timeline
}

/// Ends a block at `now`.
fn end_at(span: &mut TimelineSpan, now: &Clock, end: SpanEnd) {
    span.until.clone_from(&now.text);
    span.until_ms = now.ms;
    span.ms = now.ms - span.from_ms;
    span.end = end;
}

/// Ends `work`'s last stretch at `now`, and keeps its second dispatch as a
/// mark unless the output came at once.
fn close(timeline: &mut RunTimeline, card: &str, work: Open, now: &Clock, end: SpanEnd) {
    if let Some(from) = &work.from {
        timeline.spans.push(TimelineSpan::new(
            SpanKind::Work,
            card,
            work.attempt,
            from.pair(),
            now.pair(),
            end,
        ));
    }
    if let Some(mark) = work.sent_again
        && (end != SpanEnd::Done || now.ms.saturating_sub(mark.at_ms) > REATTACH_MS)
    {
        timeline.marks.push(mark);
    }
}

/// `stretches` merged: sorted, none overlapping.
fn union(stretches: impl Iterator<Item = (u64, u64)>) -> Vec<(u64, u64)> {
    let mut stretches: Vec<(u64, u64)> = stretches.filter(|(f, u)| u > f).collect();
    stretches.sort_unstable();
    let mut merged: Vec<(u64, u64)> = Vec::new();
    for (from, until) in stretches {
        match merged.last_mut() {
            Some(last) if from <= last.1 => last.1 = last.1.max(until),
            _ => merged.push((from, until)),
        }
    }
    merged
}

/// Where two merged sets of stretches overlap.
fn overlap(a: &[(u64, u64)], b: &[(u64, u64)]) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    for &(af, au) in a {
        for &(bf, bu) in b {
            let (from, until) = (af.max(bf), au.min(bu));
            if until > from {
                out.push((from, until));
            }
        }
    }
    out
}

fn length(stretches: &[(u64, u64)]) -> u64 {
    stretches.iter().map(|(from, until)| until - from).sum()
}

fn text(event: &RunEvent, name: &str) -> String {
    event
        .data
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// A block's or failure's reason: its detail, else its reason.
fn reason_of(event: &RunEvent) -> String {
    let detail = text(event, "detail");
    if detail.is_empty() {
        text(event, "reason")
    } else {
        detail
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// One ledger event at `ts` (hh:mm:ss on a fixed day).
    fn event(seq: u64, ts: &str, kind: &str, card: &str, attempt: i64, data: Value) -> RunEvent {
        RunEvent {
            timestamp: format!("2026-11-30T{ts}Z"),
            run_id: "run_a".into(),
            seq,
            kind: kind.into(),
            actor: "agent:ahjo".into(),
            card_id: card.into(),
            attempt,
            data: data.as_object().cloned().unwrap_or_default(),
            ..Default::default()
        }
    }

    fn gate(mut e: RunEvent) -> RunEvent {
        e.gate_id = std::mem::take(&mut e.card_id);
        e
    }

    fn by(mut e: RunEvent, actor: &str) -> RunEvent {
        e.actor = actor.into();
        e
    }

    /// Verified Change run_77cd…: the owner worked 22 min, Ahjo shut down
    /// under it and the run stood blocked 2 h 28 min until the user
    /// resumed it; the old "took 2h 50m" hid that.
    #[test]
    fn a_shutdown_under_a_step_is_a_block_and_not_work() {
        let events = [
            event(1, "11:20:40", "run_started", "", 0, json!({})),
            event(
                2,
                "11:20:40",
                "card_started",
                "inp",
                0,
                json!({"card_kind": "input_card"}),
            ),
            event(
                3,
                "11:20:40",
                "card_output",
                "inp",
                0,
                json!({"status": "done"}),
            ),
            event(
                4,
                "11:20:41",
                "card_started",
                "fmn_owner",
                1,
                json!({"card_kind": "step"}),
            ),
            event(5, "11:20:41", "seat_dispatch", "fmn_owner", 1, json!({})),
            event(
                6,
                "11:43:11",
                "run_blocked",
                "",
                0,
                json!({"code": "coordinator_shutdown",
                "reason": "Ahjo shut down while the run was going; resume to continue"}),
            ),
            by(
                event(
                    7,
                    "14:11:01",
                    "run_resumed",
                    "",
                    0,
                    json!({"reason": "Agent finished"}),
                ),
                "user",
            ),
            event(
                8,
                "14:11:02",
                "seat_result",
                "fmn_owner",
                1,
                json!({"status": "ok"}),
            ),
            event(
                9,
                "14:11:02",
                "card_output",
                "fmn_owner",
                1,
                json!({"status": "done"}),
            ),
            gate(event(
                10,
                "14:11:02",
                "gate_verdict",
                "gate_complete",
                1,
                json!({"verdict": "pass", "reason": "check output_contains: found",
                "input_ref": {"origin": {"card_id": "fmn_owner", "attempt": 1}}}),
            )),
            event(
                11,
                "14:11:02",
                "run_succeeded",
                "",
                0,
                json!({"final": true}),
            ),
        ];
        let timeline = project_timeline("run_a", &events);
        assert_eq!(timeline.blocked_ms, (2 * 3600 + 27 * 60 + 50) * 1000);
        assert_eq!(timeline.worked_ms, (22 * 60 + 30 + 1) * 1000);
        let work: Vec<_> = timeline
            .spans
            .iter()
            .filter(|s| s.kind == SpanKind::Work)
            .map(|s| (s.card_id.as_str(), s.attempt, s.end))
            .collect();
        // The input card is no work; the step's attempt is cut by the block.
        assert_eq!(
            work,
            [
                ("fmn_owner", 1, SpanEnd::Blocked),
                ("fmn_owner", 1, SpanEnd::Done)
            ]
        );
        let block = timeline
            .spans
            .iter()
            .find(|s| s.kind == SpanKind::Blocked)
            .unwrap();
        assert_eq!(block.code, "coordinator_shutdown");
        assert_eq!(block.resumed_by, "user");
        assert_eq!(block.end, SpanEnd::Done);
        assert!(block.reason.starts_with("Ahjo shut down"));
        assert_eq!(timeline.ended_at, "2026-11-30T14:11:02Z");
        let kinds: Vec<_> = timeline.marks.iter().map(|m| m.kind).collect();
        assert_eq!(
            kinds,
            [MarkKind::Answered, MarkKind::Verdict, MarkKind::Ended]
        );
        assert_eq!(timeline.marks[1].card_id, "gate_complete");
        assert_eq!(timeline.marks[1].status, "pass");
        assert_eq!(
            (timeline.marks[1].judged.as_str(), timeline.marks[1].attempt),
            ("fmn_owner", 1)
        );
    }

    /// Design a surface run_bf21…: the place's designer answered and was
    /// sent its brief again in the same second, which the timeline names;
    /// an engine reattaching a seat whose output follows at once is not.
    #[test]
    fn a_brief_sent_again_after_an_answer_is_marked_and_a_reattach_is_not() {
        let events = [
            event(1, "18:37:15", "run_started", "", 0, json!({})),
            event(
                2,
                "18:37:15",
                "card_started",
                "fmn_place",
                1,
                json!({"card_kind": "step"}),
            ),
            event(
                3,
                "18:37:15",
                "card_started",
                "fmn_words",
                1,
                json!({"card_kind": "step"}),
            ),
            event(
                4,
                "18:47:23",
                "seat_result",
                "fmn_place",
                1,
                json!({"status": "ok"}),
            ),
            event(5, "18:47:23", "seat_dispatch", "fmn_place", 1, json!({})),
            event(
                6,
                "18:49:51",
                "seat_result",
                "fmn_words",
                1,
                json!({"status": "ok"}),
            ),
            event(7, "18:49:51", "seat_dispatch", "fmn_words", 1, json!({})),
            event(
                8,
                "18:49:52",
                "card_output",
                "fmn_words",
                1,
                json!({"status": "done"}),
            ),
            event(
                9,
                "18:50:43",
                "error",
                "fmn_place",
                0,
                json!({"code": "seat_stuck",
                "detail": "seat_stuck: the agent was sent its brief (executor_error)"}),
            ),
            event(
                10,
                "18:50:43",
                "run_blocked",
                "fmn_place",
                0,
                json!({"code": "seat_stuck"}),
            ),
            by(
                event(11, "18:50:55", "run_resumed", "", 0, json!({})),
                "agent:ahjo",
            ),
            event(
                12,
                "18:55:29",
                "card_started",
                "fmn_place",
                2,
                json!({"card_kind": "step"}),
            ),
            by(
                event(
                    13,
                    "18:59:05",
                    "run_canceled",
                    "",
                    0,
                    json!({"reason": "stuck three times", "final": true}),
                ),
                "agent:ahjo",
            ),
        ];
        let timeline = project_timeline("run_a", &events);
        let again: Vec<_> = timeline
            .marks
            .iter()
            .filter(|m| m.kind == MarkKind::SentAgain)
            .map(|m| (m.card_id.as_str(), m.at.as_str()))
            .collect();
        assert_eq!(again, [("fmn_place", "2026-11-30T18:47:23Z")]);
        let problem = timeline
            .marks
            .iter()
            .find(|m| m.kind == MarkKind::Problem)
            .unwrap();
        assert_eq!(problem.detail, "The agent was sent its brief");
        // Attempt 1 is replaced by attempt 2, which the stop ends.
        let place: Vec<_> = timeline
            .spans
            .iter()
            .filter(|s| s.card_id == "fmn_place" && s.kind == SpanKind::Work)
            .map(|s| (s.attempt, s.end))
            .collect();
        assert_eq!(
            place,
            [
                (1, SpanEnd::Blocked),
                (1, SpanEnd::Replaced),
                (2, SpanEnd::RunEnded)
            ]
        );
        let ended = timeline.marks.last().unwrap();
        assert_eq!(
            (ended.kind, ended.status.as_str(), ended.actor.as_str()),
            (MarkKind::Ended, "canceled", "agent:ahjo")
        );
    }

    #[test]
    fn a_user_gate_waits_until_answered_and_a_going_run_is_left_open() {
        let events = [
            event(1, "10:00:00", "run_started", "", 0, json!({})),
            event(
                2,
                "10:00:00",
                "card_started",
                "fmn_a",
                1,
                json!({"card_kind": "step"}),
            ),
            event(
                3,
                "10:05:00",
                "card_output",
                "fmn_a",
                1,
                json!({"status": "done"}),
            ),
            gate(event(
                4,
                "10:05:00",
                "user_input_requested",
                "gate_u",
                0,
                json!({}),
            )),
            gate(event(
                5,
                "10:25:00",
                "user_verdict_recorded",
                "gate_u",
                0,
                json!({}),
            )),
            event(
                6,
                "10:25:01",
                "card_started",
                "fmn_b",
                1,
                json!({"card_kind": "step"}),
            ),
            event(7, "10:26:01", "seat_dispatch", "fmn_b", 1, json!({})),
        ];
        let timeline = project_timeline("run_a", &events);
        assert_eq!(timeline.waited_ms, 20 * 60 * 1000);
        assert!(timeline.ended_at.is_empty());
        let going = timeline.spans.last().unwrap();
        assert_eq!(
            (
                going.card_id.as_str(),
                going.end,
                going.until.as_str(),
                going.ms
            ),
            ("fmn_b", SpanEnd::Going, "", 60_000)
        );
    }

    /// A time that cannot be read is counted and stands at the event
    /// before; one at the start stands at the first readable time, never
    /// at 1970. A clock that steps back is held, and the span's text and
    /// milliseconds agree.
    #[test]
    fn unreadable_and_backward_times_are_placed_and_counted_never_dropped() {
        let mut first = event(1, "10:00:00", "run_started", "", 0, json!({}));
        first.timestamp = String::new();
        let mut lost = event(4, "10:00:00", "seat_dispatch", "fmn_a", 1, json!({}));
        lost.timestamp = "yesterday".into();
        let events = [
            first,
            event(
                2,
                "10:00:00",
                "card_started",
                "fmn_a",
                1,
                json!({"card_kind": "step"}),
            ),
            event(
                3,
                "10:10:00",
                "card_started",
                "fmn_b",
                1,
                json!({"card_kind": "step"}),
            ),
            lost,
            // The clock stepped back two minutes across a restart.
            event(
                5,
                "10:08:00",
                "card_output",
                "fmn_a",
                1,
                json!({"status": "done"}),
            ),
            event(
                6,
                "10:20:00",
                "card_output",
                "fmn_b",
                1,
                json!({"status": "done"}),
            ),
        ];
        let timeline = project_timeline("run_a", &events);
        assert_eq!(timeline.unreadable, 2);
        assert_eq!(timeline.started_at, "2026-11-30T10:00:00Z");
        let a = &timeline.spans[0];
        assert_eq!(
            (a.card_id.as_str(), a.from.as_str(), a.until.as_str()),
            ("fmn_a", "2026-11-30T10:00:00Z", "2026-11-30T10:10:00Z")
        );
        assert_eq!(a.ms, a.until_ms - a.from_ms);
        assert_eq!(a.ms, 10 * 60_000);
        assert_eq!(timeline.worked_ms, 20 * 60_000);

        let none = project_timeline("run_a", &[RunEvent::default(), RunEvent::default()]);
        assert_eq!(none.unreadable, 2);
        assert!(none.spans.is_empty() && none.started_at.is_empty());
    }

    /// A gate that waits while the run stands blocked counts once, as the
    /// block: the parts never add up to more than the run took.
    #[test]
    fn a_wait_under_a_block_counts_once() {
        let events = [
            event(1, "10:00:00", "run_started", "", 0, json!({})),
            gate(event(
                2,
                "10:00:00",
                "user_input_requested",
                "gate_u",
                0,
                json!({}),
            )),
            event(
                3,
                "10:10:00",
                "run_blocked",
                "",
                0,
                json!({"code": "coordinator_shutdown"}),
            ),
            by(
                event(4, "10:40:00", "run_resumed", "", 0, json!({})),
                "user",
            ),
            gate(event(
                5,
                "10:50:00",
                "user_verdict_recorded",
                "gate_u",
                0,
                json!({}),
            )),
            event(6, "10:50:00", "run_succeeded", "", 0, json!({})),
        ];
        let timeline = project_timeline("run_a", &events);
        assert_eq!(timeline.blocked_ms, 30 * 60_000);
        assert_eq!(timeline.waited_ms, 20 * 60_000);
        let took = timeline.ended_ms - timeline.started_ms;
        assert!(timeline.worked_ms + timeline.blocked_ms + timeline.waited_ms <= took);
        let block = timeline
            .spans
            .iter()
            .find(|s| s.kind == SpanKind::Blocked)
            .unwrap();
        assert_eq!(block.seq, 3);
    }
}
