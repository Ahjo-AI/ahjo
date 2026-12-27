//! Schedules runnable work and routes results in ledger order.
use crate::coordinator::Control;
use crate::run_gate::{GateSettlement, settle_gate};
use crate::run_worker::{Outcome, event};
use crate::{Coordinator, render_run_inputs, resolve_run_inputs};
use ahjo_relay_model::{Relay, RunStart};
use serde_json::json;
use std::{
    io,
    path::PathBuf,
    sync::{Arc, atomic::Ordering, mpsc},
};

pub(crate) enum Finished {
    Step(String, i64, io::Result<crate::StepResult>),
    Judge(
        Box<ahjo_relay_model::Gate>,
        i64,
        Box<crate::RoutedInput>,
        io::Result<crate::JudgeVerdict>,
    ),
    /// A gate's judge chain finished picking a step's best attempt.
    Pick(String, io::Result<()>),
}

/// Why the run stops once its in-flight work settles.
enum Stop {
    Error(io::Error),
    Escalation(String),
    Limit(crate::run_limit::LimitStop),
}

impl Stop {
    /// Whether the run goes on by itself after it: a person hears of any
    /// other stop, so that one takes its place.
    fn is_quota(&self) -> bool {
        matches!(self, Self::Error(error) if crate::quota::resume_at(&error.to_string()).is_some())
    }

    /// Stops the run for `new`, unless it stops for another reason already.
    fn set(stop: &mut Option<Self>, new: Self) {
        if stop.as_ref().is_none_or(Self::is_quota) {
            *stop = Some(new);
        }
    }
}

/// What has stopped a step since the run last went on, in ledger order.
pub(crate) fn stops(events: &[crate::RunEvent]) -> Vec<&crate::RunEvent> {
    let since = events
        .iter()
        .rposition(|e| matches!(e.kind.as_str(), "run_resumed" | "run_started"));
    let since = &events[since.map_or(0, |at| at + 1)..];
    (since.iter())
        .filter(|e| match e.kind.as_str() {
            // A limit that started a pick stopped nothing.
            "error" => !since.iter().any(|pick| {
                pick.kind == crate::run_pick::PICK_STARTED
                    && pick.seq > e.seq
                    && pick.card_id == e.card_id
            }),
            "escalation_raised" => e.data.get("blocks").and_then(|v| v.as_bool()) == Some(true),
            "judge_attempt_failed" => {
                e.data.get("correction").and_then(|v| v.as_bool()) != Some(true)
            }
            _ => false,
        })
        .collect()
}

/// Why one of the [`stops`] stopped, as its event says it.
pub(crate) fn stop_reason(stop: &crate::RunEvent) -> Option<&str> {
    (stop.data.get("detail").or_else(|| stop.data.get("reason"))).and_then(|v| v.as_str())
}

/// Re-read durable deliveries before deciding what can run next.
pub(crate) fn schedule(
    c: &Coordinator,
    id: &str,
    relay: &Relay,
    req: &RunStart,
    workspace: PathBuf,
    control: &Arc<Control>,
) -> io::Result<Outcome> {
    use std::collections::HashSet;
    let inputs = resolve_run_inputs(relay, &req.inputs);
    let input = render_run_inputs(relay, &inputs);
    let mut noted = c.ledger(id)?.read().map_err(crate::error::to_io)?.len() as u64;
    if !c
        .ledger(id)?
        .read()
        .map_err(crate::error::to_io)?
        .iter()
        .any(|e| e.kind == "card_output" && e.card_id == req.input_card_id)
    {
        append(
            c,
            id,
            control,
            event(
                "card_started",
                &req.input_card_id,
                0,
                json!({"card_kind":"input_card","input_refs":[],"reason":"initial"}),
            ),
        )?;
        append(
            c,
            id,
            control,
            event(
                "card_output",
                &req.input_card_id,
                0,
                json!({"status":"done","text":input,"outputs":{"out":{"text":input}}}),
            ),
        )?;
    }
    let (wake_tx, wake_rx) = mpsc::channel();
    *control.wake.lock().unwrap() = Some(wake_tx.clone());
    let (done_tx, done_rx) = mpsc::channel::<Finished>();
    let mut running = HashSet::new();
    let events = c.ledger(id)?.read().map_err(crate::error::to_io)?;
    // Steps run at once and the relay's tokens card covers them all.
    *control.tokens.lock().unwrap() = crate::limits::relay_tokens(relay, &events)
        .map(|use_| Arc::new(crate::attempt_limits::TokenPool::new(use_.max, use_.used)));
    let stop_event = stops(&events).first().copied();
    let mut stop = stop_event.map(|e| match e.kind.as_str() {
        "escalation_raised" => Stop::Escalation(e.card_id.clone()),
        "error" if let Some(use_) = crate::limits::LimitUse::recorded(e) => {
            Stop::Limit(crate::run_limit::LimitStop {
                step_id: e.card_id.clone(),
                use_,
                fail: false,
            })
        }
        "judge_attempt_failed" => Stop::Error(io::Error::other(format!(
            "{}[{}]: {}",
            e.data
                .get("code")
                .and_then(|v| v.as_str())
                .unwrap_or("invalid_judge_result"),
            e.gate_id,
            e.data
                .get("reason")
                .and_then(|v| v.as_str())
                .unwrap_or("invalid verdict")
        ))),
        _ => Stop::Error(io::Error::other(
            stop_reason(e).unwrap_or("executor_failed").to_owned(),
        )),
    });
    // A restarted worker may finish work already dispatched before the stop,
    // but must never retry the failed node or dispatch a fresh route.
    let mut drain = HashSet::new();
    let mut drain_gates = HashSet::new();
    if let Some(failure) = stop_event {
        let replay = crate::run_replay::Replay::read(relay, &events);
        for (gate, started) in replay.evaluating {
            if started.seq < failure.seq && gate != failure.gate_id && gate != failure.card_id {
                drain_gates.insert(gate);
            }
        }
        for (node, started) in replay.open {
            if started.seq < failure.seq
                && node != failure.card_id
                && failure.data.get("source_card_id").and_then(|v| v.as_str())
                    != Some(node.as_str())
            {
                drain.insert(node);
            }
        }
    }
    let cut = control.limit.lock().unwrap().take();
    if let Some(limit) = cut
        && (stop.as_ref().is_none_or(Stop::is_quota) || limit.fail)
    {
        stop = Some(Stop::Limit(limit));
    }
    if stop.is_none()
        && let Some(limit) = crate::run_pick::on_resume(c, id, control, relay)?
    {
        stop = Some(Stop::Limit(limit));
    }
    loop {
        if let Ok(finished) = done_rx.try_recv() {
            match finished {
                Finished::Pick(gate, result) => {
                    running.remove(&format!("gate:{gate}"));
                    if let Err(e) = result
                        && !control.canceled.load(Ordering::Acquire)
                    {
                        failed(c, id, control, relay, &gate, e, &mut stop)?;
                    }
                }
                Finished::Judge(gate, attempt, input, result) => {
                    running.remove(&format!("gate:{}", gate.id));
                    drain_gates.remove(&gate.id);
                    match result {
                        Ok(result) if !control.canceled.load(Ordering::Acquire) => {
                            let evidence: Vec<_> = result
                                .evidence
                                .iter()
                                .map(|text| json!({"kind":"judge","text":text}))
                                .collect();
                            let mut kind = event(
                                "gate_kind_result",
                                &gate.id,
                                0,
                                json!({"kind":"judge","verdict":result.verdict,"reason":result.reason,"evidence":evidence,"input_ref":input}),
                            );
                            kind.gate_id = gate.id.clone();
                            append(c, id, control, kind)?;
                            settle_gate(
                                c,
                                id,
                                control,
                                relay,
                                GateSettlement {
                                    gate: &gate,
                                    attempt,
                                    input: &input,
                                    result: &result,
                                },
                            )?;
                        }
                        Ok(_) => {}
                        Err(e) if !control.canceled.load(Ordering::Acquire) => {
                            failed(c, id, control, relay, &gate.id, e, &mut stop)?;
                        }
                        Err(_) => {}
                    }
                }
                Finished::Step(node, attempt, result) => {
                    running.remove(&node);
                    match result {
                        Ok(result) if !control.canceled.load(Ordering::Acquire) => {
                            let mut blocks = false;
                            if let Some(escalation) = crate::parse_escalation(&result.text, id) {
                                let target = if escalation.card_id.is_empty() {
                                    node.clone()
                                } else {
                                    escalation.card_id
                                };
                                let mut raised = event(
                                    "escalation_raised",
                                    &target,
                                    attempt,
                                    json!({"severity":escalation.severity,"reason":escalation.reason,"source":"agent","source_card_id":node,"trigger":"sentinel","blocks":escalation.blocks}),
                                );
                                raised.gate_id = escalation.gate_id;
                                append(c, id, control, raised)?;
                                if escalation.blocks {
                                    blocks = true;
                                    Stop::set(&mut stop, Stop::Escalation(target));
                                }
                            }
                            if !blocks {
                                let output = event(
                                    "card_output",
                                    &node,
                                    attempt,
                                    json!({"status":result.status,"text":result.text,"outputs":result.outputs,"report_ref":format!("lab://{id}/{node}/report.md")}),
                                );
                                if let Err(error) = crate::run_capture::publish(
                                    c, id, relay, req, &workspace, control, output,
                                ) && !control.canceled.load(Ordering::Acquire)
                                {
                                    record_error(c, id, control, &node, &error)?;
                                    Stop::set(&mut stop, Stop::Error(error));
                                }
                            }
                        }
                        Ok(_) => {}
                        Err(e) if !control.canceled.load(Ordering::Acquire) => {
                            failed(c, id, control, relay, &node, e, &mut stop)?;
                        }
                        Err(_) => {}
                    }
                }
            }
        }
        if control.canceled.load(Ordering::Acquire) && running.is_empty() {
            return Ok(Outcome::Succeeded(Vec::new()));
        }
        if control.canceled.load(Ordering::Acquire) {
            wake_rx.recv().map_err(io::Error::other)?;
            continue;
        }
        if control.stopping.load(Ordering::Acquire) {
            if running.is_empty() {
                return Ok(Outcome::Stopped);
            }
            wake_rx.recv().map_err(io::Error::other)?;
            continue;
        }
        let events = c.ledger(id)?.read().map_err(crate::error::to_io)?;
        if let Err(error) = crate::gate_replay::validate(&events)
            .and_then(|()| crate::old_user_gates::validate(&events))
            .and_then(|()| crate::code_binding::validate_run(c, id, &events))
        {
            if running.is_empty() {
                return Err(error);
            }
            record_error(c, id, control, "", &error)?;
            Stop::set(&mut stop, Stop::Error(error));
            wake_rx.recv().map_err(io::Error::other)?;
            continue;
        }
        if let Some(pending) = crate::run_workspace::pending(&events) {
            if running.is_empty() {
                if let Err(error) =
                    crate::run_workspace::settle(c, id, req, &workspace, control, &events, pending)
                {
                    let node = pending
                        .data
                        .get("workspace_step_id")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default();
                    record_error(c, id, control, node, &error)?;
                    return Err(error);
                }
            } else {
                wake_rx.recv().map_err(io::Error::other)?;
            }
            continue;
        }
        if let Some(pending) = crate::run_folder::pending(&events) {
            if running.is_empty() {
                if let Err(error) =
                    crate::run_folder::settle(c, id, &workspace, control, &events, pending)
                {
                    let node = pending
                        .data
                        .get("folder_step_id")
                        .and_then(|node| node.as_str())
                        .unwrap_or_default();
                    record_error(c, id, control, node, &error)?;
                    return Err(error);
                }
            } else {
                wake_rx.recv().map_err(io::Error::other)?;
            }
            continue;
        }
        let replay = crate::run_replay::Replay::read(relay, &events);
        let previous_noted = noted;
        noted = events.len() as u64;
        if crate::run_replay::note_waiting(c, id, control, relay, &replay, (previous_noted, noted))?
        {
            continue;
        }
        if !control.canceled.load(Ordering::Acquire) {
            let gate_context = crate::run_gate::GateContext {
                c,
                id,
                control,
                relay,
                req,
                workspace: &workspace,
                inputs: &inputs,
                events: &events,
                replay: &replay,
                done: &done_tx,
                wake: &wake_tx,
                drain_gates: &drain_gates,
            };
            if stop.is_none() {
                match crate::run_pick::advance(&gate_context, &running)? {
                    crate::run_pick::PickAction::Acted => continue,
                    crate::run_pick::PickAction::Judging(gate) => {
                        running.insert(format!("gate:{gate}"));
                        continue;
                    }
                    crate::run_pick::PickAction::None => {}
                }
            }
            match crate::run_gate::advance(gate_context, &mut running, stop.is_some())? {
                crate::run_gate::GateAction::Acted => continue,
                crate::run_gate::GateAction::Failed(node, error) => {
                    drain_gates.remove(&node);
                    record_error(c, id, control, &node, &error)?;
                    Stop::set(&mut stop, Stop::Error(error));
                    continue;
                }
                crate::run_gate::GateAction::None => {}
            }
            if (stop.is_none() || !drain.is_empty())
                && crate::run_job::start_ready(
                    crate::run_job::JobContext {
                        c,
                        id,
                        control,
                        relay,
                        req,
                        workspace: &workspace,
                        inputs: &inputs,
                        events: &events,
                        replay: &replay,
                        done: &done_tx,
                        wake: &wake_tx,
                        drain: stop.as_ref().map(|_| &mut drain),
                    },
                    &mut running,
                )?
            {
                continue;
            }
        }
        if running.is_empty() {
            if let Some(stop) = stop {
                return match stop {
                    Stop::Error(error) => Err(error),
                    Stop::Escalation(node) => Ok(Outcome::Escalated(node)),
                    Stop::Limit(limit) => Ok(Outcome::Limit(limit)),
                };
            }
            if !replay.unfinished.is_empty() {
                return Ok(Outcome::Unfinished(replay.unfinished.into_iter().collect()));
            }
            let mut end_ids = Vec::new();
            for delivery in &replay.ended {
                if !end_ids.contains(&delivery.end_id) {
                    end_ids.push(delivery.end_id.clone());
                }
            }
            if let Some(delivery) = replay
                .ended
                .iter()
                .find(|delivery| delivery.outcome == ahjo_relay_model::EndOutcome::Rejected)
            {
                return Ok(Outcome::Rejected {
                    end_id: delivery.end_id.clone(),
                    gate_id: delivery.gate_id.clone(),
                    reason: delivery.reason.clone(),
                    actor: delivery.actor.clone(),
                    end_ids,
                });
            }
            let starved: Vec<_> = relay
                .steps
                .iter()
                .filter_map(|step| {
                    let ports = replay.ports.get(&step.id)?;
                    if !ports.values().any(|(_, unread)| *unread) {
                        return None;
                    }
                    let missing: Vec<_> = step
                        .inputs
                        .iter()
                        .filter(|port| !ports.contains_key(&port.id))
                        .map(|port| port.id.clone())
                        .collect();
                    (!missing.is_empty()).then(|| (step.id.clone(), step.title.clone(), missing))
                })
                .collect();
            if !starved.is_empty() {
                return Ok(Outcome::Starved(starved));
            }
            if replay.ended.is_empty() {
                return Ok(Outcome::Unfinished(vec![req.input_card_id.clone()]));
            }
            return Ok(Outcome::Succeeded(end_ids));
        }
        #[cfg(test)]
        control.idle.store(true, Ordering::Release);
        let woken = wake_rx.recv();
        #[cfg(test)]
        control.idle.store(false, Ordering::Release);
        woken.map_err(io::Error::other)?;
    }
}

fn append(c: &Coordinator, id: &str, control: &Control, event: crate::RunEvent) -> io::Result<()> {
    crate::run_worker::append_live(c, id, control, event).map(|_| ())
}

/// What a failed step, judge chain or pick does to the run: a spent limit
/// picks or stops the run at it, anything else records the error and stops
/// the run. A card whose when_spent is fail outranks any other stop.
fn failed(
    c: &Coordinator,
    id: &str,
    control: &Control,
    relay: &Relay,
    node: &str,
    error: io::Error,
    stop: &mut Option<Stop>,
) -> io::Result<()> {
    if let Some(reached) = crate::run_limit::of(&error) {
        if let Some(limit) = crate::run_limit::pick_or_stop(c, id, control, relay, reached)? {
            let outranks = match stop {
                None => true,
                Some(old) if old.is_quota() => true,
                Some(Stop::Limit(old)) => limit.fail && !old.fail,
                Some(_) => limit.fail,
            };
            if outranks {
                *stop = Some(Stop::Limit(limit));
            }
        }
        return Ok(());
    }
    record_error(c, id, control, node, &error)?;
    Stop::set(stop, Stop::Error(error));
    Ok(())
}

fn record_error(
    c: &Coordinator,
    id: &str,
    control: &Control,
    node: &str,
    error: &io::Error,
) -> io::Result<()> {
    let detail = error.to_string();
    let code = crate::run_worker::error_code(&detail);
    if code == "invalid_judge_result" || code == crate::run_pick::INVALID_JUDGE_PICK {
        let events = c.ledger(id)?.read().map_err(crate::error::to_io)?;
        let terminal = events
            .iter()
            .rev()
            .take_while(|e| {
                (e.kind != "gate_evaluating" && e.kind != crate::run_pick::PICK_STARTED)
                    || e.gate_id != node
            })
            .any(|e| {
                e.kind == "judge_attempt_failed"
                    && e.gate_id == node
                    && e.data.get("code").and_then(|v| v.as_str()) == Some(code)
                    && e.data.get("correction").and_then(|v| v.as_bool()) != Some(true)
            });
        if terminal {
            return Ok(());
        }
    }
    append(
        c,
        id,
        control,
        event(
            "error",
            node,
            0,
            json!({"code":code,"detail":detail,"message":detail,"reason":detail,"card_id":node,"recoverable":true}),
        ),
    )
}
