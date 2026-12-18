//! Fence dispatch, allow active turns to settle, then detach their observers.
use crate::{Coordinator, coordinator::Control};
use std::{
    io,
    sync::{Arc, Mutex, MutexGuard, TryLockError, atomic::Ordering},
    time::{Duration, Instant},
};

fn lock_until<T>(lock: &Mutex<T>, deadline: Instant) -> io::Result<MutexGuard<'_, T>> {
    loop {
        match lock.try_lock() {
            Ok(guard) => return Ok(guard),
            Err(TryLockError::Poisoned(error)) => return Ok(error.into_inner()),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(
                    deadline
                        .saturating_duration_since(Instant::now())
                        .min(Duration::from_millis(5)),
                );
            }
            Err(TryLockError::WouldBlock) => {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "relay shutdown deadline exceeded acquiring lock",
                ));
            }
        }
    }
}

fn wake(control: &Control, deadline: Instant) -> io::Result<()> {
    if let Some(wake) = lock_until(&control.wake, deadline)?.as_ref() {
        let _ = wake.send(());
    }
    Ok(())
}

fn wait(control: &Control, deadline: Instant) -> io::Result<bool> {
    loop {
        if *lock_until(&control.done, deadline)? {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        std::thread::sleep(
            deadline
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(5)),
        );
    }
}

impl Coordinator {
    pub fn shutdown(&self, deadline: Instant) -> Result<(), crate::Error> {
        (|| -> io::Result<()> {
            self.inner.shutting_down.store(true, Ordering::Release);
            let controls = {
                let _admission = lock_until(&self.inner.admission, deadline)?;
                let controls: Vec<_> = lock_until(&self.inner.controls, deadline)?
                    .values()
                    .cloned()
                    .collect();
                for control in &controls {
                    control.stopping.store(true, Ordering::Release);
                }
                controls
            };
            for control in &controls {
                wake(control, deadline)?;
            }
            let grace = (Instant::now() + Duration::from_secs(5)).min(deadline);
            for control in &controls {
                let _ = wait(control, grace);
            }
            for control in &controls {
                if !*lock_until(&control.done, deadline)? {
                    control.canceled.store(true, Ordering::Release);
                    wake(control, deadline)?;
                }
            }
            for control in &controls {
                if !wait(control, deadline)? {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "relay workers did not stop before shutdown deadline",
                    ));
                }
            }
            // A worker that is done still holds the coordinator, and with it
            // the state directory's lock, until its thread ends.
            while Arc::strong_count(&self.inner.workers) > 1 {
                if Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "relay workers did not end before shutdown deadline",
                    ));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(())
        })()
        .map_err(crate::error::io)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_relay_model::RunStart;

    /// A run an older node started that waits on the user's gate, with its
    /// worker idle until woken:
    /// a worker still looping would see a stop begin and end the run by
    /// itself before the test's abort reached it.
    fn waiting_on_a_gate(label: &str) -> (std::path::PathBuf, Coordinator, String) {
        let root = ahjo_testkit::fresh_dir(label).join("relays");
        std::fs::create_dir_all(root.join("relays")).unwrap();
        let solo = include_str!("../tests/parity/runs/relays/solo-lab.relay.toml")
            .replace("to = \"end_done:in\"", "to = \"gate_review:in\"");
        std::fs::write(
            root.join("relays/hello.relay.toml"),
            format!(
                "{solo}\n[[gate]]\nid = \"gate_review\"\ntitle = \"Review\"\nkinds = [\"user\"]\n\n[[end]]\nid = \"end_rejected\"\ntitle = \"Rejected\"\noutcome = \"rejected\"\n\n[[wire]]\nid = \"edge_pass\"\nfrom = \"gate_review:pass\"\nto = \"end_done:in\"\n\n[[wire]]\nid = \"edge_fail\"\nfrom = \"gate_review:fail\"\nto = \"end_rejected:in\"\n"
            ),
        )
        .unwrap();
        let c = Coordinator::open(
            &root,
            crate::RunSettings::default(),
            Box::new(crate::LabExecutor),
        )
        .unwrap();
        let id = c
            .start_relay_as_old_node(RunStart {
                relay: "hello".into(),
                input_card_id: "inp_hello".into(),
                expected_rev: 1,
                inputs: [("brief".into(), "hello".into())].into(),
                ..Default::default()
            })
            .unwrap();
        let deadline = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(20));
        let control = c.inner.controls.lock().unwrap().get(&id).cloned().unwrap();
        while c.run(&id).unwrap().waiting_gates.is_empty() || !control.idle.load(Ordering::Acquire)
        {
            assert!(Instant::now() < deadline, "the run never reached its gate");
            std::thread::sleep(Duration::from_millis(5));
        }
        (root, c, id)
    }

    /// The node has begun to stop (the first thing `shutdown` does) and has
    /// not yet woken the run's worker.
    fn stop_begins(c: &Coordinator, id: &str) {
        c.inner.shutting_down.store(true, Ordering::Release);
        let control = c.inner.controls.lock().unwrap().get(id).cloned().unwrap();
        control.stopping.store(true, Ordering::Release);
    }

    #[test]
    fn an_abort_as_the_node_stops_a_run_waiting_on_a_gate_is_kept() {
        let (root, c, id) = waiting_on_a_gate("shutdown-abort-gate");
        stop_begins(&c, &id);
        let run = c.abort(&id, "user", "not needed").unwrap();
        assert_eq!(run.status, "blocked", "{run:?}");
        assert_eq!(run.resume_policy, "explicit");
        let block = c
            .ledger(&id)
            .unwrap()
            .read()
            .unwrap()
            .into_iter()
            .rev()
            .find(|e| e.kind == "run_blocked")
            .unwrap();
        assert_eq!(block.data["aborted_by"], "user");
        c.shutdown(Instant::now() + Duration::from_secs(10))
            .unwrap();
        drop(c);

        // The next node leaves it to the person, who aborts it again.
        let c = Coordinator::open(
            &root,
            crate::RunSettings::default(),
            Box::new(crate::LabExecutor),
        )
        .unwrap();
        let run = c.run(&id).unwrap();
        assert_eq!(run.status, "blocked");
        assert!(!run.events.iter().any(|e| e.kind == "run_resumed"));
        assert_eq!(
            c.abort(&id, "user", "not needed").unwrap().status,
            "canceled"
        );
        drop(c);
        std::fs::remove_dir_all(root.parent().unwrap()).unwrap();
    }

    /// A worker says it is done before its thread ends, and holds the state
    /// directory's lock until then.
    #[test]
    fn a_shutdown_waits_until_the_last_worker_lets_go_of_the_lock() {
        let root = ahjo_testkit::fresh_dir("shutdown-late-worker").join("relays");
        let open = || {
            Coordinator::open(
                &root,
                crate::RunSettings::default(),
                Box::new(crate::LabExecutor),
            )
        };
        let c = open().unwrap();
        let (finish, finished) = std::sync::mpsc::channel::<()>();
        let held = c.clone();
        c.spawn_worker(move || {
            finished.recv().unwrap();
            drop(held);
        });
        let late = c
            .shutdown(Instant::now() + Duration::from_millis(40))
            .unwrap_err();
        assert!(late.message.contains("did not end"), "{}", late.message);
        finish.send(()).unwrap();
        c.shutdown(Instant::now() + ahjo_testkit::timeout(Duration::from_secs(10)))
            .unwrap();
        drop(c);
        drop(open().unwrap());
        std::fs::remove_dir_all(root.parent().unwrap()).unwrap();
    }

    #[test]
    fn an_abort_the_stopping_node_cannot_record_says_so() {
        let (root, c, id) = waiting_on_a_gate("shutdown-abort-unrecorded");
        stop_begins(&c, &id);
        unwritable(&root, &id);
        let error = c.abort(&id, "user", "not needed").unwrap_err();
        assert!(
            error.message.starts_with(
                "Ahjo stopped the run as it shut down but could not record where it stopped, or that it is being aborted: "
            ),
            "{}",
            error.message
        );
        c.shutdown(Instant::now() + Duration::from_secs(10))
            .unwrap();
        drop(c);
        std::fs::remove_dir_all(root.parent().unwrap()).unwrap();
    }
    /// Outside a shutdown too: the run's worker ends it for the abort, and
    /// what it could not write comes back to whoever aborted.
    #[test]
    fn an_abort_whose_run_end_cannot_be_recorded_says_so() {
        let (root, c, id) = waiting_on_a_gate("abort-unrecorded");
        unwritable(&root, &id);
        let error = c.abort(&id, "user", "not needed").unwrap_err();
        assert!(
            error
                .message
                .starts_with("The run stopped, but Ahjo could not record how it ended: "),
            "{}",
            error.message
        );
        c.shutdown(Instant::now() + Duration::from_secs(10))
            .unwrap();
        drop(c);
        std::fs::remove_dir_all(root.parent().unwrap()).unwrap();
    }
    /// The run's ledger cannot take another event: a folder stands where it
    /// was, which even root cannot append to.
    fn unwritable(root: &std::path::Path, id: &str) {
        let ledger = root.join("runs").join(format!("{id}.ndjson"));
        std::fs::rename(&ledger, ledger.with_extension("aside")).unwrap();
        std::fs::create_dir(&ledger).unwrap();
    }
    #[test]
    fn lock_acquisition_obeys_the_deadline() {
        let lock = Mutex::new(false);
        let _held = lock.lock().unwrap();
        let start = Instant::now();
        assert_eq!(
            lock_until(&lock, start + Duration::from_millis(40))
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
        assert!(start.elapsed() < Duration::from_secs(1));
    }
}
