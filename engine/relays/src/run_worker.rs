//! Drives an admitted run and is the sole writer of executor events.
use crate::coordinator::Control;
use crate::run_storage::now;

pub(crate) enum Outcome {
    Succeeded(Vec<String>),
    Rejected {
        end_id: String,
        gate_id: String,
        reason: String,
        actor: String,
        end_ids: Vec<String>,
    },
    Escalated(String),
    Starved(Vec<(String, String, Vec<String>)>),
    Unfinished(Vec<String>),
    /// A spent Limit card stopped the run.
    Limit(crate::run_limit::LimitStop),
    Stopped,
}
use crate::{BindingsSnapshot, Coordinator, RunEvent, render_run_inputs, resolve_run_inputs};
use ahjo_relay_model::{Relay, RunStart};
use serde_json::json;
use std::{
    io,
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
};

pub fn execute(
    c: Coordinator,
    id: String,
    relay: Relay,
    _bindings: BindingsSnapshot,
    req: RunStart,
    workspace: PathBuf,
    control: Arc<Control>,
) {
    let result = execute_inner(&c, &id, &relay, &req, workspace.clone(), &control);
    let cleanup = if control.stopping.load(Ordering::Acquire) {
        Ok(Vec::new())
    } else {
        crate::run_workspace_recovery::cleanup(&c, &id, &relay, &req, &workspace, &control)
    };
    let kept = cleanup
        .as_ref()
        .map(|kept| kept.join(" "))
        .unwrap_or_default();
    let result = match (result, cleanup) {
        (Ok(outcome), Ok(_)) => Ok(outcome),
        (Err(error), Ok(_)) | (Ok(_), Err(error)) => Err(error),
        (Err(error), Err(cleanup)) => Err(io::Error::other(format!(
            "{error}; workspace cleanup failed: {cleanup}"
        ))),
    };
    let done = control.done.lock().unwrap();
    let canceled = control.canceled.load(Ordering::Acquire);
    let stopping = control.stopping.load(Ordering::Acquire);
    if stopping {
        let events = c
            .ledger(&id)
            .and_then(|ledger| ledger.read().map_err(crate::error::to_io));
        let waiting = events
            .as_ref()
            .ok()
            .and_then(|events| {
                crate::project_run(events, &id).ok().map(|projection| {
                    crate::run_recovery::only_waiting(&relay, events, &projection)
                })
            })
            .unwrap_or(false);
        // An abort the shutdown overtook is recorded even on a run that only
        // waits on a gate, which would otherwise wait on after the restart.
        let aborted_by = control.actor.lock().unwrap().clone();
        if !waiting || !aborted_by.is_empty() {
            let open = events
                .as_deref()
                .map(crate::run_open_dispatch::unresolved)
                .unwrap_or_default();
            // The next node takes the run up again by itself (policy
            // `restart`) only when this block names every seat left working.
            // An abort the shutdown overtook stays the user's to finish.
            // A command the shutdown stopped may have done half its work, so
            // running it again is a person's call.
            let command = events
                .as_deref()
                .ok()
                .and_then(|events| crate::command_step::cut_short(&relay, events));
            let (policy, reason) = if !aborted_by.is_empty() {
                (
                    "explicit",
                    "Ahjo shut down while the run was being aborted; abort it again, or resume to go on".to_owned(),
                )
            } else if events.is_err() {
                (
                    "explicit",
                    "Ahjo shut down while the run was going and could not read which seats were working; resume to continue".to_owned(),
                )
            } else if let Some(step) = &command {
                (
                    "explicit",
                    format!(
                        "Ahjo shut down while step {:?} ran its command, and stopped it; it may have done part of its work. Check what it did before you resume: that runs it again from the start",
                        relay.card_name(step)
                    ),
                )
            } else {
                (
                    "restart",
                    "Ahjo shut down while the run was going; it goes on when Ahjo starts again, or resume to continue".to_owned(),
                )
            };
            let mut data = json!({"code":"coordinator_shutdown","reason":reason,"resume_allowed":true,"resume_policy":policy,"open_dispatches":open.iter().map(|e| &e.data).collect::<Vec<_>>()}).as_object().unwrap().clone();
            if !aborted_by.is_empty() {
                data.insert("aborted_by".into(), aborted_by.clone().into());
            }
            if let Some(step) = command {
                data.insert("blocked_card_id".into(), step.into());
            }
            if let Err(e) = c.append(
                &id,
                RunEvent {
                    kind: "run_blocked".into(),
                    timestamp: now(),
                    data,
                    ..Default::default()
                },
            ) {
                eprintln!("ahjo: cannot record shutdown of run {id}: {e}");
                *control.unrecorded.lock().unwrap() = Some(format!(
                    "Ahjo stopped the run as it shut down but could not record where it stopped{}: {e}",
                    if aborted_by.is_empty() {
                        ""
                    } else {
                        ", or that it is being aborted"
                    }
                ));
            }
        }
        c.let_go(&id, &control, done);
        return;
    }
    // What reached a Desk end is told however the run ended, so an ask that
    // was posted is never lost with a run that failed after it.
    let desk = if req.step_id.is_empty() {
        c.ledger(&id)
            .and_then(|ledger| ledger.read().map_err(crate::error::to_io))
            .map(|events| crate::desk_end::read(&relay, &events))
            .unwrap_or_default()
    } else {
        Default::default()
    };
    let event = if canceled {
        RunEvent {
            kind: "run_canceled".into(),
            actor: control.actor.lock().unwrap().clone(),
            data: json!({"reason":control.reason.lock().unwrap().clone(),"final":true})
                .as_object()
                .unwrap()
                .clone(),
            timestamp: now(),
            ..Default::default()
        }
    } else {
        match result {
            Ok(Outcome::Succeeded(end_ids)) => match if req.step_id.is_empty() {
                c.ledger(&id).map_err(crate::outputs::MissingOutput::Ledger).and_then(|ledger| crate::outputs::resolve_with_picks(&ledger, &relay))
            } else { Ok(crate::outputs::Resolved { outputs: Vec::new(), picks: Vec::new() }) } {
                Ok(resolved) => match &desk.unposted {
                    Some((end, why)) => RunEvent { kind: "run_failed".into(), actor: "archond".into(), card_id: end.clone(), timestamp: now(), data: json!({"final":true,"end_ids":end_ids,"code":"desk_not_posted","reason":why,"detail":why}).as_object().unwrap().clone(), ..Default::default() },
                    None => success_event(end_ids, resolved),
                },
                Err(crate::outputs::MissingOutput::Missing(reason)) => RunEvent { kind: "run_failed".into(), actor: "archond".into(), timestamp: now(), data: json!({"final":true,"end_ids":end_ids,"code":"missing_output","reason":reason}).as_object().unwrap().clone(), ..Default::default() },
                Err(crate::outputs::MissingOutput::Ledger(error)) => { eprintln!("ahjo: cannot resolve run {id} outputs: {error}"); RunEvent { kind:"run_blocked".into(), timestamp:now(), data:json!({"code":"executor_failed","reason":error.to_string(),"resume_allowed":true}).as_object().unwrap().clone(), ..Default::default() } }
            },
            Ok(Outcome::Rejected { end_id, gate_id, reason, actor, end_ids }) => RunEvent {
                kind: "run_failed".into(),
                timestamp: now(),
                actor,
                card_id: end_id.clone(),
                gate_id: gate_id.clone(),
                data: json!({"final":true,"end_id":end_id,"gate_id":gate_id,"reason":reason,"end_ids":end_ids,"code":"path_rejected"})
                    .as_object()
                    .unwrap()
                    .clone(),
                ..Default::default()
            },
            Ok(Outcome::Escalated(card_id)) => RunEvent {
                kind: "run_blocked".into(),
                card_id,
                timestamp: now(),
                data: json!({"reason":"the agent asked for help","resume_allowed":true})
                    .as_object()
                    .unwrap()
                    .clone(),
                ..Default::default()
            },
            Ok(Outcome::Starved(nodes)) => {
                let (node, _, missing) = &nodes[0];
                let waiting: Vec<_> = nodes.iter().map(|(id, title, missing)| json!({"card_id":id,"title":title,"missing_inputs":missing})).collect();
                RunEvent { kind: "run_blocked".into(), card_id: node.clone(), timestamp: now(), data: json!({"code":"reachable_card_starved","reason":if missing.len() == 1 { "it waits on an input no earlier step produces; wire one to it and start a new run".to_owned() } else { format!("it waits on {} inputs no earlier step produces; wire them and start a new run", missing.len()) },"blocked_card_id":node,"blocked_gate_id":"","boundary":"wiring","waiting_cards":waiting,"recoverable":false,"resume_allowed":false,"resume_policy":"authoring","open_dispatches":[],"next_epoch":1}).as_object().unwrap().clone(), ..Default::default() }
            },
            Ok(Outcome::Unfinished(nodes)) => {
                let reason = "the run has unfinished work here; resume to continue it".to_owned();
                if let Err(error) = c.append(&id, RunEvent { kind: "error".into(), card_id: nodes[0].clone(), timestamp: now(), data: json!({"code":"run_work_unfinished","message":reason,"reason":reason,"boundary":"engine","card_id":nodes[0],"recoverable":true}).as_object().unwrap().clone(), ..Default::default() }) { eprintln!("ahjo: cannot record run {id} unfinished issue: {error}"); }
                RunEvent { kind: "run_blocked".into(), card_id: nodes[0].clone(), timestamp: now(), data: json!({"code":"run_work_unfinished","reason":reason,"blocked_card_id":nodes[0],"resume_allowed":true,"resume_policy":"explicit"}).as_object().unwrap().clone(), ..Default::default() }
            },
            Ok(Outcome::Limit(stop)) => match crate::run_limit::final_event(&c, &id, &relay, &stop) {
                Ok(event) => event,
                Err(error) => RunEvent { kind:"run_blocked".into(), card_id: stop.step_id.clone(), timestamp:now(), data:json!({"code":"executor_failed","reason":error.to_string(),"resume_allowed":true,"resume_policy":"explicit"}).as_object().unwrap().clone(), ..Default::default() },
            },
            Ok(Outcome::Stopped) => unreachable!("stopped only during shutdown"),
            Err(e) => {
                let detail = e.to_string();
                let code = error_code(&detail);
                let gate_id = detail.strip_prefix("invalid_judge_result[").or_else(|| detail.strip_prefix("invalid_judge_pick[")).and_then(|s| s.split_once(']')).map(|(gate, _)| gate).unwrap_or("").to_owned();
                let already_recorded = c.ledger(&id).and_then(|ledger| ledger.read().map_err(crate::error::to_io)).is_ok_and(|events| events.iter().rev().take_while(|event| event.kind != "run_resumed" && event.kind != "run_started").any(|event| event.kind == "error" && event.data.get("detail").and_then(|value| value.as_str()) == Some(&detail)));
                let mut blocked_node = if gate_id.is_empty() { c.ledger(&id).and_then(|ledger| ledger.read().map_err(crate::error::to_io)).ok().and_then(|events| events.into_iter().rev().find(|event| event.kind == "error" && event.data.get("detail").and_then(|value| value.as_str()) == Some(&detail))).map(|event| event.card_id).unwrap_or_default() } else { gate_id.clone() };
                if !already_recorded && !["invalid_judge_result", "invalid_judge_pick", "reachable_card_starved", "run_work_unfinished"].contains(&code) && let Err(error) = c.append(
                    &id,
                    RunEvent {
                        kind: "error".into(),
                        timestamp: now(),
                        data: json!({"code":code,"detail":detail})
                            .as_object()
                            .unwrap()
                            .clone(),
                        ..Default::default()
                    },
                ) {
                    eprintln!("ahjo: cannot record run {id} error: {error}");
                }
                let pending = if ["output_not_kept", "invalid_output_ref", "unavailable_output_ref"].contains(&code) {
                    c.ledger(&id).and_then(|ledger| ledger.read().map_err(crate::error::to_io)).ok().and_then(|events| {
                        events.iter().rev().find(|event| event.kind == "output_capture_pending"
                            && (blocked_node.is_empty() || event.card_id == blocked_node)
                            && !crate::run_capture::discarded(&events, event)
                            && !events.iter().any(|e| (e.kind == "card_output" || e.kind == "card_output_pending") && e.card_id == event.card_id && e.attempt == event.attempt)).cloned()
                    }).map(|event| {
                        if blocked_node.is_empty() { blocked_node.clone_from(&event.card_id); }
                        json!({"step_id":event.card_id,"attempt":event.attempt,"output":event.data})
                    })
                } else { None };
                let mut data = json!({"code":code,"reason":detail,"detail":e.to_string(),"blocked_card_id":blocked_node,"blocked_gate_id":gate_id,"resume_allowed":true,"resume_policy":"explicit"}).as_object().unwrap().clone();
                if let Some(pending) = pending { data.insert("pending_output".into(), pending); }
                let open: Vec<_> = c.ledger(&id).and_then(|ledger| ledger.read().map_err(crate::error::to_io)).ok().map(|events| crate::run_open_dispatch::unresolved(&events).into_iter().filter(|event| event.card_id == blocked_node && !crate::run_open_dispatch::failed_completion(&events, event)).map(|event| event.data).collect()).unwrap_or_default();
                data.insert("open_dispatches".into(), json!(open));
                RunEvent {
                    kind: "run_blocked".into(),
                    gate_id: gate_id.clone(),
                    card_id: blocked_node.clone(),
                    timestamp: now(),
                    data,
                    ..Default::default()
                }
            }
        }
    };
    let mut event = event;
    if !desk.asks.is_empty() {
        event.data.insert("desk_asks".into(), json!(desk.asks));
    }
    // A run that stopped on a step says where that step's work was kept.
    if !kept.is_empty() && matches!(event.kind.as_str(), "run_blocked" | "run_failed") {
        for field in ["reason", "detail"] {
            if let Some(serde_json::Value::String(said)) = event.data.get_mut(field) {
                if !said.ends_with(['.', '!', '?']) {
                    said.push('.');
                }
                said.push(' ');
                said.push_str(&kept);
            }
        }
    }
    let written = if matches!(
        event.kind.as_str(),
        "run_canceled" | "run_succeeded" | "run_picked" | "run_failed"
    ) {
        finalize(&c, &id, &workspace, req.keep_sessions, event)
    } else {
        c.append(&id, event)
    };
    if let Err(e) = written {
        eprintln!("ahjo: cannot record run {id} outcome: {e}");
        *control.unrecorded.lock().unwrap() = Some(format!(
            "The run stopped, but Ahjo could not record how it ended: {e}"
        ));
    }
    c.let_go(&id, &control, done);
    if let Ok(run) = c.run(&id) {
        c.changed(&id, run.event_count as u64);
    }
}
fn finalization_path(c: &Coordinator, id: &str) -> PathBuf {
    c.inner
        .root
        .join("runs")
        .join(format!("{id}.finishing.json"))
}

pub(crate) fn pending_finalization(c: &Coordinator, id: &str) -> io::Result<Option<RunEvent>> {
    let path = finalization_path(c, id);
    let fault = match crate::fault::text(&path) {
        Ok(text) => match serde_json::from_str(&text) {
            Ok(event) => return Ok(Some(event)),
            Err(error) => crate::fault::Fault::json(error.line(), &error),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => crate::fault::Fault::unreadable(&path, &error),
    };
    let said = fault.said(id, "finishing.json", false);
    Err(io::Error::new(io::ErrorKind::InvalidData, said))
}

/// Save the exact outcome before any cleanup can make the run non-resumable.
pub(crate) fn finalize(
    c: &Coordinator,
    id: &str,
    workspace: &std::path::Path,
    keep_sessions: bool,
    event: RunEvent,
) -> io::Result<()> {
    let path = finalization_path(c, id);
    crate::write::atomic(
        &path,
        &serde_json::to_vec(&event).map_err(io::Error::other)?,
    )?;
    if let Err(error) = finish(c, id, workspace, keep_sessions) {
        // Aborting an already blocked run leaves its retryable block in place.
        if c.run(id).is_ok_and(|run| run.status != "blocked") {
            c.append(id, finalization_block(error.to_string()))?;
        }
        return Err(error);
    }
    c.append(id, event)?;
    let _ = std::fs::remove_file(path);
    Ok(())
}

pub(crate) fn finalization_block(reason: String) -> RunEvent {
    RunEvent {
        kind: "run_blocked".into(),
        timestamp: now(),
        data: json!({"code":"run_finalization_interrupted","reason":reason,"resume_allowed":true,"resume_policy":"explicit"})
            .as_object()
            .unwrap()
            .clone(),
        ..Default::default()
    }
}

/// Retire session identities before removing any directory a seat can still use.
pub(crate) fn finish(
    c: &Coordinator,
    id: &str,
    workspace: &std::path::Path,
    keep_sessions: bool,
) -> io::Result<()> {
    crate::run_left_seats::end(c, id, None, "run_final")?;
    crate::run_workspace_recovery::release(c, id, workspace, keep_sessions)?;
    crate::run_folder::discard_run(c, id, keep_sessions)
}

fn success_event(end_ids: Vec<String>, resolved: crate::outputs::Resolved) -> RunEvent {
    RunEvent {
        kind: if resolved.picks.is_empty() {
            "run_succeeded"
        } else {
            "run_picked"
        }
        .into(),
        timestamp: now(),
        data:
            json!({"final":true,"end_ids":end_ids,"outputs":resolved.outputs,"picks":resolved.picks})
                .as_object()
                .unwrap()
                .clone(),
        ..Default::default()
    }
}

pub(crate) fn error_code(detail: &str) -> &'static str {
    [
        "saved_agent_snapshot_invalid",
        "unknown_dispatch",
        "completion_sentinel_timeout",
        "seat_idle_without_sentinel",
        "seat_stuck",
        "missing_output_payload",
        "invalid_output_payloads",
        "invalid_output_ref",
        "unavailable_output_ref",
        "oversized_output_ref",
        "output_not_kept",
        "invalid_judge_result",
        "invalid_judge_pick",
        "gate_evaluator_error",
        "reachable_card_starved",
        "run_work_unfinished",
        "run_finalization_interrupted",
        crate::run_folder::CONFLICT,
        "folder_workspace_publish_failed",
        "command_timed_out",
        "command_failed_to_start",
    ]
    .into_iter()
    .find(|code| detail.contains(code))
    .or_else(|| agent_status(detail))
    .unwrap_or("executor_failed")
}
/// An agent that ended its turn with a done line other than ok: it said
/// itself that the step is blocked, or failed.
fn agent_status(detail: &str) -> Option<&'static str> {
    let done = &detail[detail.find("<<<AHJO-DONE")?..];
    let line = done.lines().next().unwrap_or(done);
    Some(if line.contains("status=blocked") {
        "agent_blocked"
    } else {
        "agent_failed"
    })
}
pub(crate) fn event(kind: &str, card: &str, attempt: i64, data: serde_json::Value) -> RunEvent {
    RunEvent {
        kind: kind.into(),
        card_id: card.into(),
        attempt,
        timestamp: now(),
        data: data.as_object().unwrap().clone(),
        ..Default::default()
    }
}
/// Serialize worker writes with an abort request, so no new events land once
/// cancellation is accepted. Executors still drain and perform cleanup.
pub(crate) fn append_live(
    c: &Coordinator,
    id: &str,
    control: &Control,
    event: RunEvent,
) -> io::Result<bool> {
    let _guard = control.done.lock().unwrap();
    if control.canceled.load(Ordering::Acquire)
        || (matches!(
            event.kind.as_str(),
            "card_started" | "seat_dispatch" | "command_started"
        ) && control.stopping.load(Ordering::Acquire))
    {
        return Ok(false);
    }
    c.append(id, event)?;
    Ok(true)
}
fn execute_inner(
    c: &Coordinator,
    id: &str,
    relay: &Relay,
    req: &RunStart,
    workspace: PathBuf,
    control: &Arc<Control>,
) -> io::Result<Outcome> {
    if req.repository.is_empty() {
        let events = c.ledger(id)?.read().map_err(crate::error::to_io)?;
        crate::run_folder::recover(c, id, &events)?;
    }
    crate::run_capture::recover(c, id, relay, req, &workspace, control)?;
    crate::run_workspace_recovery::recover_pending(c, id, relay, req, &workspace, control)?;
    if req.step_id.is_empty() {
        return crate::run_scheduler::schedule(c, id, relay, req, workspace, control);
    }
    let events = c.ledger(id)?.read().map_err(crate::error::to_io)?;
    if events
        .iter()
        .rev()
        .find(|e| e.card_id == req.step_id && (e.kind == "card_output" || e.kind == "card_started"))
        .is_some_and(|e| {
            e.kind == "card_output"
                && relay.step(&req.step_id).is_some_and(|step| {
                    step.outputs.iter().all(|port| {
                        e.data
                            .get("outputs")
                            .and_then(|v| v.get(&port.id))
                            .is_some()
                    })
                })
        })
    {
        return Ok(Outcome::Succeeded(Vec::new()));
    }
    let inputs = resolve_run_inputs(relay, &req.inputs);
    // A rerun gives the step the input it got in the earlier run.
    let (refs, input, reason) = match crate::run_rerun::recorded_input(&events[0]) {
        Some(refs) => {
            let (text, reason) = crate::run_job::routed_input(&refs)?;
            (refs, text, reason)
        }
        None => (Vec::new(), render_run_inputs(relay, &inputs), "initial"),
    };
    let node = req.step_id.clone();
    let attempt = c
        .ledger(id)?
        .read()
        .map_err(crate::error::to_io)?
        .iter()
        .filter(|event| event.kind == "card_started" && event.card_id == node)
        .map(|event| event.attempt)
        .max()
        .unwrap_or(0)
        + 1;
    if control.canceled.load(Ordering::Acquire) {
        return Ok(Outcome::Succeeded(Vec::new()));
    }
    let result = crate::run_job::execute_step(
        c,
        id,
        relay,
        req,
        &workspace,
        control,
        node.clone(),
        attempt,
        refs,
        input,
        &inputs,
        reason,
        false,
        None,
        Default::default(),
    )?;
    let text = result.text;
    if let Some(escalation) = crate::parse_escalation(&text, id) {
        let card_id = if escalation.card_id.is_empty() {
            node.clone()
        } else {
            escalation.card_id
        };
        let mut raised = event(
            "escalation_raised",
            &card_id,
            attempt,
            json!({"severity":escalation.severity,"reason":escalation.reason,"source":"agent","trigger":"sentinel","blocks":escalation.blocks}),
        );
        raised.gate_id = escalation.gate_id;
        append_live(c, id, control, raised)?;
        if escalation.blocks {
            return Ok(Outcome::Escalated(card_id));
        }
    }
    crate::run_capture::publish(
        c,
        id,
        relay,
        req,
        &workspace,
        control,
        event(
            "card_output",
            &node,
            attempt,
            json!({"status":result.status,"text":text,"outputs":result.outputs,"report_ref":format!("lab://{id}/{node}/report.md")}),
        ),
    )?;
    Ok(Outcome::Succeeded(Vec::new()))
}

#[cfg(test)]
mod output_tests {
    #[test]
    fn picked_run_without_declared_outputs_is_not_successful() {
        let event = super::success_event(
            vec!["done".into()],
            crate::outputs::Resolved {
                outputs: Vec::new(),
                picks: vec![serde_json::json!({"seq":3})],
            },
        );
        assert_eq!(event.kind, "run_picked");
        assert_eq!(event.data["picks"].as_array().unwrap().len(), 1);
    }
}
