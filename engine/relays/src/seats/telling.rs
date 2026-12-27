//! What Ahjo tells a working seat besides its brief: that its working time
//! runs out, and that a worker it leads is gone. The ledger takes each note
//! first and refuses one the seat already had, so a node that takes up the
//! dispatch after a restart tells nothing twice. A seat that asks something
//! gets its notes once it has its answer.
use super::{SEAT_ASKS, SeatId, SeatSide};
use crate::{AttemptLimits, ExecutionEvent, ExecutionSink};
use serde_json::{Value, json};
use std::{
    collections::{HashSet, VecDeque},
    time::{Duration, Instant, SystemTime},
};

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
    /// In the ledger, and not yet in the seat.
    untold: VecDeque<String>,
}

impl Telling<'_> {
    /// Tells the seat what has come up since the last call.
    pub async fn tell(&mut self) {
        self.lose_workers().await;
        self.warn();
        while let Some(text) = self.state.untold.front() {
            match self.seats.notify(self.dispatch, text).await {
                Err(error) if error.code == SEAT_ASKS => return,
                // The text may be there to read: again would be twice.
                Err(error) => eprintln!(
                    "ahjo: dispatch {} may not have been told {text:?}: {error}",
                    self.dispatch
                ),
                Ok(()) => {}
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
            let data = json!({"dispatch_id":self.dispatch,"limit_id":warning.limit_id,"relay":warning.relay,"text":warning.text});
            if self.claim("limit_warning", self.seat, data) {
                self.state.untold.push_back(warning.text.clone());
            }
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
            let data = json!({"mode":"agentic-leader","observer":"ahjo-seat","phase":"work","outcome":"gone","anomaly":true,"seat_id":worker,"lead_seat":self.seat,"session_ref":format!("terminal:{name}")});
            if self.claim("worker_observation", worker, data) {
                self.state.untold.push_back(format!(
                    "Worker {worker} (session {name}) is gone. Continue without that worker."
                ));
            }
        }
    }

    /// Whether the ledger took the note, so that the seat is told.
    fn claim(&self, kind: &str, seat: &str, data: Value) -> bool {
        self.sink
            .emit(ExecutionEvent {
                kind: kind.into(),
                seat_id: seat.into(),
                data: data.as_object().cloned().unwrap_or_default(),
            })
            .is_ok()
    }
}
