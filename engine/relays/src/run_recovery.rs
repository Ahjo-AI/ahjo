//! Restart interrupted runs from their durable snapshots.
use crate::coordinator::Control;
use crate::fault::Fault;
use crate::{BindingsSnapshot, Coordinator};
use ahjo_relay_model::RunStart;
use std::{
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

/// Who resumes a run that a restart took up again.
pub(crate) const RESTART: &str = "ahjo:restart";

impl Coordinator {
    /// Takes up the runs a stop or a crash left going. One that cannot be
    /// taken up is set aside with why, nothing more is written to it, and the
    /// others go on.
    pub(crate) fn recover(&self) -> io::Result<()> {
        let runs = self.inner.root.join("runs");
        let mut interrupted = Vec::new();
        for id in crate::links::names_in(&runs, ".ndjson")? {
            if self.inner.set_aside.lock().unwrap().runs.contains_key(&id) {
                continue;
            }
            match self.recover_run(&runs, &id) {
                Ok(true) => interrupted.push(id),
                Ok(false) => {}
                Err(NotTaken { said, detail }) => {
                    eprintln!("ahjo: run {id} was not taken up when Ahjo started: {detail}");
                    self.inner.set_aside.lock().unwrap().runs.insert(id, said);
                }
            }
        }
        for id in interrupted {
            self.resume_after_restart(&id);
        }
        Ok(())
    }

    /// Takes up run `id`; true when it is to be resumed once every run was
    /// looked at.
    fn recover_run(&self, runs: &Path, id: &str) -> Result<bool, NotTaken> {
        let projection = match self.run(id) {
            Ok(run) => run,
            // Gone since it was listed, or a file no run could have.
            Err(error) if error.code == "not_found" => return Ok(false),
            Err(error) => return Err(NotTaken::fault(&error.message)),
        };
        if projection.r#final {
            return Ok(false);
        }
        let finishing = crate::run_worker::pending_finalization(self, id);
        if (finishing.map_err(|error| NotTaken::fault(&error.to_string()))?).is_some() {
            if projection.status != "blocked" {
                self.append(id, crate::run_worker::finalization_block(
                        "Ahjo stopped while closing the run's seats and workspaces; resume to finish cleanup".into(),
                    ))?;
            }
            return Ok(true);
        }
        if projection.status == "blocked" {
            // A blocked epoch cannot accept completion events. Leave the
            // evidence staged for the resume, the restart's or a
            // person's, to reconcile.
            if projection.resume_allowed {
                let events = self.ledger(id)?.read().map_err(crate::error::to_io)?;
                // No resume takes it on: its block says so instead.
                if let Some(refused) = refused_at_gate(runs, id, &events) {
                    self.append(
                        id,
                        crate::RunEvent {
                            kind: "run_resumed".into(),
                            actor: RESTART.into(),
                            timestamp: crate::run_storage::now(),
                            ..Default::default()
                        },
                    )?;
                    let old = events.iter().rfind(|e| e.kind == "run_blocked");
                    let kept = ["open_dispatches", "pending_output"]
                        .into_iter()
                        .filter_map(|key| {
                            let value = old?.data.get(key)?;
                            Some((key.to_owned(), value.clone()))
                        });
                    self.append(id, block_at_gate(&refused, &events, kept.collect()))?;
                    return Ok(false);
                }
                let open = crate::run_open_dispatch::unresolved(&events);
                let block = events.iter().rev().find(|e| e.kind == "run_blocked");
                if let [dispatch] = open.as_slice()
                    && block
                        .and_then(|b| b.data.get("open_dispatches"))
                        .and_then(|v| v.as_array())
                        .is_some_and(|refs| {
                            refs.len() == 1
                                && refs[0].get("dispatch_id") == dispatch.data.get("dispatch_id")
                        })
                {
                    let relay = frozen(runs, id, "snapshot.toml", ahjo_relay_model::Relay::parse)?;
                    crate::run_reattach::stage_completed(self, id, &relay, dispatch);
                }
            }
            // A shutdown left this run's seats working and said so; the
            // restart takes them up again as it does after a crash. Every
            // other block waits for a person, and so does a shutdown
            // block an older node wrote or one that overtook an abort.
            return Ok(projection.block_code == "coordinator_shutdown"
                && projection.resume_policy == "restart");
        }
        let events = self.ledger(id)?.read().map_err(crate::error::to_io)?;
        let refused = refused_at_gate(runs, id, &events);
        if refused.is_none()
            && let Some(pending) = events.iter().rev().find(|pending| {
                pending.kind == "output_capture_pending"
                    && !crate::run_capture::discarded(&events, pending)
                    && !events.iter().any(|event| {
                        (event.kind == "card_output" || event.kind == "card_output_pending")
                            && event.card_id == pending.card_id
                            && event.attempt == pending.attempt
                    })
            })
        {
            self.append(id, crate::RunEvent {
                    kind: "run_blocked".into(), card_id: pending.card_id.clone(), actor: "archond".into(), timestamp: crate::run_storage::now(),
                    data: serde_json::json!({"code":"coordinator_shutdown","reason":"Ahjo stopped while keeping the step's outputs; resume to keep them","blocked_card_id":pending.card_id,"resume_allowed":true,"resume_policy":"explicit","pending_output":{"step_id":pending.card_id,"attempt":pending.attempt,"output":pending.data}}).as_object().unwrap().clone(),
                    ..Default::default()
                })?;
            return Ok(true);
        }
        let relay = frozen(runs, id, "snapshot.toml", ahjo_relay_model::Relay::parse)?;
        // Only looked at: a run whose agents cannot be read is set aside too.
        frozen(runs, id, "bindings.toml", |text| {
            toml::from_str::<BindingsSnapshot>(text)
                .map_err(|error| crate::Error::new("", error.to_string()))
        })?;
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
        let killed = command.is_some() && crate::command_step::stop_left_running(&relay, &events);
        let refused = refused.filter(|_| !finalizing);
        let restarted = recovery_error.is_none() && command.is_none();
        if let Some(refused) = &refused {
            let mut data = serde_json::json!({"open_dispatches":open.iter().map(|e| &e.data).collect::<Vec<_>>(),"pending_output":pending}).as_object().unwrap().clone();
            if let Some(step) = command {
                data.insert("blocked_card_id".into(), step.into());
            }
            if killed {
                data.insert("command_group_killed".into(), true.into());
            }
            if let Some(error) = recovery_error {
                data.insert(
                    "detail".into(),
                    format!(
                        "{}. What its last step made could not be kept: {error}",
                        refused.message
                    )
                    .into(),
                );
            }
            self.append(id, interrupted_error(&open))?;
            self.append(id, block_at_gate(refused, &events, data))?;
            return Ok(false);
        }
        let code = if let Some(error) = &recovery_error {
            publication_error_code(error)
        } else if finalizing {
            "run_finalization_interrupted"
        } else if command.is_some() {
            "command_interrupted"
        } else {
            "coordinator_interrupted"
        };
        let reason = match (&recovery_error, &command) {
            (Some(error), _) => error.clone(),
            (None, Some(step)) => format!(
                "Ahjo stopped before it kept the result of step {:?}'s command, which may have done some or all of its work. Check what it did before you resume: that runs it again from the start",
                relay.card_name(step)
            ),
            (None, None) if open.is_empty() => {
                "Ahjo restarted between steps; resume to continue".into()
            }
            (None, None) => "Ahjo restarted while a step was working; resume to pick it up".into(),
        };
        if !finalizing {
            self.append(id, interrupted_error(&open))?;
        }
        let mut data = serde_json::json!({"code":code,"reason":reason,"resume_allowed":true,"resume_policy":"explicit","open_dispatches":open.iter().map(|e| &e.data).collect::<Vec<_>>(),"pending_output":pending}).as_object().unwrap().clone();
        if let Some(step) = command {
            data.insert("blocked_card_id".into(), step.into());
        }
        if killed {
            data.insert("command_group_killed".into(), true.into());
        }
        self.append(
            id,
            crate::RunEvent {
                kind: "run_blocked".into(),
                timestamp: crate::run_storage::now(),
                data,
                ..Default::default()
            },
        )?;
        Ok(restarted)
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

/// Why run `id` never goes on: a gate the user decides, which nobody can
/// answer. A one-step run never reaches a gate, as at a start and a resume. Of
/// a relay that cannot be read, whatever needs it tells.
fn refused_at_gate(runs: &Path, id: &str, events: &[crate::RunEvent]) -> Option<crate::Error> {
    let step = events[0].data.get("step_id").and_then(|v| v.as_str());
    if step.is_some_and(|step| !step.is_empty()) {
        return None;
    }
    let relay = frozen(runs, id, "snapshot.toml", ahjo_relay_model::Relay::parse).ok()?;
    crate::authoring::refuse_resuming_user_gates(id, &relay).err()
}

/// The block of a run `refused` so, at the gate it was left at.
fn block_at_gate(
    refused: &crate::Error,
    events: &[crate::RunEvent],
    mut data: serde_json::Map<String, serde_json::Value>,
) -> crate::RunEvent {
    let gate = asked_gate(events).unwrap_or_default();
    data.insert("code".into(), refused.code.to_string().into());
    data.insert("reason".into(), refused.message.clone().into());
    data.insert("resume_allowed".into(), false.into());
    data.insert("resume_policy".into(), "authoring".into());
    if !gate.is_empty() {
        data.insert("blocked_gate_id".into(), gate.clone().into());
    }
    crate::RunEvent {
        kind: "run_blocked".into(),
        gate_id: gate,
        timestamp: crate::run_storage::now(),
        data,
        ..Default::default()
    }
}

/// The gate an older node asked the user at and got no answer, the one asked
/// first when there are several. An answer to an earlier request is none.
fn asked_gate(events: &[crate::RunEvent]) -> Option<String> {
    let mut open: Vec<(&str, u64)> = Vec::new();
    for event in events {
        let gate = event.gate_id.as_str();
        match event.kind.as_str() {
            "gate_evaluating" => open.retain(|(asked, _)| *asked != gate),
            "user_input_requested" => {
                open.retain(|(asked, _)| *asked != gate);
                open.push((gate, event.seq));
            }
            "user_verdict_recorded" => {
                let of = (event.data.get("requested_seq")).and_then(|v| v.as_u64());
                open.retain(|(asked, seq)| {
                    *asked != gate || of.is_some_and(|of| of != 0 && of != *seq)
                });
            }
            _ => {}
        }
    }
    open.first().map(|(gate, _)| (*gate).to_owned())
}

fn interrupted_error(open: &[crate::RunEvent]) -> crate::RunEvent {
    crate::RunEvent { kind:"error".into(), timestamp:crate::run_storage::now(), data:serde_json::json!({"code":"coordinator_interrupted","message":if open.is_empty() {"coordinator restarted between steps"} else {"coordinator restarted with open dispatches"},"open_dispatches":open.iter().map(|e| &e.data).collect::<Vec<_>>()}).as_object().unwrap().clone(), ..Default::default() }
}

/// Why a run was not taken up: `said` for whoever reads the run, a chat too,
/// `detail` for the node's log.
struct NotTaken {
    said: String,
    detail: String,
}

impl NotTaken {
    /// What a file of the run is at fault for, already in words for a chat.
    fn fault(said: &str) -> Self {
        Self {
            said: format!("{said}{}", crate::fault::THEN_RESTART),
            detail: said.to_owned(),
        }
    }
}

/// Any other error may hold a path or what a file says.
impl From<io::Error> for NotTaken {
    fn from(error: io::Error) -> Self {
        Self {
            said: format!(
                "it could not be taken up when the node started ({}); the node's log says why. \
                 Restart the node to try again",
                error.kind()
            ),
            detail: error.to_string(),
        }
    }
}

/// Reads one of the files run `id` froze as it started.
fn frozen<T>(
    runs: &Path,
    id: &str,
    end: &str,
    parse: impl FnOnce(&str) -> Result<T, crate::Error>,
) -> Result<T, NotTaken> {
    let path = runs.join(format!("{id}.{end}"));
    let refused = |fault: Fault, detail: String| NotTaken {
        said: fault.said(id, end, true),
        detail: format!("{id}.{end}: {detail}"),
    };
    let text = crate::fault::text(&path)
        .map_err(|error| refused(Fault::unreadable(&path, &error), error.to_string()))?;
    parse(&text).map_err(|error| refused(Fault::toml(&text, &error.code), error.message))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_left_at_two_gates_is_at_the_one_asked_first() {
        let at = |seq, kind: &str, gate: &str, of: u64| crate::RunEvent {
            seq,
            kind: kind.into(),
            gate_id: gate.into(),
            data: serde_json::Map::from_iter([("requested_seq".to_owned(), of.into())]),
            ..Default::default()
        };
        let mut events = vec![
            at(1, "user_input_requested", "one", 0),
            at(2, "user_input_requested", "two", 0),
        ];
        assert_eq!(asked_gate(&events).as_deref(), Some("one"));
        // Asked anew, the answer to the first request does not count.
        events.push(at(3, "gate_evaluating", "one", 0));
        assert_eq!(asked_gate(&events).as_deref(), Some("two"));
        events.push(at(4, "user_verdict_recorded", "two", 2));
        events.push(at(5, "user_input_requested", "one", 0));
        events.push(at(6, "user_verdict_recorded", "one", 1));
        assert_eq!(asked_gate(&events).as_deref(), Some("one"));
        events.push(at(7, "user_verdict_recorded", "one", 5));
        assert_eq!(asked_gate(&events), None);
    }
}
