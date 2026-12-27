//! Resume a blocked run from its durable snapshots.
use crate::coordinator::Control;
use crate::{Coordinator, RunEvent};
use ahjo_relay_model::{ResumeRequest, RunProjection, RunStart};
use std::{
    io,
    path::PathBuf,
    sync::{Arc, MutexGuard},
};

/// Who resumes a run whose quota is back.
pub(crate) const QUOTA_BACK: &str = "ahjo:quota";

/// Whether Ahjo itself resumed the run, rather than a person or an agent.
pub(crate) fn by_ahjo(actor: &str) -> bool {
    [crate::run_recovery::RESTART, QUOTA_BACK].contains(&actor)
}

impl Coordinator {
    /// Waits for the worker of a run that is recorded as blocked, which has
    /// only its own end left to do: whoever read the block may resume at once.
    fn last_worker_ends(&self, id: &str) {
        let control = self.inner.controls.lock().unwrap().get(id).cloned();
        if let Some(control) = control
            && self.run(id).is_ok_and(|run| run.status == "blocked")
        {
            let done = control.done.lock().unwrap();
            drop(control.finished.wait_while(done, |done| !*done).unwrap());
        }
    }

    /// The end of the worker of the run `id`. It gives up its control before
    /// it says it is done, so it never takes away that of the worker after it.
    pub(crate) fn let_go(&self, id: &str, control: &Control, mut done: MutexGuard<bool>) {
        self.inner.controls.lock().unwrap().remove(id);
        *done = true;
        control.finished.notify_all();
    }

    pub fn resume(&self, id: &str, request: ResumeRequest) -> Result<RunProjection, crate::Error> {
        self.resume_block(id, request, None)
    }

    /// Whether run `id` is still blocked by its event `block`.
    pub(crate) fn stands_at(&self, id: &str, block: u64) -> bool {
        self.run(id).is_ok_and(|run| {
            let last = run.events.iter().rfind(|e| e.kind == "run_blocked");
            run.status == "blocked" && last.is_some_and(|e| e.seq == block)
        })
    }

    /// Makes the block that Ahjo could not resume run `id` from one for a
    /// person, saying why. Not where the run went on or ended meanwhile, and
    /// not as the node stops: the next one resumes it.
    pub(crate) fn block_unresumed(
        &self,
        id: &str,
        block: u64,
        why: &crate::Error,
    ) -> io::Result<()> {
        let _admission = self.inner.admission.lock().unwrap();
        let stopping = &self.inner.shutting_down;
        if stopping.load(std::sync::atomic::Ordering::Acquire)
            || self.inner.controls.lock().unwrap().contains_key(id)
        {
            return Ok(());
        }
        let events = self.ledger(id)?.read().map_err(crate::error::to_io)?;
        let from = events.iter().rposition(|e| e.seq == block);
        let Some(from) = from else { return Ok(()) };
        // The resume may have been recorded before it failed.
        let since: Vec<_> = (events[from + 1..].iter())
            .filter(|e| e.kind.starts_with("run_"))
            .collect();
        match since[..] {
            [] => self.append(
                id,
                RunEvent {
                    kind: "run_resumed".into(),
                    actor: QUOTA_BACK.into(),
                    timestamp: crate::run_storage::now(),
                    data: serde_json::json!({"resumed_by":QUOTA_BACK,"resumed_from_seq":block})
                        .as_object()
                        .unwrap()
                        .clone(),
                    ..Default::default()
                },
            )?,
            [resumed] if resumed.kind == "run_resumed" && resumed.actor == QUOTA_BACK => {}
            _ => return Ok(()),
        }
        // The seats it kept are the next resume's.
        let mut blocked = events[from].clone();
        blocked.epoch = 0;
        blocked.timestamp = crate::run_storage::now();
        blocked.data.remove("resume_at");
        let reason = format!(
            "The agent's quota is back, but Ahjo could not go on with the run: {why}. Resume to try again"
        );
        let says =
            serde_json::json!({"code":"resume_failed","reason":reason,"resume_policy":"explicit"});
        blocked.data.extend(says.as_object().unwrap().clone());
        self.append(id, blocked)
    }

    /// Resumes run `id`; given a `block`, only while that event blocks it.
    pub(crate) fn resume_block(
        &self,
        id: &str,
        request: ResumeRequest,
        block: Option<u64>,
    ) -> Result<RunProjection, crate::Error> {
        self.last_worker_ends(id);
        (|| -> io::Result<RunProjection> {
        let _admission = self.inner.admission.lock().unwrap();
        if self
            .inner
            .shutting_down
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "coordinator is shutting down",
            ));
        }
        if self.inner.controls.lock().unwrap().contains_key(id) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "run is working",
            ));
        }
        let ledger = self.ledger(id)?;
        let events = ledger.read().map_err(crate::error::to_io)?;
        crate::gate_replay::validate(&events)?;
        crate::old_user_gates::validate(&events)?;
        crate::code_binding::validate_run(self, id, &events)?;
        let projection = crate::project_run(&events, id).map_err(crate::error::to_io)?;
        if projection.status != "blocked" || !projection.resume_allowed {
            // Left at a user gate by an older node: say so here too.
            if projection.block_code == "invalid_gate_kind" {
                let relay = self.frozen_relay(id).map_err(crate::error::to_io)?;
                crate::old_user_gates::refuse_resuming(id, &relay)
                    .map_err(io::Error::other)?;
            }
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "run cannot resume",
            ));
        }
        if block.is_some_and(|block| !self.stands_at(id, block)) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "the run went on already",
            ));
        }
        if request.take_fail && projection.block_code != "invalid_judge_result" {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "take-fail requires an invalid judge result",
            ));
        }
        if let Some(refusal) = crate::run_limit::resume_refusal(
            &projection.resume_policy,
            request.grant,
            request.pick_best,
        ) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, refusal));
        }
        if let Some(event) = crate::run_worker::pending_finalization(self, id)? {
            let actor = if request.actor.is_empty() { crate::DEFAULT_ACTOR } else { &request.actor };
            self.append(id, RunEvent {
                kind: "run_resumed".into(),
                actor: actor.into(),
                timestamp: crate::run_storage::now(),
                data: serde_json::json!({"resumed_from_seq":events.last().map(|event| event.seq)}).as_object().unwrap().clone(),
                ..Default::default()
            })?;
            // What the run folder changed at belonged to the block it left.
            crate::run_folder::forget_changes(self, id)?;
            crate::run_worker::finalize(
                self,
                id,
                std::path::Path::new(&projection.cwd),
                crate::run_left_seats::keep_sessions(&events),
                event,
            )?;
            return self.run(id).map_err(crate::error::to_io);
        }
        let runs = self.inner.root.join("runs");
        let relay = crate::fault::frozen_relay(&runs, id)?;
        // As at a start: a whole run goes on only if nobody decides a gate
        // but code or a judge, after a restart too. A one-step run never
        // reaches a gate.
        let single = events[0]
            .data
            .get("step_id")
            .and_then(|v| v.as_str())
            .is_some_and(|step| !step.is_empty());
        if !single {
            crate::old_user_gates::refuse_resuming(id, &relay).map_err(io::Error::other)?;
        }
        let bindings = crate::fault::frozen_bindings(&runs, id)?;
        let actor = if request.actor.is_empty() {
            crate::DEFAULT_ACTOR
        } else {
            &request.actor
        };
        let blocked = events
            .iter()
            .rev()
            .find(|e| e.kind == "run_blocked")
            .expect("blocked projection has a block");
        if request.take_fail
            && !events
                .iter()
                .any(|e| e.kind == "gate_evaluating" && e.gate_id == blocked.gate_id)
        {
            return Err(io::Error::other("missing gate evaluation"));
        }
        // One more allowance of the knob the block spent, as the ledger
        // records who gave it: one round, or the card's time or tokens again.
        let grant = if request.grant {
            let refused = || {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "this block is not a spent limit, so there is nothing to grant: resume without --grant",
                )
            };
            let use_ = crate::limits::LimitUse::recorded(blocked).ok_or_else(refused)?;
            let amount = crate::limits::grant_amount(&relay, &use_).ok_or_else(refused)?;
            Some(serde_json::json!({"limit_id":use_.limit_id,"kind":use_.kind,"amount":amount}))
        } else {
            None
        };
        let pending = blocked
            .data
            .get("pending_output")
            .filter(|value| !value.is_null());
        let redispatch_node = pending
            .and_then(|p| p.get("step_id"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let redispatch_attempt = pending
            .and_then(|p| p.get("attempt"))
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let mut data = serde_json::json!({"judge_verdict":if request.take_fail {"fail"} else {""},"blocked_gate_id":blocked.gate_id,"resume_mode":if request.mode == ahjo_relay_model::ResumeMode::Redispatch {"redispatch"} else {"reattach"},"redispatch_step_id":if request.mode == ahjo_relay_model::ResumeMode::Redispatch {redispatch_node} else {""},"redispatch_attempt":if request.mode == ahjo_relay_model::ResumeMode::Redispatch {redispatch_attempt} else {0},"resumed_by":actor,"resumed_from_seq":blocked.seq}).as_object().unwrap().clone();
        if let Some(grant) = grant {
            data.insert("grant".into(), grant);
        }
        if request.pick_best {
            // The resumed run picks before anything else (run_pick::on_resume).
            data.insert("pick_best".into(), true.into());
        }
        if !request.reason.trim().is_empty() {
            data.insert("reason".into(), request.reason.trim().into());
        }
        self.append(
            id,
            RunEvent {
                kind: "run_resumed".into(),
                actor: actor.into(),
                timestamp: crate::run_storage::now(),
                data,
                ..Default::default()
            },
        )?;
        // What the run folder changed at belonged to the block it left.
        crate::run_folder::forget_changes(self, id)?;
        let start = RunStart {
            relay: projection.relay_slug,
            input_card_id: projection.input_card_id,
            step_id: events[0]
                .data
                .get("step_id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .into(),
            expected_rev: projection.relay_rev,
            cwd: projection.cwd.clone(),
            repository: projection.repository.clone(),
            base: projection.base.clone(),
            keep_sessions: crate::run_left_seats::keep_sessions(&events),
            context_paths: projection.context_paths,
            issue: projection.issue,
            actor: projection.started_by,
            inputs: projection
                .inputs
                .into_iter()
                .map(|i| (i.name, i.value))
                .collect(),
            ..Default::default()
        };
        let control = Arc::new(Control::default());
        let workspace = PathBuf::from(&start.cwd);
        let blocked = blocked.clone();
        let may_ask_to_go_on = !by_ahjo(actor);
        self.inner
            .controls
            .lock()
            .unwrap()
            .insert(id.into(), control.clone());
        let owner = self.clone();
        let run_id = id.to_owned();
        self.spawn_worker(move || {
            let resolved = crate::run_reattach::resolve(
                &owner,
                &run_id,
                &relay,
                &start,
                &workspace,
                &control,
                crate::run_reattach::ResumeDispatches {
                    blocked: &blocked,
                    mode: request.mode,
                    may_ask_to_go_on,
                },
            );
            if control.stopping.load(std::sync::atomic::Ordering::Acquire)
                || control.canceled.load(std::sync::atomic::Ordering::Acquire)
                || matches!(resolved, Ok(true))
            {
                crate::run_worker::execute(
                    owner, run_id, relay, bindings, start, workspace, control,
                );
                return;
            }
            if let Err(error) = resolved {
                let events = owner
                    .ledger(&run_id)
                    .and_then(|ledger| ledger.read().map_err(crate::error::to_io))
                    .unwrap_or_default();
                let open = crate::run_open_dispatch::unresolved(&events);
                let pending = crate::run_recovery::pending_capture(&events);
                let code = crate::run_recovery::publication_error_code(&error.to_string());
                let _ = owner.append(&run_id, RunEvent { kind:"run_blocked".into(), timestamp:crate::run_storage::now(), data:serde_json::json!({"code":code,"reason":error.to_string(),"resume_allowed":true,"resume_policy":"explicit","open_dispatches":open.iter().map(|e| &e.data).collect::<Vec<_>>(),"pending_output":pending}).as_object().unwrap().clone(), ..Default::default() });
            }
            owner.let_go(&run_id, &control, control.done.lock().unwrap());
        });
        self.run(id).map_err(crate::error::to_io)
     })().map_err(crate::error::io)
    }
}
