//! Restart interrupted runs from their durable snapshots.
use crate::Coordinator;
use crate::coordinator::Control;
use ahjo_relay_model::RunStart;
use std::{io, path::PathBuf, sync::Arc};

/// Who resumes a run that a restart took up again.
pub(crate) const RESTART: &str = "ahjo:restart";

impl Coordinator {
    pub(crate) fn recover(&self) -> io::Result<()> {
        let runs = self.inner.root.join("runs");
        let mut interrupted = Vec::new();
        for entry in std::fs::read_dir(&runs)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let Some(id) = name.strip_suffix(".ndjson") else {
                continue;
            };
            if self.inner.unmigrated.contains_key(id) {
                continue;
            }
            let projection = self.run(id).map_err(crate::error::to_io)?;
            if projection.r#final {
                continue;
            }
            if crate::run_worker::pending_finalization(self, id)?.is_some() {
                if projection.status != "blocked" {
                    self.append(id, crate::run_worker::finalization_block(
                        "Ahjo stopped while closing the run's seats and workspaces; resume to finish cleanup".into(),
                    ))?;
                }
                interrupted.push(id.to_owned());
                continue;
            }
            if projection.status == "blocked" {
                // A blocked epoch cannot accept completion events. Leave the
                // evidence staged for the resume, the restart's or a
                // person's, to reconcile.
                if projection.resume_allowed {
                    let events = self.ledger(id)?.read().map_err(crate::error::to_io)?;
                    let open = crate::run_open_dispatch::unresolved(&events);
                    let block = events.iter().rev().find(|e| e.kind == "run_blocked");
                    if let [dispatch] = open.as_slice()
                        && block
                            .and_then(|b| b.data.get("open_dispatches"))
                            .and_then(|v| v.as_array())
                            .is_some_and(|refs| {
                                refs.len() == 1
                                    && refs[0].get("dispatch_id")
                                        == dispatch.data.get("dispatch_id")
                            })
                    {
                        let relay = ahjo_relay_model::Relay::parse(&std::fs::read_to_string(
                            runs.join(format!("{id}.snapshot.toml")),
                        )?)
                        .map_err(|e| io::Error::other(e.to_string()))?;
                        crate::run_reattach::stage_completed(self, id, &relay, dispatch);
                    }
                }
                // A shutdown left this run's seats working and said so; the
                // restart takes them up again as it does after a crash. Every
                // other block waits for a person, and so does a shutdown
                // block an older node wrote or one that overtook an abort.
                if projection.block_code == "coordinator_shutdown"
                    && projection.resume_policy == "restart"
                {
                    interrupted.push(id.to_owned());
                }
                continue;
            }
            let events = self.ledger(id)?.read().map_err(crate::error::to_io)?;
            if let Some(pending) = events.iter().rev().find(|pending| {
                pending.kind == "output_capture_pending"
                    && !crate::run_capture::discarded(&events, pending)
                    && !events.iter().any(|event| {
                        (event.kind == "card_output" || event.kind == "card_output_pending")
                            && event.card_id == pending.card_id
                            && event.attempt == pending.attempt
                    })
            }) {
                self.append(id, crate::RunEvent {
                    kind: "run_blocked".into(), card_id: pending.card_id.clone(), actor: "archond".into(), timestamp: crate::run_storage::now(),
                    data: serde_json::json!({"code":"coordinator_shutdown","reason":"Ahjo stopped while keeping the step's outputs; resume to keep them","blocked_card_id":pending.card_id,"resume_allowed":true,"resume_policy":"explicit","pending_output":{"step_id":pending.card_id,"attempt":pending.attempt,"output":pending.data}}).as_object().unwrap().clone(),
                    ..Default::default()
                })?;
                interrupted.push(id.to_owned());
                continue;
            }
            let relay = ahjo_relay_model::Relay::parse(&std::fs::read_to_string(
                runs.join(format!("{id}.snapshot.toml")),
            )?)
            .map_err(|e| io::Error::other(e.to_string()))?;
            let events = self.ledger(id)?.read().map_err(crate::error::to_io)?;
            let step_id = events[0]
                .data
                .get("step_id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_owned();
            let start = RunStart {
                relay: projection.relay_slug,
                input_card_id: projection.input_card_id,
                step_id,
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
            let finalizing = events
                .iter()
                .rev()
                .take_while(|event| event.kind != "run_resumed" && event.kind != "run_started")
                .any(|event| {
                    event.kind == "seat_cleanup"
                        && event.data.get("cause").and_then(|v| v.as_str()) == Some("run_final")
                });
            let open = crate::run_open_dispatch::unresolved(&events);
            let mut recovery_error = None;
            if !finalizing
                && let [dispatch] = open.as_slice()
                && !events.iter().any(|error| {
                    error.kind == "error"
                        && error.card_id == dispatch.card_id
                        && error.seq > dispatch.seq
                })
                && let Err(error) = crate::run_reattach::recover_completed(
                    self, id, &relay, &start, &workspace, &control, dispatch,
                )
            {
                recovery_error = Some(error.to_string());
            }
            let events = self.ledger(id)?.read().map_err(crate::error::to_io)?;
            let open: Vec<_> = crate::run_open_dispatch::unresolved(&events)
                .into_iter()
                .filter(|dispatch| !crate::run_open_dispatch::failed_completion(&events, dispatch))
                .collect();
            let pending = pending_capture(&events);
            // A command the crash cut short may have done half its work:
            // running it again is a person's call, so no resume follows.
            let command = (!finalizing && recovery_error.is_none())
                .then(|| crate::command_step::cut_short(&relay, &events))
                .flatten();
            // What the command started outlived the crash: stop it, so a
            // resumed attempt never runs beside it.
            let killed =
                command.is_some() && crate::command_step::stop_left_running(&relay, &events);
            // An older node's run toward a gate the user decides never goes
            // on, so its block says that, not to resume it. A one-step run
            // never reaches a gate, as at a start and a resume.
            let refused = (!finalizing
                && recovery_error.is_none()
                && command.is_none()
                && start.step_id.is_empty())
            .then(|| crate::authoring::refuse_resuming_user_gates(id, &relay).err())
            .flatten();
            let restarted = recovery_error.is_none() && command.is_none() && refused.is_none();
            let code = if let Some(error) = &recovery_error {
                publication_error_code(error)
            } else if finalizing {
                "run_finalization_interrupted"
            } else if command.is_some() {
                "command_interrupted"
            } else if let Some(refused) = &refused {
                &refused.code
            } else {
                "coordinator_interrupted"
            };
            let reason = match (&recovery_error, &command) {
                (Some(error), _) => error.clone(),
                (None, None) if let Some(refused) = &refused => refused.message.clone(),
                (None, Some(step)) => format!(
                    "Ahjo stopped before it kept the result of step {:?}'s command, which may have done some or all of its work. Check what it did before you resume: that runs it again from the start",
                    relay.card_name(step)
                ),
                (None, None) if open.is_empty() => {
                    "Ahjo restarted between steps; resume to continue".into()
                }
                (None, None) => {
                    "Ahjo restarted while a step was working; resume to pick it up".into()
                }
            };
            if !finalizing {
                self.append(id, crate::RunEvent { kind:"error".into(), timestamp:crate::run_storage::now(), data:serde_json::json!({"code":"coordinator_interrupted","message":if open.is_empty() {"coordinator restarted between steps"} else {"coordinator restarted with open dispatches"},"open_dispatches":open.iter().map(|e| &e.data).collect::<Vec<_>>()}).as_object().unwrap().clone(), ..Default::default() })?;
            }
            let mut data = serde_json::json!({"code":code,"reason":reason,"resume_allowed":refused.is_none(),"resume_policy":if refused.is_none() {"explicit"} else {"authoring"},"open_dispatches":open.iter().map(|e| &e.data).collect::<Vec<_>>(),"pending_output":pending}).as_object().unwrap().clone();
            // The gate it was left at, for the run's page to name.
            let gate = (refused.is_some())
                .then(|| self.run(id).map_err(crate::error::to_io))
                .transpose()?
                .and_then(|run| run.waiting_gates.into_iter().next())
                .map(|gate| gate.gate_id)
                .unwrap_or_default();
            if let Some(step) = command {
                data.insert("blocked_card_id".into(), step.into());
            }
            if !gate.is_empty() {
                data.insert("blocked_gate_id".into(), gate.clone().into());
            }
            if killed {
                data.insert("command_group_killed".into(), true.into());
            }
            self.append(
                id,
                crate::RunEvent {
                    kind: "run_blocked".into(),
                    gate_id: gate,
                    timestamp: crate::run_storage::now(),
                    data,
                    ..Default::default()
                },
            )?;
            if restarted {
                interrupted.push(id.to_owned());
            }
        }
        for id in interrupted {
            self.resume_after_restart(&id);
        }
        Ok(())
    }

    /// A restart is not a decision: reattach what the restart cut short, as
    /// `run resume` would. When the evidence is missing, the resume blocks the
    /// run again and choices that discard work stay the user's.
    fn resume_after_restart(&self, id: &str) {
        let request = ahjo_relay_model::ResumeRequest {
            actor: RESTART.into(),
            ..Default::default()
        };
        if let Err(error) = self.resume(id, request) {
            eprintln!("run {id} stays blocked after restart: {error}");
        }
    }
}

pub(crate) fn publication_error_code(detail: &str) -> &'static str {
    [
        "output_not_kept",
        "invalid_output_ref",
        "unavailable_output_ref",
    ]
    .into_iter()
    .find(|code| detail.contains(code))
    .unwrap_or("workspace_publication_failed")
}

pub(crate) fn pending_capture(events: &[crate::RunEvent]) -> Option<serde_json::Value> {
    events.iter().rev().find(|event| event.kind == "output_capture_pending" && !crate::run_capture::discarded(events, event) && !events.iter().any(|output| matches!(output.kind.as_str(), "card_output" | "card_output_pending") && output.card_id == event.card_id && output.attempt == event.attempt)).map(|event| serde_json::json!({"step_id":event.card_id,"attempt":event.attempt,"output":event.data}))
}
