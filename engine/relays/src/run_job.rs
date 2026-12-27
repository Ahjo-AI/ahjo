//! Executes one step attempt and validates its dispatches.
use crate::coordinator::Control;
use crate::run_worker::event;
use crate::{
    BindingsSnapshot, Coordinator, StepExecution, relay_run_inputs, substitute_run_inputs,
};
use ahjo_relay_model::{Relay, RunStart};
use serde_json::json;
use std::{
    io,
    path::PathBuf,
    sync::{atomic::Ordering, mpsc},
};

#[allow(clippy::too_many_arguments)]
pub(crate) fn execute_step(
    c: &Coordinator,
    id: &str,
    relay: &Relay,
    req: &RunStart,
    workspace: &std::path::Path,
    control: &Control,
    step_id: String,
    attempt: i64,
    refs: Vec<serde_json::Value>,
    text: String,
    inputs: &[ahjo_relay_model::RunInput],
    reason: &str,
    final_judge: bool,
    started: Option<mpsc::SyncSender<()>>,
    (pick_attempts, pick_steps): (Vec<i64>, Vec<String>),
) -> io::Result<crate::StepResult> {
    let mut step = relay
        .step(&step_id)
        .cloned()
        .ok_or_else(|| io::Error::other("route requires the gate scheduler"))?;
    let source = std::fs::read_to_string(
        c.inner
            .root
            .join("runs")
            .join(format!("{id}.bindings.toml")),
    )?;
    let bindings: BindingsSnapshot =
        toml::from_str(&source).map_err(|_| io::Error::other("saved_agent_snapshot_invalid"))?;
    for seat in &mut step.seats {
        let binding = bindings
            .binding(relay, id, &req.input_card_id, &step_id, seat)
            .map_err(io::Error::other)?;
        seat.harness = binding.harness.parse().map_err(io::Error::other)?;
        seat.model.clone_from(&binding.model);
        seat.effort = binding.effort.parse().map_err(io::Error::other)?;
    }
    if control.stopping.load(Ordering::Acquire) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "coordinator is shutting down",
        ));
    }
    // The run's Limit cards are read and the start recorded under one lock,
    // so two steps starting at once never share a card's last round.
    let starts = control.starts.lock().unwrap();
    let events = c.ledger(id)?.read().map_err(crate::error::to_io)?;
    if let Some(spent) =
        crate::limits::spent_before(relay, &events, &step_id, time::OffsetDateTime::now_utc())
    {
        return Err(crate::run_limit::reached(&step_id, spent, false));
    }
    crate::run_left_seats::end(c, id, Some(&step_id), "new_attempt")?;
    let mut in_goal = Vec::new();
    if let Some(brief) = step.brief.as_mut() {
        in_goal = crate::run_inputs::placed_run_inputs(&brief.goal, &relay_run_inputs(relay));
        brief.goal = substitute_run_inputs(
            &brief.goal,
            &relay_run_inputs(relay),
            inputs,
            &crate::run_inputs::issue_placeholder(&req.issue),
        );
    }
    if !crate::run_worker::append_live(
        c,
        id,
        control,
        event(
            "card_started",
            &step_id,
            attempt,
            json!({"card_kind":"step","reason":reason,"input_refs":refs,"brief":step.brief}),
        ),
    )? {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "run canceled"));
    }
    drop(starts);
    if let Some(started) = started {
        let _ = started.send(());
    }
    let (limits, _timer) = attempt_limits(c, id, relay, control, &step_id)?;
    let placed = !step.node.is_empty() && step.node != c.inner.settings.environment;
    let review = req.step_id.is_empty() && reason != "judge";
    let (turn_workspace, turn) = if placed {
        let turn = crate::run_workspace::prepare_placed_turn(
            c,
            id,
            (relay, req, review),
            workspace,
            control,
            (step_id.as_str(), step.node.as_str()),
            attempt,
        )?;
        (workspace.to_path_buf(), Some(turn))
    } else if req.repository.is_empty() {
        let path = crate::run_folder::prepare(
            c,
            id,
            (relay, review),
            workspace,
            control,
            &step_id,
            attempt,
        )?;
        (path, None)
    } else {
        let path = crate::run_workspace::prepare_turn(
            c,
            id,
            (relay, req, review),
            workspace,
            control,
            &step_id,
            attempt,
        )?;
        (path, None)
    };
    let call = StepExecution {
        run_id: id.into(),
        prefix: relay.session_prefix(),
        keep_sessions: req.keep_sessions,
        step: step.clone(),
        bindings,
        cwd: turn_workspace,
        turn,
        artifact_dir: crate::run_capture::attempt_dir(c, id, &step_id, attempt)?,
        context_paths: req.context_paths.iter().map(PathBuf::from).collect(),
        issue: req.issue.clone(),
        inputs: inputs.to_vec(),
        input_text: text.clone(),
        placed: in_goal,
        attempt,
        judge: final_judge,
        pick_attempts,
        pick_steps,
        canceled: control.canceled.clone(),
        stopping: control.stopping.clone(),
        limits: limits.clone(),
    };
    std::fs::create_dir_all(&call.artifact_dir)?;
    let Worked {
        result,
        dispatches,
        completed,
    } = if step.is_command() {
        // A command step has no seat for an executor to send work to: the
        // coordinator runs its command itself.
        let env = crate::command_step::environment(
            inputs,
            &crate::run_inputs::issue_placeholder(&req.issue),
        );
        Worked {
            result: crate::command_step::run(c, id, control, &call, &env)?,
            dispatches: Default::default(),
            completed: Default::default(),
        }
    } else {
        execute_seats(c, id, control, &step, attempt, call)?
    };
    if control.canceled.load(Ordering::Acquire) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "run canceled"));
    }
    if limits.is_spent() {
        return Err(cut_off(c, id, relay, control, &step_id, attempt, &limits)?);
    }
    let mut result = result.map_err(io::Error::other)?;
    if result.status != "done" {
        return Err(io::Error::other(format!(
            "executor_failed: step returned {:?}",
            result.status
        )));
    }
    if !dispatches.is_empty() {
        return Err(io::Error::other("step has unfinished dispatches"));
    }
    if step.seats.iter().any(|seat| {
        (step.formation != ahjo_relay_model::Formation::Orchestrated || seat.lead)
            && !completed.contains(&seat.id)
    }) {
        return Err(io::Error::other("step has missing seat results"));
    }
    for port in &step.outputs {
        if !result.outputs.contains_key(&port.id) {
            return Err(io::Error::other(format!(
                "missing_output_payload: step {} did not produce output for port {}",
                step.id, port.id
            )));
        }
    }
    if result
        .outputs
        .keys()
        .any(|id| !step.outputs.iter().any(|port| &port.id == id))
    {
        return Err(io::Error::other(format!(
            "invalid_output_payloads: step {} produced an unknown output port",
            step.id
        )));
    }

    crate::output_refs::materialize(&step, &mut result.outputs)?;
    Ok(result)
}

/// How a step's attempt went, once every event it sent is recorded.
struct Worked {
    /// The step's result as the executor or its command gave it.
    result: Result<crate::StepResult, crate::Error>,
    /// The dispatches it left unfinished, by id, with their seat.
    dispatches: std::collections::BTreeMap<String, String>,
    /// The seats whose results came.
    completed: std::collections::HashSet<String>,
}

/// Has the executor do the step in its seats.
fn execute_seats(
    c: &Coordinator,
    id: &str,
    control: &Control,
    step: &ahjo_relay_model::Step,
    attempt: i64,
    call: StepExecution,
) -> io::Result<Worked> {
    let step_id = step.id.as_str();
    let (tx, rx) = mpsc::channel();
    let executor = c.inner.executor.clone();
    let thread = std::thread::spawn(move || {
        executor.execute_step(call, crate::ExecutionSink { sender: tx })
    });
    let mut write_error = None;
    let mut dispatches = std::collections::BTreeMap::new();
    let mut completed = std::collections::HashSet::new();
    for pending in rx {
        let evt = pending.event;
        if evt.kind == "seat_created"
            || (evt.kind == "seat_cleanup"
                && control.stopping.load(Ordering::Acquire)
                && evt.data.get("outcome").and_then(|v| v.as_str()) == Some("left_shutdown"))
        {
            // A seat can finish preparing concurrently with abort. Record its
            // identity so finalization can stop or retain that exact session.
            let mut record = event(
                &evt.kind,
                step_id,
                attempt,
                serde_json::Value::Object(evt.data),
            );
            record.seat_id = evt.seat_id;
            let result = c.append(id, record).map_err(|e| e.to_string());
            let _ = pending.ack.send(result);
            continue;
        }
        if !control.canceled.load(Ordering::Acquire) && write_error.is_none() {
            let dispatch_id = evt
                .data
                .get("dispatch_id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_owned();
            let invalid = match evt.kind.as_str() {
                "seat_dispatch" => {
                    if !dispatch_id.is_empty()
                        && !dispatches.contains_key(&dispatch_id)
                        && step.seats.iter().any(|seat| seat.id == evt.seat_id)
                    {
                        ""
                    } else {
                        "unknown_dispatch"
                    }
                }
                "seat_result" => {
                    if dispatches.get(&dispatch_id) != Some(&evt.seat_id) {
                        "unknown_dispatch"
                    } else if evt
                        .data
                        .get("sentinel")
                        .and_then(|v| v.get("run_id"))
                        .and_then(|v| v.as_str())
                        != Some(id)
                    {
                        "completion_sentinel_timeout"
                    } else {
                        ""
                    }
                }
                _ => "",
            };
            if !invalid.is_empty() {
                let err = io::Error::other(invalid);
                let _ = pending.ack.send(Err(err.to_string()));
                write_error = Some(err);
                continue;
            }
            if ["limit_warning", crate::seats::telling::SEAT_NOTE].contains(&evt.kind.as_str()) {
                let mut note = event(
                    &evt.kind,
                    step_id,
                    attempt,
                    serde_json::Value::Object(evt.data),
                );
                note.seat_id = evt.seat_id;
                let _ = pending.ack.send(claim(c, id, control, note));
                continue;
            }
            let kind = evt.kind.clone();
            let seat_id = evt.seat_id.clone();
            let mut e = event(
                &evt.kind,
                step_id,
                attempt,
                serde_json::Value::Object(evt.data),
            );
            e.seat_id = evt.seat_id;
            match crate::run_worker::append_live(c, id, control, e) {
                Ok(true) => {
                    if kind == "seat_dispatch" {
                        dispatches.insert(dispatch_id, seat_id);
                    } else if kind == "seat_result" {
                        dispatches.remove(&dispatch_id);
                        completed.insert(seat_id);
                    }
                    let _ = pending.ack.send(Ok(()));
                }
                Ok(false) => {
                    let _ = pending.ack.send(Err("run canceled".into()));
                    write_error = Some(io::Error::new(io::ErrorKind::Interrupted, "run canceled"));
                }
                Err(err) => {
                    let _ = pending.ack.send(Err(err.to_string()));
                    write_error = Some(err);
                }
            }
        } else {
            let _ = pending
                .ack
                .send(Err("run canceled or ledger unavailable".into()));
        }
    }
    let result = thread
        .join()
        .map_err(|_| io::Error::other("executor panicked"))?;
    if let Some(e) = write_error {
        return Err(e);
    }
    Ok(Worked {
        result,
        dispatches,
        completed,
    })
}

/// What the Limit cards covering a just-started or reattached attempt allow
/// it, counting the time and tokens the ledger already holds: a timer that
/// raises `spent` when the tightest time card runs out (dropping the returned
/// sender stops it), the warnings its seats get, and the meter its live token
/// counts go to.
pub(crate) fn attempt_limits(
    c: &Coordinator,
    id: &str,
    relay: &Relay,
    control: &Control,
    step_id: &str,
) -> io::Result<(crate::AttemptLimits, Option<mpsc::Sender<()>>)> {
    let events = c.ledger(id)?.read().map_err(crate::error::to_io)?;
    let (time, warnings) =
        crate::limits::time_budget(relay, &events, step_id, time::OffsetDateTime::now_utc());
    let tokens = crate::limits::token_budget(relay, &events, step_id).map(|use_| {
        let pool = control.tokens.lock().unwrap().clone();
        std::sync::Arc::new(crate::TokenMeter::new(use_.max - use_.used, pool))
    });
    let limits = crate::AttemptLimits {
        warnings,
        tokens,
        ..Default::default()
    };
    let timer = time.map(|use_| {
        let (stop, stopped) = mpsc::channel::<()>();
        let limits = limits.clone();
        let left = std::time::Duration::from_secs((use_.max - use_.used).max(0) as u64);
        std::thread::spawn(move || {
            if let Err(mpsc::RecvTimeoutError::Timeout) = stopped.recv_timeout(left) {
                limits.time_out();
            }
        });
        stop
    });
    Ok((limits, timer))
}

/// Record what a seat is told unless the ledger refuses it: a lost worker is
/// told of once, each seat of an attempt is warned by a card once, and the
/// relay's card warns only the attempts working when it first fired. Each is
/// pasted once ([`crate::seats::telling`]).
pub(crate) fn claim(
    c: &Coordinator,
    id: &str,
    control: &Control,
    note: crate::RunEvent,
) -> Result<(), String> {
    let _guard = control.done.lock().unwrap();
    if control.canceled.load(Ordering::Acquire) {
        return Err("run canceled".into());
    }
    let appended = c
        .ledger(id)
        .and_then(|ledger| {
            ledger.append_checked(note.clone(), |events| {
                if refused(events, &note) {
                    Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "this seat was already told",
                    ))
                } else {
                    Ok(())
                }
            })
        })
        .map_err(|e| e.to_string())?;
    c.changed(id, appended.seq);
    Ok(())
}

/// Whether the ledger refuses what [`claim`] would record.
pub(crate) fn refused(events: &[crate::RunEvent], note: &crate::RunEvent) -> bool {
    match note.kind.as_str() {
        "limit_warning" => crate::limits::warning_refused(events, note),
        crate::seats::telling::SEAT_NOTE => crate::seats::telling::paste_refused(events, note),
        _ => events.iter().any(|event| {
            (&event.kind, &event.card_id, &event.seat_id)
                == (&note.kind, &note.card_id, &note.seat_id)
                && event.attempt == note.attempt
                && event.data.get("outcome") == note.data.get("outcome")
        }),
    }
}

/// The limit that cut a working attempt short: its unresolved dispatches are
/// abandoned, and the use names the card that ran out.
pub(crate) fn cut_off(
    c: &Coordinator,
    id: &str,
    relay: &Relay,
    control: &Control,
    step_id: &str,
    attempt: i64,
    limits: &crate::AttemptLimits,
) -> io::Result<io::Error> {
    crate::run_limit::abandon_cut_off(c, id, control, step_id, attempt)?;
    let events = c.ledger(id)?.read().map_err(crate::error::to_io)?;
    let now = time::OffsetDateTime::now_utc();
    let use_ = if let Some(meter) = &limits.tokens
        && (meter.pool_spent() || !limits.timed_out())
    {
        let use_ = if meter.pool_spent() {
            crate::limits::relay_tokens(relay, &events)
        } else {
            crate::limits::token_budget(relay, &events, step_id)
        };
        use_.map(|mut use_| {
            use_.used = use_.used.max(use_.max);
            use_
        })
    } else {
        crate::limits::time_budget(relay, &events, step_id, now)
            .0
            .map(|mut use_| {
                use_.used = use_.max;
                use_
            })
    };
    let use_ =
        use_.ok_or_else(|| io::Error::other("a limit cut the attempt but no card covers it"))?;
    Ok(crate::run_limit::reached(step_id, use_, true))
}

/// The text a step is given for the inputs routed to it, and the reason
/// its attempt starts: a user's reason at a gate continues the seat's work.
pub(crate) fn routed_input(refs: &[serde_json::Value]) -> io::Result<(String, &'static str)> {
    let routed: Vec<crate::RoutedInput> = refs
        .iter()
        .cloned()
        .map(serde_json::from_value)
        .collect::<Result<_, _>>()
        .map_err(io::Error::other)?;
    let reason = if routed.iter().any(|input| input.reason.is_some()) {
        "continue"
    } else {
        "initial"
    };
    let mut text = if routed
        .iter()
        .any(|input| input.feedback.is_some() || input.reason.is_some())
    {
        crate::port_delivery::render_inputs(&routed)
    } else {
        routed
            .iter()
            .map(|input| input.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    };
    for input in routed
        .iter()
        .filter(|input| input.kind == "file" || input.kind == "folder")
    {
        text.push_str(&format!("\ninput path: {}\n", input.r#ref));
    }
    if routed
        .iter()
        .any(|input| input.kind == "file" || input.kind == "folder")
    {
        text.push_str("Input paths are kept copies of earlier work and are read-only; write new versions in your own attempt directory.\n");
    }
    Ok((text, reason))
}

/// Inputs and channels used to start the next ready step.
pub(crate) struct JobContext<'a> {
    pub c: &'a Coordinator,
    pub id: &'a str,
    pub control: &'a std::sync::Arc<Control>,
    pub relay: &'a Relay,
    pub req: &'a RunStart,
    pub workspace: &'a std::path::Path,
    pub inputs: &'a [ahjo_relay_model::RunInput],
    pub events: &'a [crate::RunEvent],
    pub replay: &'a crate::run_replay::Replay,
    pub done: &'a mpsc::Sender<crate::run_scheduler::Finished>,
    pub wake: &'a mpsc::Sender<()>,
    pub drain: Option<&'a mut std::collections::HashSet<String>>,
}

/// Whether a step whose inputs are all there, one of them new, should wait
/// because an input it already read is about to be refreshed: a card that
/// leads to that input's producer, and that the new input's producer leads
/// to, is running or ready to run. Without the wait a send-back starts the
/// step on a new report beside the old review that the new report is
/// also about to replace (ahjo-tfhu). Paths through the step itself do not
/// count: its own output is what its inputs answer.
fn refreshing(
    relay: &Relay,
    replay: &crate::run_replay::Replay,
    running: &std::collections::HashSet<String>,
    step_id: &str,
) -> bool {
    use crate::graph::{endpoint_card, endpoint_port};
    let Some(ports) = replay.ports.get(step_id) else {
        return false;
    };
    let producers = |unread: bool| -> Vec<&str> {
        relay
            .wires
            .iter()
            .filter(|wire| {
                endpoint_card(&wire.to) == step_id
                    && ports
                        .get(endpoint_port(&wire.to))
                        .is_some_and(|(_, is_unread)| *is_unread == unread)
            })
            .map(|wire| endpoint_card(&wire.from))
            .collect()
    };
    let (fresh, stale) = (producers(true), producers(false));
    if stale.is_empty() {
        return false;
    }
    let reach = |from: &str| {
        let mut reached = std::collections::HashSet::from([from.to_owned()]);
        let mut queue = std::collections::VecDeque::from([from.to_owned()]);
        while let Some(card) = queue.pop_front() {
            for wire in crate::graph::outgoing(relay, &card) {
                let next = endpoint_card(&wire.to);
                if next != step_id && reached.insert(next.to_owned()) {
                    queue.push_back(next.to_owned());
                }
            }
        }
        reached
    };
    let downstream: std::collections::HashSet<String> =
        fresh.iter().flat_map(|card| reach(card)).collect();
    let busy = |card: &str| {
        card != step_id
            && (running.contains(card)
                || running.contains(&format!("gate:{card}"))
                || replay.open.contains_key(card)
                || replay
                    .queue
                    .get(card)
                    .is_some_and(|queue| !queue.is_empty())
                || relay.step(card).is_some_and(|other| {
                    replay.ports.get(card).is_some_and(|other_ports| {
                        other.inputs.iter().all(|p| other_ports.contains_key(&p.id))
                            && other_ports.values().any(|(_, unread)| *unread)
                    })
                }))
    };
    downstream.iter().filter(|card| busy(card)).any(|card| {
        let reached = reach(card);
        stale.iter().any(|producer| reached.contains(*producer))
    })
}

pub(crate) fn start_ready(
    context: JobContext<'_>,
    running: &mut std::collections::HashSet<String>,
) -> io::Result<bool> {
    use crate::run_scheduler::Finished;
    let JobContext {
        c,
        id,
        control,
        relay,
        req,
        workspace,
        inputs,
        events,
        replay,
        done: done_tx,
        wake: wake_tx,
        mut drain,
    } = context;
    // A join held for a refresh starts anyway once nothing else runs, so a
    // run never stops on two joins holding for each other (ahjo-tfhu).
    let passes: &[bool] = if running.is_empty() {
        &[true, false]
    } else {
        &[true]
    };
    for (&hold_joins, step) in passes
        .iter()
        .flat_map(|hold| relay.steps.iter().map(move |step| (hold, step)))
    {
        if drain.as_ref().is_some_and(|d| !d.contains(&step.id)) {
            continue;
        }
        if running.contains(&step.id) {
            continue;
        }
        let refs: Vec<_> = if let Some(open) = replay.open.get(&step.id) {
            open.data
                .get("input_refs")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default()
        } else if replay.unfinished.contains(&step.id)
            && events.iter().any(|event| event.kind == "run_resumed")
        {
            events
                .iter()
                .rev()
                .find(|event| event.kind == "card_started" && event.card_id == step.id)
                .and_then(|event| event.data.get("input_refs"))
                .and_then(|value| value.as_array())
                .cloned()
                .unwrap_or_default()
        } else {
            let Some(ports) = replay.ports.get(&step.id) else {
                continue;
            };
            if !step.inputs.iter().all(|p| ports.contains_key(&p.id))
                || !ports.values().any(|(_, unread)| *unread)
                || (hold_joins && refreshing(relay, replay, running, &step.id))
            {
                continue;
            }
            step.inputs
                .iter()
                .filter_map(|p| ports.get(&p.id))
                .map(|(input, _)| serde_json::to_value(input).unwrap())
                .collect()
        };
        let (text, reason) = routed_input(&refs)?;
        let attempt = replay.attempts.get(&step.id).copied().unwrap_or(0) + 1;
        let step_id = step.id.clone();
        if let Some(drain) = &mut drain {
            drain.remove(&step_id);
        }
        running.insert(step_id.clone());
        let (started, start_ack) = mpsc::sync_channel(0);
        let (c, id, relay, req, workspace, control, inputs, done, wake) = (
            c.clone(),
            id.to_owned(),
            relay.clone(),
            req.clone(),
            workspace.to_path_buf(),
            control.clone(),
            inputs.to_vec(),
            done_tx.clone(),
            wake_tx.clone(),
        );
        std::thread::spawn(move || {
            let result = execute_step(
                &c,
                &id,
                &relay,
                &req,
                &workspace,
                &control,
                step_id.clone(),
                attempt,
                refs,
                text,
                &inputs,
                reason,
                false,
                Some(started),
                Default::default(),
            );
            let _ = done.send(Finished::Step(step_id, attempt, result));
            let _ = wake.send(());
        });
        let _ = start_ack.recv();
        return Ok(true);
    }
    Ok(false)
}
