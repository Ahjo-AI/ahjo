//! Resumes each run whose block names when Ahjo goes on with it
//! (`resume_at`), once then. The ledger keeps the time, so a node that starts
//! again waits on; one coordinator owns a state directory, and a resume here
//! is for one block only, so no block is ever resumed twice. A run it cannot
//! resume waits for a person instead.
use crate::coordinator::Inner;
use crate::{Coordinator, RunEvent};
use ahjo_relay_model::ResumeRequest;
use std::{
    collections::BTreeMap,
    sync::{Arc, Condvar, Mutex, Weak},
};
use time::{Duration, OffsetDateTime, format_description::well_known::Rfc3339};

/// The longest sleep: the machine may sleep too, or its clock be set.
const LOOK_AGAIN: std::time::Duration = std::time::Duration::from_secs(30);
/// When a resume that could be neither made nor recorded is tried again.
const RETRY: Duration = Duration::minutes(30);

/// The runs that wait for a time.
#[derive(Default)]
pub(crate) struct Timer {
    waits: Mutex<Waits>,
    changed: Condvar,
}

#[derive(Default)]
struct Waits {
    /// By run id, when it goes on and the block that says so.
    runs: BTreeMap<String, (OffsetDateTime, u64)>,
    stopped: bool,
}

/// A run whose time has come. Its hold on the workers' count goes last, so a
/// shutdown waits until the coordinator is let go of.
struct Due {
    id: String,
    block: u64,
    coordinator: Coordinator,
    _held: Arc<()>,
}

impl Timer {
    /// Notes the time in `block`, a `run_blocked` of run `id`, if it has one.
    pub fn note(&self, id: &str, block: &RunEvent) {
        let at = block.data.get("resume_at").and_then(|v| v.as_str());
        if let Some(at) = at.and_then(|at| OffsetDateTime::parse(at, &Rfc3339).ok()) {
            self.set(id, at, block.seq);
        }
    }

    fn set(&self, id: &str, at: OffsetDateTime, block: u64) {
        self.waits
            .lock()
            .unwrap()
            .runs
            .insert(id.into(), (at, block));
        self.changed.notify_all();
    }

    /// No run is resumed from here on.
    pub fn stop(&self) {
        self.waits.lock().unwrap().stopped = true;
        self.changed.notify_all();
    }

    /// Waits for the next run whose time comes; none once stopped.
    fn next(&self, inner: &Weak<Inner>) -> Option<Due> {
        let mut waits = self.waits.lock().unwrap();
        loop {
            if waits.stopped {
                return None;
            }
            let now = OffsetDateTime::now_utc();
            let first = waits.runs.iter().min_by_key(|(_, (at, _))| *at);
            let sleep = match first {
                Some((id, &(at, block))) if at <= now => {
                    let id = id.clone();
                    waits.runs.remove(&id);
                    let inner = inner.upgrade()?;
                    return Some(Due {
                        id,
                        block,
                        _held: inner.workers.clone(),
                        coordinator: Coordinator { inner },
                    });
                }
                Some((_, &(at, _))) => (at - now).unsigned_abs().min(LOOK_AGAIN),
                None => {
                    waits = self.changed.wait(waits).unwrap();
                    continue;
                }
            };
            waits = self.changed.wait_timeout(waits, sleep).unwrap().0;
        }
    }
}

/// Starts resuming the runs of `inner`, until its timer is stopped.
pub(crate) fn start(inner: &Arc<Inner>) {
    let timer = inner.timer.clone();
    let inner = Arc::downgrade(inner);
    std::thread::spawn(move || {
        while let Some(due) = timer.next(&inner) {
            let request = ResumeRequest {
                actor: crate::run_resume::QUOTA_BACK.into(),
                ..Default::default()
            };
            let resumed = (due.coordinator).resume_block(&due.id, request, Some(due.block));
            // A person hears of it: nobody watches a run that goes on by
            // itself, and what refused it now would do so again.
            if let Err(error) = resumed
                && let Err(unsaid) = (due.coordinator).block_unresumed(&due.id, due.block, &error)
            {
                eprintln!(
                    "ahjo: run {} could not go on: {error}; nor could its ledger say so: {unsaid}",
                    due.id
                );
                timer.set(&due.id, OffsetDateTime::now_utc() + RETRY, due.block);
            }
        }
    });
}
