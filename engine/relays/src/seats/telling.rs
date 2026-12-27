//! What Ahjo tells a working seat besides its brief: that its working time
//! runs out, and that a worker it leads is gone. The ledger claims each note
//! first and refuses one it has, so each is one note however many nodes see
//! its reason. A seat that asks something gets its notes once it has its
//! answer, which may be after a restart: so each paste is recorded apart from
//! the claim, as a [`SEAT_NOTE`], before it is made. The ledger refuses a
//! second one ([`paste_refused`]) unless the seat is known to have refused the
//! first. A node that stops between the two leaves a note that may have been
//! pasted, and nobody pastes it again.
use super::{SEAT_ASKS, SeatId, SeatSide};
use crate::{AttemptLimits, ExecutionEvent, ExecutionSink, RunEvent};
use serde_json::{Value, json};
use std::{
    collections::{HashSet, VecDeque},
    time::{Duration, Instant, SystemTime},
};

/// The event of a note's paste: which note, and whether it is `pasting` or was
/// `refused` by a seat that asks something.
pub(crate) const SEAT_NOTE: &str = "seat_note";
/// In a claim, that its pastes are recorded. A node from before they were
/// pasted a note as it claimed it.
const PASTES_RECORDED: &str = "pastes_recorded";

/// A note: the kind of its claim, and what it is about, which is a Limit card
/// or a worker.
#[derive(Clone)]
struct Note {
    claim: &'static str,
    about: String,
    text: String,
}

/// What a claim is about.
fn about(claim: &RunEvent) -> &str {
    match claim.data.get("limit_id").and_then(Value::as_str) {
        Some(limit) => limit,
        None => &claim.seat_id,
    }
}

/// The seat a claim's note is for: a lost worker's lead, or the claim's own.
fn told(claim: &RunEvent) -> &str {
    let lead = claim.data.get("lead_seat").and_then(Value::as_str);
    lead.unwrap_or(&claim.seat_id)
}

/// Whether this claim of a note is to be pasted still: its pastes are
/// recorded, and the last of them, if any, was refused by the seat.
fn unpasted(events: &[RunEvent], claim: &RunEvent) -> bool {
    let last = events.iter().rev().find(|event| {
        event.kind == SEAT_NOTE
            && (&event.card_id, event.attempt) == (&claim.card_id, claim.attempt)
            && event.seat_id == told(claim)
            && event.data.get("claim") == Some(&claim.kind.as_str().into())
            && event.data.get("about") == Some(&about(claim).into())
    });
    claim.data.get(PASTES_RECORDED) == Some(&true.into())
        && last.is_none_or(|last| last.data.get("status") == Some(&"refused".into()))
}

/// Whether the ledger refuses this [`SEAT_NOTE`]: a note is pasted only once
/// it is claimed for this attempt, and only once, as far as anyone knows.
pub(crate) fn paste_refused(events: &[RunEvent], paste: &RunEvent) -> bool {
    paste.data.get("status") == Some(&"pasting".into())
        && !events.iter().any(|claim| {
            (&claim.card_id, claim.attempt) == (&paste.card_id, paste.attempt)
                && paste.seat_id == told(claim)
                && paste.data.get("claim") == Some(&claim.kind.as_str().into())
                && paste.data.get("about") == Some(&about(claim).into())
                && unpasted(events, claim)
        })
}

/// Whether the step's running attempt was to be warned by this Limit card and
/// has not been told yet.
pub(crate) fn warning_untold(events: &[RunEvent], step: &str, limit_id: &str) -> bool {
    let started = (events.iter()).rfind(|e| e.kind == "card_started" && e.card_id == step);
    started.is_some_and(|started| {
        events.iter().any(|claim| {
            claim.kind == "limit_warning"
                && (&claim.card_id, claim.attempt) == (&started.card_id, started.attempt)
                && about(claim) == limit_id
                && unpasted(events, claim)
        })
    })
}

/// The notes of one dispatch.
pub(super) struct Telling<'a> {
    pub seats: &'a dyn SeatSide,
    /// The dispatch, and the seat definition that works on it.
    pub dispatch: &'a str,
    pub seat: &'a str,
    /// Its step's environment.
    pub node: &'a str,
    pub limits: &'a AttemptLimits,
    /// The workers it leads: each one's definition and its seat.
    pub workers: Vec<(String, SeatId)>,
    pub sink: &'a ExecutionSink,
    pub state: State,
}

#[derive(Default)]
pub(super) struct State {
    /// The Limit cards whose warning came due.
    warned: HashSet<String>,
    gone: HashSet<String>,
    looked: Option<Instant>,
    /// Claimed, here or by a node before, and not yet in the seat.
    untold: VecDeque<Note>,
}

impl Telling<'_> {
    /// Tells the seat what has come up since the last call.
    pub async fn tell(&mut self) {
        self.lose_workers().await;
        self.warn();
        while let Some(note) = self.state.untold.front() {
            if self.seats.asks(self.dispatch) {
                return;
            }
            // Refused, another node pasted it or this seat is not to have it.
            if self.record(note, "pasting") {
                match self.seats.notify(self.dispatch, &note.text).await {
                    Err(error) if error.code == SEAT_ASKS => {
                        self.record(note, "refused");
                        return;
                    }
                    // The text may be there to read: again would be twice.
                    Err(error) => eprintln!(
                        "ahjo: dispatch {} may not have been told {:?}: {error}",
                        self.dispatch, note.text
                    ),
                    Ok(()) => {}
                }
            }
            self.state.untold.pop_front();
        }
    }

    fn warn(&mut self) {
        for warning in &self.limits.warnings {
            if warning.at > SystemTime::now() || !self.state.warned.insert(warning.limit_id.clone())
            {
                continue;
            }
            let data = json!({"dispatch_id":self.dispatch,"limit_id":warning.limit_id,"relay":warning.relay,"text":warning.text,PASTES_RECORDED:true});
            self.emit("limit_warning", self.seat, data);
            self.state.untold.push_back(Note {
                claim: "limit_warning",
                about: warning.limit_id.clone(),
                text: warning.text.clone(),
            });
        }
    }

    async fn lose_workers(&mut self) {
        if (self.state.looked).is_some_and(|at| at.elapsed() < Duration::from_secs(1)) {
            return;
        }
        self.state.looked = Some(Instant::now());
        for (worker, seat) in &self.workers {
            if self.state.gone.contains(worker) {
                continue;
            }
            if self.seats.away(self.node).is_some() {
                return;
            }
            let alive = self.seats.seat_alive(seat);
            if !matches!(
                tokio::time::timeout(Duration::from_millis(250), alive).await,
                Ok(Ok(false))
            ) {
                continue;
            }
            self.state.gone.insert(worker.clone());
            let name = &seat.session_name;
            let data = json!({"mode":"agentic-leader","observer":"ahjo-seat","phase":"work","outcome":"gone","anomaly":true,"seat_id":worker,"lead_seat":self.seat,"session_ref":format!("terminal:{name}"),PASTES_RECORDED:true});
            self.emit("worker_observation", worker, data);
            self.state.untold.push_back(Note {
                claim: "worker_observation",
                about: worker.clone(),
                text: format!(
                    "Worker {worker} (session {name}) is gone. Continue without that worker."
                ),
            });
        }
    }

    /// Whether the ledger took the note's paste, or its refusal.
    fn record(&self, note: &Note, status: &str) -> bool {
        let data = json!({"dispatch_id":self.dispatch,"claim":note.claim,"about":note.about,"status":status});
        self.emit(SEAT_NOTE, self.seat, data)
    }

    fn emit(&self, kind: &str, seat: &str, data: Value) -> bool {
        self.sink
            .emit(ExecutionEvent {
                kind: kind.into(),
                seat_id: seat.into(),
                data: data.as_object().cloned().unwrap_or_default(),
            })
            .is_ok()
    }
}
