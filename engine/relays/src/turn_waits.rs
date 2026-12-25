//! Waits inside a seat's turn, which the run's ledger cannot see (it
//! records the turn, not what happened in it), read from the seat's own
//! conversation and placed on the run's timeline: a build or test queued
//! for a heavy slot, a CI watch, a sleep or poll loop (ahjo-s6ug).

use crate::run_conversation::Here;
use ahjo_relay_model::{RunTimeline, SeatConversation, SpanKind, TurnWait, TurnWaitKind};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// A wait shorter than this is part of working, not worth a mark.
const LONG_MS: u64 = 30_000;

fn text_at(ms: u64) -> String {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
        .ok()
        .and_then(|at| at.format(&Rfc3339).ok())
        .unwrap_or_default()
}

/// What a command waited for by its command line, when it is a wait.
fn waits_for(tool: &str, command: &str) -> Option<TurnWaitKind> {
    let command = command.trim();
    let watch = command.contains("gh run watch")
        || (command.contains("gh pr checks") && command.contains("--watch"));
    let sleeps = tool == "Sleep"
        || command.starts_with("sleep ")
        || (command.contains("sleep ")
            && (command.contains("until ") || command.contains("while ")));
    if watch {
        Some(TurnWaitKind::Ci)
    } else if sleeps {
        Some(TurnWaitKind::Sleep)
    } else {
        None
    }
}

fn said(kind: TurnWaitKind) -> &'static str {
    match kind {
        TurnWaitKind::Heavy => "Waited for a heavy slot",
        TurnWaitKind::Ci => "Watched CI",
        TurnWaitKind::Sleep => "Slept or polled",
    }
}

/// The long waits in one seat's conversation for one attempt, each cut to
/// the attempt's work span `within` (Unix ms).
pub(crate) fn waits(told: &SeatConversation, within: (u64, u64)) -> Vec<TurnWait> {
    let mut waits = Vec::new();
    for action in told.said.iter().flat_map(|said| &said.actions) {
        // The line that tells the wait counts only for a command that asks
        // for room: one that prints an old log of it did not wait.
        let ran_heavy = action.target.contains("ahjo host run")
            || (action.target.split_whitespace())
                .any(|word| word == "heavy" || word.ends_with("run_gpu_job.sh"));
        let (kind, ms) = if ran_heavy && action.queued_ms >= LONG_MS {
            (TurnWaitKind::Heavy, action.queued_ms)
        } else if action.took_ms >= LONG_MS
            && let Some(kind) = waits_for(&action.tool, &action.target)
        {
            (kind, action.took_ms)
        } else {
            continue;
        };
        let from_ms = action.at_ms.max(within.0);
        let until_ms = (action.at_ms + ms).min(within.1);
        if until_ms <= from_ms {
            continue;
        }
        waits.push(TurnWait {
            kind,
            card_id: told.step_id.clone(),
            attempt: told.attempt,
            seat_id: told.seat_id.clone(),
            from: text_at(from_ms),
            from_ms,
            until: text_at(until_ms),
            until_ms,
            ms: until_ms - from_ms,
            said: said(kind).to_owned(),
            command: action.target.clone(),
        });
    }
    waits
}

impl crate::Coordinator {
    /// Puts on `timeline` the waits inside each seat's turn in each work
    /// span, from the conversations this node keeps. A seat whose
    /// conversation is elsewhere or not told adds none; one that cannot be
    /// read is named in `turn_waits_error`, and the rest still show.
    pub fn read_turn_waits(&self, run: &str, timeline: &mut RunTimeline, here: &Here) {
        let Ok(relay) = self.frozen_relay(run) else {
            return;
        };
        let mut unread = Vec::new();
        let worked: Vec<_> = (timeline.spans.iter())
            .filter(|span| span.kind == SpanKind::Work)
            .map(|span| {
                (
                    span.card_id.clone(),
                    span.attempt,
                    (span.from_ms, span.until_ms),
                )
            })
            .collect();
        for (card, attempt, within) in worked {
            let Some(step) = relay.step(&card) else {
                continue;
            };
            for seat in &step.seats {
                match self.conversation(run, &card, Some(&seat.id), Some(attempt), here) {
                    Ok(told) => timeline.turn_waits.extend(waits(&told, within)),
                    // The seat sat out this attempt.
                    Err(error) if error.code == "not_found" => {}
                    Err(error) => unread.push(format!(
                        "{card} attempt {attempt} seat {}: {}",
                        seat.id, error.message
                    )),
                }
            }
        }
        timeline.turn_waits.sort_by_key(|wait| wait.from_ms);
        timeline.turn_waits_error = unread.join("; ");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_relay_model::{Action, Said};

    fn action(at_ms: u64, tool: &str, target: &str, took_ms: u64, queued_ms: u64) -> Action {
        Action {
            at_ms,
            tool: tool.into(),
            target: target.into(),
            path: String::new(),
            diff: String::new(),
            took_ms,
            queued_ms,
            failed: false,
            times: 1,
        }
    }

    /// A heavy queue, a CI watch and a poll loop are waits; a long build,
    /// a short sleep and a printed log of heavy's are not; a wait is cut to its attempt's span.
    #[test]
    fn long_waits_are_told_and_held_inside_the_attempt() {
        let told = SeatConversation {
            step_id: "stp_land".into(),
            seat_id: "seat_1".into(),
            attempt: 2,
            said: vec![Said {
                actions: vec![
                    action(
                        1_000,
                        "Bash",
                        "heavy run --memory 8 -- cargo test",
                        400_000,
                        240_000,
                    ),
                    action(500_000, "Bash", "cargo build", 300_000, 0),
                    action(
                        900_000,
                        "Bash",
                        "gh run watch 123 --exit-status",
                        600_000,
                        0,
                    ),
                    action(
                        1_600_000,
                        "Bash",
                        "until test -f done; do sleep 5; done",
                        90_000,
                        0,
                    ),
                    action(1_700_000, "Bash", "sleep 10", 10_000, 0),
                    action(1_710_000, "Bash", "cat checks.log", 1_000, 69_000),
                    action(
                        1_800_000,
                        "Bash",
                        "ahjo host run --memory 4 -- make",
                        90_000,
                        80_000,
                    ),
                    action(
                        1_900_000,
                        "Bash",
                        "/srv/gpu-lock/run_gpu_job.sh note train",
                        90_000,
                        70_000,
                    ),
                ],
                ..Said::default()
            }],
            ..SeatConversation::default()
        };
        let waits = waits(&told, (0, 1_950_000));
        let got: Vec<_> = waits
            .iter()
            .map(|w| (w.kind, w.from_ms, w.until_ms, w.said.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (
                    TurnWaitKind::Heavy,
                    1_000,
                    241_000,
                    "Waited for a heavy slot"
                ),
                (TurnWaitKind::Ci, 900_000, 1_500_000, "Watched CI"),
                (TurnWaitKind::Sleep, 1_600_000, 1_690_000, "Slept or polled"),
                (
                    TurnWaitKind::Heavy,
                    1_800_000,
                    1_880_000,
                    "Waited for a heavy slot"
                ),
                (
                    TurnWaitKind::Heavy,
                    1_900_000,
                    1_950_000,
                    "Waited for a heavy slot"
                ),
            ]
        );
        assert_eq!(waits[1].card_id, "stp_land");
        assert_eq!(waits[1].attempt, 2);
        assert_eq!(waits[1].command, "gh run watch 123 --exit-status");
    }
}
