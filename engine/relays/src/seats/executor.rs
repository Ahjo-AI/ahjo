//! Step executor over the dispatch-addressed seat interface.
use super::brief;
use super::telling::Telling;
use crate::{
    AgentSeat, Dispatch, DispatchResult, ExecutionEvent, ExecutionSink, Executor, JudgeCorrection,
    LeftSeat, OpenDispatch, SeatEvent, SeatFuture, SeatId, SeatSide, StepExecution, StepResult,
    parse_outputs, parse_verdict,
};
use ahjo_relay_model::Seat;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

#[derive(Clone)]
struct HeldJudge {
    request: StepExecution,
    definition: Seat,
    original: String,
    seat: SeatId,
    prompt: String,
}

pub struct SeatExecutor {
    seats: Arc<dyn SeatSide>,
    runtime: tokio::runtime::Handle,
    judges: Mutex<HashMap<(String, String, i64), HeldJudge>>,
}
impl SeatExecutor {
    pub fn new(seats: Arc<dyn SeatSide>, runtime: tokio::runtime::Handle) -> Self {
        Self {
            seats,
            runtime,
            judges: Mutex::new(HashMap::new()),
        }
    }
    /// A turn on the seat. `rejection` is why the answer before it was
    /// rejected when this turn asks for a correction, else empty; the
    /// dispatch record carries it so a run's events say why.
    #[allow(clippy::too_many_arguments)]
    fn turn(
        &self,
        request: &StepExecution,
        definition: &Seat,
        phase: &str,
        rejection: &str,
        prompt: String,
        original: Option<&str>,
        sink: &ExecutionSink,
    ) -> Result<(String, String, SeatId), String> {
        self.turn_prepared(
            request,
            definition,
            phase,
            rejection,
            prompt,
            original,
            sink,
            None,
            &[],
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn turn_prepared(
        &self,
        request: &StepExecution,
        definition: &Seat,
        phase: &str,
        rejection: &str,
        prompt: String,
        original: Option<&str>,
        sink: &ExecutionSink,
        prepared: Option<(SeatId, String)>,
        workers: &[(Seat, String, SeatId, String)],
    ) -> Result<(String, String, SeatId), String> {
        let id = dispatch_id(request, definition, phase);
        let (seat, result) = self.runtime.block_on(async {
            let (seat, path) = match prepared {
                Some(prepared) => prepared,
                None => self.prepare(request, definition, phase, &prompt, original, sink).await?,
            };
            let mut events = self.seats.events(&id, 0).map_err(|error| error.message)?;
            let data = dispatch_data(&id, &request.step.id, definition, &seat, &path, &prompt, phase, rejection, true);
            if let Err(error) = sink.emit(ExecutionEvent { kind: "seat_dispatch".into(), seat_id: definition.id.clone(), data }).map_err(|e| format!("seat_ledger_unavailable: {e}")) {
                if request.stopping.load(Ordering::Acquire) { self.detach(original.unwrap_or(&id), &seat, &definition.id, sink).await?; }
                return Err(error);
            }
            self.seats.stage(&id, &prompt).await.map_err(|error| error.message)?;
            let mut terminal_event = false;
            let mut counted = 0;
            let mut telling = Telling {
                seats: &*self.seats,
                dispatch: &id,
                seat: &definition.id,
                node: &request.step.node,
                limits: &request.limits,
                workers: workers.iter().map(|(worker, _, seat, _)| (worker.id.clone(), seat.clone())).collect(),
                sink,
                state: Default::default(),
            };
            // Reading a transcript costs, so live counts refresh every few seconds.
            let mut metered: Option<std::time::Instant> = None;
            let result = loop {
                if request.canceled.load(Ordering::Acquire) {
                    if request.stopping.load(Ordering::Acquire) {
                        self.detach(original.unwrap_or(&id), &seat, &definition.id, sink).await?;
                        return Err("coordinator shutdown".into());
                    }
                    // A seat whose node does not answer cannot be ended now;
                    // it stays as it is, as every session does.
                    if let Some(why) = self.seats.away(&request.step.node) {
                        return Err(format!("canceled while {why}; its seat is left as it is"));
                    }
                    break Err("canceled".into());
                }
                if request.limits.counts_tokens()
                    && metered.is_none_or(|at| at.elapsed() >= Duration::from_secs(5))
                    && let Some(tokens) = { metered = Some(std::time::Instant::now()); self.seats.tokens(&id).map_err(|error| error.message)? }
                {
                    counted = tokens;
                    request.limits.count_tokens(&id, tokens);
                }
                if request.limits.is_spent() {
                    break Err("the step's Limit card is spent".into());
                }
                telling.tell().await;
                tokio::select! {
                    incoming = events.recv() => {
                        let event = incoming.ok_or("seat event stream ended")?.map_err(|error| error.message)?;
                        terminal_event |= matches!(event.kind.as_str(), "seat_result" | "seat_failed");
                        match event.kind.as_str() {
                            "adapter_send" | "seat_prompt_consumed" | "seat_result" | "seat_state" | "seat_idle_recovery" => report_event(sink, &definition.id, event)?,
                            "seat_failed" => {},
                            _ => {},
                        }
                    }
                    _ = tokio::time::sleep(Duration::from_millis(250)) => (),
                }
                if terminal_event && let Some(result) = self.seats.result(&id).map_err(|error| error.message)? { break Ok(result); }
            };
            // What the dispatch spent, so later attempts and the relay's
            // card read the ledger, never transcripts. A seat side that
            // cannot count tokens records none.
            if request.limits.counts_tokens()
                && let Some(tokens) = self.seats.tokens(&id).map_err(|error| error.message)?.or((counted > 0).then_some(counted))
            {
                sink.emit(ExecutionEvent { kind: "token_usage".into(), seat_id: definition.id.clone(), data: json!({"dispatch_id":id,"tokens":tokens}).as_object().cloned().unwrap_or_default() })
                    .map_err(|e| format!("seat_ledger_unavailable: {e}"))?;
            }
            Ok::<_, String>((seat, result))
        })?;
        match result {
            Ok(result) if result.status == "ok" => Ok((id, result.text, seat)),
            Ok(result) => {
                let error = if result.text.is_empty() {
                    format!("seat returned status {:?}", result.status)
                } else {
                    result.text
                };
                Err(self.failed(original.unwrap_or(&id), &seat, &definition.id, sink, error))
            }
            Err(error) => {
                Err(self.failed(original.unwrap_or(&id), &seat, &definition.id, sink, error))
            }
        }
    }
    /// Bind a seat and persist its brief before the lead can address it.
    async fn prepare(
        &self,
        request: &StepExecution,
        definition: &Seat,
        phase: &str,
        prompt: &str,
        original: Option<&str>,
        sink: &ExecutionSink,
    ) -> Result<(SeatId, String), String> {
        let id = dispatch_id(request, definition, phase);
        let dispatch = Dispatch {
            id: id.clone(),
            run_id: request.run_id.clone(),
            step_id: request.step.id.clone(),
            seat_id: definition.id.clone(),
            name: request.seat_session(definition),
            keep: request.keep_sessions,
            run_owned: true,
            harness: definition.harness.as_str().to_owned(),
            model: definition.model.clone(),
            effort: definition.effort.as_str().to_owned(),
            agent: definition.agent.clone(),
            cwd: request.cwd.clone(),
            brief: prompt.into(),
            reuse_dispatch: original.map(str::to_owned),
            environment: request.step.node.clone(),
            turn: request.turn.clone(),
        };
        self.reach(
            request,
            &definition.id,
            sink,
            self.seats.dispatch(dispatch),
            true,
        )
        .await?;
        let mut events = self.seats.events(&id, 0).map_err(|error| error.message)?;
        let mut created = None;
        loop {
            let event = events
                .recv()
                .await
                .ok_or("seat event stream ended")?
                .map_err(|error| error.message)?;
            if event.kind == "seat_created" {
                created = Some(event);
                continue;
            }
            if event.kind == "seat_failed" {
                return Err(event
                    .data
                    .get("detail")
                    .and_then(Value::as_str)
                    .unwrap_or("seat preparation failed")
                    .into());
            }
            if event.kind == "seat_prepared" {
                let seat: SeatId = serde_json::from_value(
                    event
                        .data
                        .get("seat")
                        .cloned()
                        .ok_or("seat identity missing")?,
                )
                .map_err(|e| e.to_string())?;
                let path = event
                    .data
                    .get("brief_path")
                    .and_then(Value::as_str)
                    .ok_or("brief path missing")?
                    .to_owned();
                if let Some(event) = created
                    && let Err(error) = report_event(sink, &definition.id, event)
                {
                    let _ = self.seats.end_seat(&seat, "unrecorded").await;
                    return Err(error);
                }
                return Ok((seat, path));
            }
        }
    }

    /// Waits for a call to the step's environment. While its node does not answer
    /// the step says so, as a placed seat's own stream does
    /// (`waiting_for_environment`), and a stopped run stops waiting.
    async fn reach<T>(
        &self,
        request: &StepExecution,
        definition: &str,
        sink: &ExecutionSink,
        mut call: SeatFuture<'_, T>,
        finish_preparation: bool,
    ) -> Result<T, String> {
        let environment = &request.step.node;
        let mut waiting = false;
        loop {
            tokio::select! {
                answer = &mut call => {
                    if waiting && answer.is_ok() && !request.canceled.load(Ordering::Acquire) {
                        environment_state(sink, definition, "working", &format!("{environment} answers again"))?;
                    }
                    return answer.map_err(|error| error.message);
                }
                () = tokio::time::sleep(Duration::from_millis(250)) => {}
            }
            if request.canceled.load(Ordering::Acquire)
                && (!finish_preparation || self.seats.away(environment).is_some())
            {
                return Err(if request.stopping.load(Ordering::Acquire) {
                    "coordinator shutdown".into()
                } else {
                    "canceled".into()
                });
            }
            if !waiting && let Some(why) = self.seats.away(environment) {
                environment_state(sink, definition, "waiting_for_environment", &why)?;
                waiting = true;
            }
        }
    }
    /// The workers of a reattached lead, as the restart left them.
    async fn workers_of(&self, request: &OpenDispatch) -> Vec<(String, SeatId)> {
        let mut workers = Vec::new();
        let leads = (request.step.seats.iter()).any(|seat| seat.lead && seat.id == request.seat_id);
        for worker in request.step.seats.iter().filter(|seat| leads && !seat.lead) {
            let id = dispatch_key(
                &request.run_id,
                &request.step_id,
                &worker.id,
                request.attempt,
                "worker",
            );
            let seat = tokio::time::timeout(Duration::from_secs(1), self.seat_of(&id));
            if let Ok(Ok(Some(seat))) = seat.await {
                workers.push((worker.id.clone(), seat));
            }
        }
        workers
    }
    /// Reattach to a dispatch and wait for its result, metering its tokens
    /// as a live dispatch is metered until its step's Limit card is spent.
    async fn wait(&self, request: &OpenDispatch, id: &str) -> Result<DispatchResult, String> {
        self.seats
            .stage(id, "")
            .await
            .map_err(|error| error.message)?;
        let mut events = self.seats.events(id, 0).map_err(|error| error.message)?;
        let limits = &request.limits;
        let mut metered: Option<std::time::Instant> = None;
        let mut telling = match &request.sink {
            Some(sink) => Some(Telling {
                seats: &*self.seats,
                dispatch: id,
                seat: &request.seat_id,
                node: &request.step.node,
                limits,
                workers: self.workers_of(request).await,
                sink,
                state: Default::default(),
            }),
            None => None,
        };
        loop {
            if request
                .canceled
                .as_ref()
                .is_some_and(|flag| flag.load(Ordering::Acquire))
            {
                return Err("canceled".into());
            }
            if let Some(result) = self.seats.result(id).map_err(|error| error.message)? {
                if limits.counts_tokens()
                    && let Some(tokens) = self.seats.tokens(id).map_err(|error| error.message)?
                {
                    limits.settle_tokens(id, tokens);
                }
                return Ok(result);
            }
            if limits.counts_tokens()
                && metered.is_none_or(|at| at.elapsed() >= Duration::from_secs(5))
                && let Some(tokens) = {
                    metered = Some(std::time::Instant::now());
                    self.seats.tokens(id).map_err(|error| error.message)?
                }
            {
                limits.count_tokens(id, tokens);
            }
            if limits.is_spent() {
                return Err("the step's Limit card is spent".into());
            }
            if let Some(telling) = &mut telling {
                telling.tell().await;
            }
            tokio::select! {
                event = events.recv() => { event.ok_or("seat event stream ended")?.map_err(|error| error.message)?; }
                _ = tokio::time::sleep(Duration::from_millis(250)) => (),
            }
        }
    }
    /// Goes on from the turn `phase` that ended with `result`. One that
    /// stopped short left its seat: a person's resume asks that seat to go
    /// on once, and so does any resume once the quota that stopped it is
    /// back. Turns an earlier resume finished are stepped over, and one a
    /// restart interrupted is waited for. The turn it came to, and its result.
    async fn go_on(
        &self,
        request: &OpenDispatch,
        phase: &str,
        mut result: DispatchResult,
    ) -> Result<(String, DispatchResult), String> {
        let mut now = phase.to_owned();
        let mut continuation = 0;
        while stopped_short(&result) {
            continuation += 1;
            now = continued(phase, continuation);
            let id = phase_key(request, &now);
            if let Ok(Some(earlier)) = self.seats.result(&id) {
                result = earlier;
                continue;
            }
            if self.seats.dispatch_info(&id).is_err() {
                if !request.may_ask_to_go_on && !crate::quota::is_back(&result.text) {
                    return Err(result.text);
                }
                let original = self
                    .seats
                    .dispatch_info(&request.dispatch_id)
                    .map_err(|error| error.message)?;
                let continued = Dispatch {
                    id: id.clone(),
                    brief: continuation_prompt(&original.brief),
                    reuse_dispatch: Some(request.dispatch_id.clone()),
                    ..original
                };
                self.seats.dispatch(continued).await.map_err(|error| {
                    format!(
                        "seat_gone: the step's terminal is no longer there to go on in ({}). Run the step again to start it afresh.",
                        error.message
                    )
                })?;
            }
            result = self.wait(request, &id).await?;
            break;
        }
        Ok((now, result))
    }
    /// Reattach to a dispatch, and to the correction it owes, until its result.
    async fn reattach_seat(&self, request: &OpenDispatch) -> Result<StepResult, String> {
        let result = self.wait(request, &request.dispatch_id).await?;
        let (phase, result) = self.go_on(request, "initial", result).await?;
        let Some((correction, error)) = owed_correction(request, &phase, &result) else {
            return recovered_result(request, result);
        };
        let id = phase_key(request, &correction);
        // The same one-turn correction the live run asks for, on the
        // same seat; an earlier attempt may already have started it.
        if !matches!(self.seats.result(&id), Ok(Some(_))) {
            let correction = match self.seats.dispatch_info(&id) {
                Ok(correction) => correction,
                Err(_) => {
                    let original = self
                        .seats
                        .dispatch_info(&request.dispatch_id)
                        .map_err(|error| error.message)?;
                    Dispatch {
                        id: id.clone(),
                        brief: correction_prompt(&original.brief, &error),
                        reuse_dispatch: Some(request.dispatch_id.clone()),
                        ..original
                    }
                }
            };
            self.seats
                .dispatch(correction)
                .await
                .map_err(|error| error.message)?;
        }
        let corrected = self.wait(request, &id).await?;
        let (_, corrected) = self.go_on(request, &correction, corrected).await?;
        let stopped = stopped_short(&corrected);
        let result = recovered_result(request, corrected);
        if result.is_err()
            && !stopped
            && let (_, Some((seat, _))) = self.replay(request, &request.dispatch_id).await?
        {
            self.seats
                .end_seat(&seat, "attempt_finished")
                .await
                .map_err(|error| error.message)?;
        }
        result
    }
    /// The seat a dispatch was prepared on, from the seat's own events.
    async fn seat_of(&self, id: &str) -> Result<Option<SeatId>, String> {
        let mut events = self.seats.events(id, 0).map_err(|error| error.message)?;
        while let Some(event) = events.recv().await {
            let event = event.map_err(|error| error.message)?;
            if event.kind == "seat_prepared" {
                let seat = event
                    .data
                    .get("seat")
                    .cloned()
                    .ok_or("seat identity missing")?;
                return serde_json::from_value(seat)
                    .map(Some)
                    .map_err(|e| e.to_string());
            }
            if matches!(event.kind.as_str(), "seat_result" | "seat_failed") {
                break;
            }
        }
        Ok(None)
    }
    /// The public events of a finished dispatch, and its seat and brief path.
    async fn replay(
        &self,
        request: &OpenDispatch,
        id: &str,
    ) -> Result<(Vec<ExecutionEvent>, Option<(SeatId, String)>), String> {
        let mut events = self.seats.events(id, 0).map_err(|error| error.message)?;
        let mut replay = Vec::new();
        let mut prepared = None;
        loop {
            let event = events
                .recv()
                .await
                .ok_or("seat event stream ended")?
                .map_err(|error| error.message)?;
            if event.kind == "seat_prepared" {
                let seat = serde_json::from_value::<SeatId>(
                    event
                        .data
                        .get("seat")
                        .cloned()
                        .ok_or("seat identity missing")?,
                )
                .map_err(|e| e.to_string())?;
                let path = event
                    .data
                    .get("brief_path")
                    .and_then(Value::as_str)
                    .ok_or("brief path missing")?
                    .to_owned();
                prepared = Some((seat, path));
            }
            let terminal = matches!(event.kind.as_str(), "seat_result" | "seat_failed");
            if matches!(
                event.kind.as_str(),
                "seat_created"
                    | "adapter_send"
                    | "seat_prompt_consumed"
                    | "seat_result"
                    | "seat_state"
                    | "seat_idle_recovery"
            ) {
                let mut data = event.data;
                data.insert("seat_event_seq".into(), json!(event.seq));
                replay.push(ExecutionEvent {
                    kind: event.kind,
                    seat_id: request.seat_id.clone(),
                    data,
                });
            }
            if terminal {
                return Ok((replay, prepared));
            }
        }
    }
    async fn detach(
        &self,
        id: &str,
        seat: &SeatId,
        definition: &str,
        sink: &ExecutionSink,
    ) -> Result<(), String> {
        self.seats
            .end_seat(seat, "shutdown")
            .await
            .map_err(|error| error.message)?;
        let mut events = self.seats.events(id, 0).map_err(|error| error.message)?;
        while let Some(event) = events.recv().await {
            let event = event.map_err(|error| error.message)?;
            if event.kind == "seat_cleanup"
                && event.data.get("outcome").and_then(Value::as_str) == Some("left_shutdown")
            {
                report_event(sink, definition, event)?;
                return Ok(());
            }
        }
        Err("seat detach event unavailable".into())
    }
    fn cleanup(
        &self,
        id: &str,
        seat: &SeatId,
        definition: &str,
        sink: &ExecutionSink,
    ) -> Result<(), String> {
        self.runtime.block_on(async {
            let outcome = self
                .seats
                .end_seat(seat, "attempt_finished")
                .await
                .map_err(|error| error.message)?;
            let mut events = self.seats.events(id, 0).map_err(|error| error.message)?;
            loop {
                let event = events
                    .recv()
                    .await
                    .ok_or("seat event stream ended")?
                    .map_err(|error| error.message)?;
                if event.kind == "seat_cleanup" {
                    report_event(sink, definition, event)?;
                    break;
                }
            }
            if !["ended", "gone", "kept", "released"].contains(&outcome.as_str()) {
                return Err(format!("seat_cleanup: {outcome}"));
            }
            Ok(())
        })
    }
    /// Snapshots a placed turn after its seats have finished the attempt.
    fn publish(
        &self,
        dispatch: &str,
        request: &StepExecution,
        definition: &Seat,
        sink: &ExecutionSink,
    ) -> Result<(), String> {
        let Some(turn) = &request.turn else {
            return Ok(());
        };
        let event = self.runtime.block_on(published_turn(
            &*self.seats,
            dispatch,
            &request.step.node,
            turn,
            &definition.id,
        ))?;
        sink.emit(event)
            .map_err(|e| format!("seat_ledger_unavailable: {e}"))
    }
    /// Bind the team before starting the lead. Workers remain idle until
    /// the lead sends their task; their seed briefs are already durable.
    fn orchestrate(
        &self,
        request: &StepExecution,
        lead: &Seat,
        sink: &ExecutionSink,
    ) -> Result<StepResult, String> {
        let mut workers: Vec<(Seat, String, SeatId, String)> = Vec::new();
        let setup = (|| -> Result<(SeatId, String, String), String> {
            for definition in request
                .step
                .seats
                .iter()
                .filter(|definition| !definition.lead)
            {
                let prompt = brief::render_worker(request, definition);
                let (seat, path) = self
                    .runtime
                    .block_on(self.prepare(request, definition, "worker", &prompt, None, sink))?;
                workers.push((
                    definition.clone(),
                    dispatch_id(request, definition, "worker"),
                    seat,
                    path,
                ));
            }
            let mut prompt = brief::render(request, lead);
            prompt.push_str("\nYou are the lead. Direct only these worker sessions. Each worker has a prepared brief with the same run context and attempt directory. Ask each worker to save its output in that directory before reporting back. Send each worker its first piece of work with the command shown, then coordinate and inspect the workers before finishing.\n");
            for (definition, _, seat, path) in &workers {
                let text = format!(
                    "Read your prepared brief at {path}, then do the work I give you: <work>"
                );
                use std::fmt::Write;
                let _ = writeln!(
                    prompt,
                    "- {} (definition {}): ahjo session send {} --text {}",
                    seat.session_name,
                    definition.id,
                    shell_word(&seat.session_name),
                    shell_word(&text)
                );
            }
            let prepared = self
                .runtime
                .block_on(self.prepare(request, lead, "initial", &prompt, None, sink))?;
            Ok((prepared.0, prepared.1, prompt))
        })();
        let (lead_seat, lead_path, prompt) = match setup {
            Ok(value) => value,
            Err(error) => {
                let _ = self.close_workers(request, &workers, sink);
                return Err(error);
            }
        };
        let identity = |definition: &Seat, seat: &SeatId| json!({"seat_id":definition.id,"label":definition.label,"agent":definition.agent,"harness":definition.harness,"session_ref":format!("terminal:{}", seat.session_name)});
        let data = json!({"mode":"agentic-leader","cwd":request.cwd,"lead_seat":lead.id,"lead":identity(lead, &lead_seat),"workers":workers.iter().map(|(definition, _, seat, _)| identity(definition, seat)).collect::<Vec<_>>()});
        let team = sink.emit(ExecutionEvent {
            kind: "orchestration_team".into(),
            seat_id: lead.id.clone(),
            data: data.as_object().cloned().unwrap_or_default(),
        });
        if let Err(error) = team {
            let _ = self.cleanup(
                &dispatch_id(request, lead, "initial"),
                &lead_seat,
                &lead.id,
                sink,
            );
            let _ = self.close_workers(request, &workers, sink);
            return Err(format!("seat_ledger_unavailable: {error}"));
        }
        for (definition, _, seat, _) in &workers {
            let data = json!({"mode":"agentic-leader","observer":"ahjo-seat","phase":"bind","outcome":"bound","anomaly":false,"seat_id":definition.id,"lead_seat":lead.id,"session_ref":format!("terminal:{}", seat.session_name)});
            if let Err(error) = sink.emit(ExecutionEvent {
                kind: "worker_observation".into(),
                seat_id: definition.id.clone(),
                data: data.as_object().cloned().unwrap_or_default(),
            }) {
                let _ = self.cleanup(
                    &dispatch_id(request, lead, "initial"),
                    &lead_seat,
                    &lead.id,
                    sink,
                );
                let _ = self.close_workers(request, &workers, sink);
                return Err(format!("seat_ledger_unavailable: {error}"));
            }
        }
        let result = self.turn_prepared(
            request,
            lead,
            "initial",
            "",
            prompt.clone(),
            None,
            sink,
            Some((lead_seat.clone(), lead_path)),
            &workers,
        );
        let workers_closed = self.close_workers(request, &workers, sink);
        match result {
            Ok((id, mut text, seat)) => {
                let result = match outputs(request, &text) {
                    Ok(outputs) => Ok(outputs),
                    Err(error) => {
                        match self.turn(
                            request,
                            lead,
                            "output-correction",
                            &error,
                            correction_prompt(&prompt, &error),
                            Some(&id),
                            sink,
                        ) {
                            Ok((_, corrected, _)) => {
                                text = corrected;
                                outputs(request, &text)
                            }
                            Err(error) => return Err(error),
                        }
                    }
                };
                self.cleanup(&id, &seat, &lead.id, sink)?;
                workers_closed?;
                let outputs = result?;
                self.publish(&id, request, lead, sink)?;
                Ok(StepResult {
                    status: "done".into(),
                    text,
                    outputs,
                })
            }
            Err(error) => {
                if !request.stopping.load(Ordering::Acquire)
                    && !keeps_seat(&error)
                    && self.seats.away(&request.step.node).is_none()
                {
                    let _ = self
                        .runtime
                        .block_on(self.seats.end_seat(&lead_seat, "attempt_finished"));
                }
                Err(error)
            }
        }
    }
    fn close_workers(
        &self,
        request: &StepExecution,
        workers: &[(Seat, String, SeatId, String)],
        sink: &ExecutionSink,
    ) -> Result<(), String> {
        let mut errors = Vec::new();
        for (definition, id, seat, _) in workers {
            let result = if request.stopping.load(Ordering::Acquire) {
                self.runtime
                    .block_on(self.detach(id, seat, &definition.id, sink))
            } else if request.canceled.load(Ordering::Acquire) {
                self.runtime
                    .block_on(self.seats.end_seat(seat, "attempt_finished"))
                    .map(|_| ())
                    .map_err(|e| e.message)
            } else {
                self.cleanup(id, seat, &definition.id, sink)
            };
            if let Err(error) = result {
                errors.push(format!("worker {} cleanup: {error}", definition.id));
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }
    fn failed(
        &self,
        id: &str,
        seat: &SeatId,
        definition: &str,
        sink: &ExecutionSink,
        error: String,
    ) -> String {
        if error.contains("seat_ledger_unavailable") || error.contains("seat stream closed") {
            return error;
        }
        // A seat that stopped short stays, so the user can look at it,
        // help it on, and resume the run onto it.
        if keeps_seat(&error) {
            return error;
        }
        if let Err(cleanup) = self.cleanup(id, seat, definition, sink) {
            return format!("{error}; cleanup: {cleanup}");
        }
        error
    }
}
impl Executor for SeatExecutor {
    fn seats(&self, run_id: &str) -> Result<Vec<AgentSeat>, crate::Error> {
        self.seats.seats(run_id)
    }
    fn recover_completed(&self, request: OpenDispatch) -> Option<StepResult> {
        let result = self.seats.result(&request.dispatch_id).ok()??;
        match owed_correction(&request, "initial", &result) {
            Some((correction, _)) => {
                let corrected = self.seats.result(&phase_key(&request, &correction));
                recovered_result(&request, corrected.ok()??).ok()
            }
            None => recovered_result(&request, result).ok(),
        }
    }
    fn reattach(&self, request: OpenDispatch) -> Result<StepResult, crate::Error> {
        (|| -> Result<StepResult, String> {
            let result = self.runtime.block_on(self.reattach_seat(&request));
            let raised = |flag: &Option<Arc<AtomicBool>>| {
                flag.as_ref().is_some_and(|f| f.load(Ordering::Acquire))
            };
            let canceled = raised(&request.canceled)
                && !raised(&request.stopping)
                && self.seats.away(&request.step.node).is_none();
            if request.limits.is_spent() || canceled {
                // A live attempt the limit cut off or an abort stopped ends
                // its seat the same way.
                self.runtime.block_on(async {
                    if let Some(seat) = self.seat_of(&request.dispatch_id).await? {
                        self.seats
                            .end_seat(&seat, "attempt_finished")
                            .await
                            .map_err(|error| error.message)?;
                    }
                    Ok::<_, String>(())
                })?;
            }
            result
        })()
        .map_err(|message: String| crate::Error::new("executor_error", message))
    }
    fn completed_events(
        &self,
        request: &OpenDispatch,
    ) -> Result<Vec<ExecutionEvent>, crate::Error> {
        self.runtime.block_on(async {
            let (mut replay, prepared) = self.replay(request, &request.dispatch_id).await?;
            let mut answer = request.dispatch_id.clone();
            let mut phase = "initial".to_owned();
            let mut definition = request
                .step
                .seats
                .iter()
                .find(|definition| definition.id == request.seat_id)
                .cloned()
                .ok_or("seat definition missing")?;
            let original = self.seats.dispatch_info(&request.dispatch_id)
                .map_err(|error| error.message)?;
            definition.harness = original.harness.parse()?;
            definition.model.clone_from(&original.model);
            definition.effort = original.effort.parse()?;
            // The turns that followed on the same seat: continuations after a
            // resume, then the output correction the last of them owed.
            let follow = |replay: &mut Vec<ExecutionEvent>, id: String, label: String, rejection: &str, events: Vec<ExecutionEvent>, seat: Option<(SeatId, String)>| -> Result<(), String> {
                let (seat, path) = seat.ok_or("follow-up seat missing")?;
                let brief = self.seats.dispatch_info(&id).map_err(|error| error.message)?.brief;
                let data = dispatch_data(&id, &request.step_id, &definition, &seat, &path, &brief, &label, rejection, false);
                replay.push(ExecutionEvent { kind: "seat_dispatch".into(), seat_id: request.seat_id.clone(), data });
                replay.extend(events);
                Ok(())
            };
            let mut rejection = String::new();
            loop {
                // A correction, or the turns after a stop of this one.
                if !rejection.is_empty() {
                    let id = phase_key(request, &phase);
                    let (events, seat) = self.replay(request, &id).await?;
                    follow(&mut replay, id.clone(), phase.clone(), &rejection, events, seat)?;
                    answer = id;
                }
                let turn = phase.clone();
                let mut continuation = 0;
                while let Some(result) = self.seats.result(&answer).map_err(|error| error.message)?
                    && stopped_short(&result)
                {
                    continuation += 1;
                    let next = continued(&turn, continuation);
                    let id = phase_key(request, &next);
                    if !matches!(self.seats.result(&id), Ok(Some(_))) {
                        break;
                    }
                    let (events, seat) = self.replay(request, &id).await?;
                    follow(&mut replay, id.clone(), next.clone(), "", events, seat)?;
                    answer = id;
                    phase = next;
                }
                // The first answer owes one correction, which owes none.
                if rejection.is_empty()
                    && let Some(result) = self.seats.result(&answer).map_err(|error| error.message)?
                    && let Some((correction, error)) = owed_correction(request, &phase, &result)
                    && matches!(self.seats.result(&phase_key(request, &correction)), Ok(Some(_)))
                {
                    phase = correction;
                    rejection = error;
                    continue;
                }
                break;
            }
            if let Some((seat, _)) = prepared {
                let invalid_judge = request.final_judge && self.seats.result(&answer).map_err(|error| error.message)?.is_some_and(|result| parse_verdict(&result.text).is_err());
                if invalid_judge {
                    let execution = StepExecution {
                        run_id: request.run_id.clone(), prefix: String::new(), keep_sessions: original.keep, step: request.step.clone(),
                        bindings: crate::BindingsSnapshot { schema: 1, run_id: request.run_id.clone(), relay_id: String::new(), relay_slug: String::new(), relay_rev: 0, input_card_id: String::new(), bindings: Vec::new(), gate_bindings: Vec::new() },
                        cwd: original.cwd, turn: original.turn, artifact_dir: request.artifact_dir.clone(), context_paths: Vec::new(), issue: String::new(), inputs: Vec::new(), input_text: String::new(), placed: Vec::new(), attempt: request.attempt, judge: true, pick_attempts: Vec::new(), pick_steps: Vec::new(),
                        canceled: request.canceled.clone().unwrap_or_default(), stopping: request.stopping.clone().unwrap_or_default(), limits: Default::default(),
                    };
                    self.judges.lock().map_err(|e| e.to_string())?.insert((request.run_id.clone(), request.step_id.clone(), request.attempt), HeldJudge { request: execution, definition, original: original.reuse_dispatch.unwrap_or_else(|| request.dispatch_id.clone()), seat, prompt: original.brief });
                    return Ok(replay);
                }
                let outcome = self.seats.end_seat(&seat, "attempt_finished").await.map_err(|error| error.message)?;
                if !["ended", "gone", "kept", "released"].contains(&outcome.as_str()) {
                    return Err(format!("seat_cleanup: {outcome}"));
                }
                let data = json!({"dispatch_id":request.dispatch_id,"session_name":seat.session_name,"outcome":outcome,"cause":"attempt_finished"});
                replay.push(ExecutionEvent { kind: "seat_cleanup".into(), seat_id: request.seat_id.clone(), data: data.as_object().cloned().unwrap_or_default() });
            }
            // A placed turn is published once its seat has ended, also when
            // the coordinator restarted in between; publishing is idempotent.
            let original = self.seats.dispatch_info(&request.dispatch_id).map_err(|error| error.message)?;
            if let Some(turn) = &original.turn {
                replay.push(published_turn(&*self.seats, &request.dispatch_id, &original.environment, turn, &request.seat_id).await?);
            }
            Ok(replay)
        }).map_err(|message: String| crate::Error::new("executor_error", message))
    }
    fn release_turn(
        &self,
        environment: &str,
        turn: &crate::TurnWorkspace,
    ) -> Result<(), crate::Error> {
        self.runtime
            .block_on(self.seats.release_turn(environment, turn))
    }
    fn end_left_seat(&self, left: LeftSeat) -> Result<String, crate::Error> {
        (|| -> Result<String, String> {
            let data = &left.identity;
            let get = |key: &str| {
                data.get(key)
                    .cloned()
                    .ok_or_else(|| format!("missing {key}"))
            };
            let seat = SeatId {
                node: serde_json::from_value(get("node")?).map_err(|e| e.to_string())?,
                session_name: serde_json::from_value(get("session_name")?)
                    .map_err(|e| e.to_string())?,
                session: ahjo_term::SessionRef {
                    session_id: serde_json::from_value(get("session_id")?)
                        .map_err(|e| e.to_string())?,
                    pane_id: serde_json::from_value(get("pane_id")?).map_err(|e| e.to_string())?,
                    generation: serde_json::from_value(get("generation")?)
                        .map_err(|e| e.to_string())?,
                },
                cwd: None,
            };
            self.runtime
                .block_on(self.seats.end_seat(&seat, &left.cause))
                .map_err(|error| error.message)
        })()
        .map_err(|message: String| crate::Error::new("executor_error", message))
    }
    fn execute_step(
        &self,
        request: StepExecution,
        sink: ExecutionSink,
    ) -> Result<StepResult, crate::Error> {
        (|| -> Result<StepResult, String> {
            let definition = match request.step.formation.as_str() {
                "solo" if request.step.seats.len() == 1 => request.step.seats[0].clone(),
                "orchestrated"
                    if request.step.seats.len() >= 2
                        && request
                            .step
                            .seats
                            .iter()
                            .filter(|definition| definition.lead)
                            .count()
                            == 1 =>
                {
                    request
                        .step
                        .seats
                        .iter()
                        .find(|definition| definition.lead)
                        .unwrap()
                        .clone()
                }
                _ => return Err(
                    "seat executor requires a solo definition or an orchestrated lead and workers"
                        .into(),
                ),
            };
            let mut request = request;
            if let Some(turn) = &request.turn {
                let environment = &request.step.node;
                let cwd = self.runtime.block_on(self.reach(
                    &request,
                    &definition.id,
                    &sink,
                    self.seats.prepare_turn(environment, turn),
                    false,
                ))?;
                let data = json!({"environment":environment,"commit":turn.commit,"cwd":cwd});
                sink.emit(ExecutionEvent {
                    kind: "workspace_fetch".into(),
                    seat_id: definition.id.clone(),
                    data: data.as_object().cloned().unwrap_or_default(),
                })
                .map_err(|e| format!("seat_ledger_unavailable: {e}"))?;
                request.cwd = cwd;
            }
            if request.step.formation == ahjo_relay_model::Formation::Orchestrated {
                return self.orchestrate(&request, &definition, &sink);
            }
            let prompt = brief::render(&request, &definition);
            let (original, mut text, seat) = self.turn(
                &request,
                &definition,
                "initial",
                "",
                prompt.clone(),
                None,
                &sink,
            )?;
            let outputs = match outputs(&request, &text) {
                Ok(outputs) => outputs,
                Err(error) => {
                    let prompt = correction_prompt(&prompt, &error);
                    match self.turn(
                        &request,
                        &definition,
                        "output-correction",
                        &error,
                        prompt,
                        Some(&original),
                        &sink,
                    ) {
                        Ok((_, corrected, _)) => {
                            text = corrected;
                            match outputs(&request, &text) {
                                Ok(outputs) => outputs,
                                Err(e) => {
                                    self.cleanup(&original, &seat, &definition.id, &sink)?;
                                    return Err(e);
                                }
                            }
                        }
                        Err(error) => return Err(error),
                    }
                }
            };
            if request.judge && request.pick_attempts.is_empty() && parse_verdict(&text).is_err() {
                self.judges.lock().map_err(|e| e.to_string())?.insert(
                    (
                        request.run_id.clone(),
                        request.step.id.clone(),
                        request.attempt,
                    ),
                    HeldJudge {
                        request: request.clone(),
                        definition: definition.clone(),
                        original,
                        seat,
                        prompt: brief::render(&request, &definition),
                    },
                );
            } else {
                self.cleanup(&original, &seat, &definition.id, &sink)?;
                self.publish(&original, &request, &definition, &sink)?;
            }
            Ok(StepResult {
                status: "done".into(),
                text,
                outputs,
            })
        })()
        .map_err(|message: String| crate::Error::new("executor_error", message))
    }
    fn correct_judge(
        &self,
        correction: JudgeCorrection,
        sink: ExecutionSink,
    ) -> Result<Option<String>, crate::Error> {
        (|| -> Result<Option<String>, String> {
        let held = self.judges.lock().map_err(|e| e.to_string())?.remove(&(
            correction.run_id,
            correction.step_id,
            correction.attempt,
        ));
        let Some(held) = held else {
            return Ok(None);
        };
        let prompt = format!(
            "{}\nYour previous verdict was rejected: {}. Correct it while preserving its verdict, reason and evidence. Return a fresh complete answer with the output contract, verdict and completion sentinel.\n",
            held.prompt, correction.error
        );
        // A correction a spent quota stopped is asked for again.
        let mut phase = "judge-correction".to_owned();
        let mut continuation = 0;
        while let Ok(Some(earlier)) =
            (self.seats).result(&dispatch_id(&held.request, &held.definition, &phase))
            && stopped_short(&earlier)
        {
            continuation += 1;
            phase = continued("judge-correction", continuation);
        }
        let result = self.turn(
            &held.request,
            &held.definition,
            &phase,
            &correction.error,
            prompt,
            Some(&held.original),
            &sink,
        );
        match result {
            Ok((_, text, _)) => {
                self.cleanup(&held.original, &held.seat, &held.definition.id, &sink)?;
                self.publish(&held.original, &held.request, &held.definition, &sink)?;
                Ok(Some(text))
            }
            Err(error) => Err(error),
        }
     })().map_err(|message: String| crate::Error::new("executor_error", message))
    }
}
/// Quote one shell argument for the lead's exact CLI examples.
fn shell_word(value: &str) -> String {
    if !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-./".contains(&b))
    {
        value.into()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}
/// A seat state the coordinator observes about the step's environment.
fn environment_state(
    sink: &ExecutionSink,
    definition: &str,
    state: &str,
    detail: &str,
) -> Result<(), String> {
    let data = json!({"state":state,"detail":detail,"since":crate::run_storage::now()});
    sink.emit(ExecutionEvent {
        kind: "seat_state".into(),
        seat_id: definition.into(),
        data: data.as_object().cloned().unwrap_or_default(),
    })
    .map_err(|e| format!("seat_ledger_unavailable: {e}"))
}
fn report_event(sink: &ExecutionSink, definition: &str, event: SeatEvent) -> Result<(), String> {
    let mut data = event.data;
    data.insert("seat_event_seq".into(), json!(event.seq));
    sink.emit(ExecutionEvent {
        kind: event.kind,
        seat_id: definition.into(),
        data,
    })
    .map_err(|e| format!("seat_ledger_unavailable: {e}"))
}
fn outputs(request: &StepExecution, text: &str) -> Result<Map<String, Value>, String> {
    step_outputs(&request.step, text)
}
fn recovered_result(
    request: &OpenDispatch,
    result: crate::DispatchResult,
) -> Result<StepResult, String> {
    if result.status != "ok" {
        return Err(result.text);
    }
    Ok(StepResult {
        status: "done".into(),
        outputs: step_outputs(&request.step, &result.text)?,
        text: result.text,
    })
}
fn step_outputs(step: &ahjo_relay_model::Step, text: &str) -> Result<Map<String, Value>, String> {
    let (_, payloads) =
        parse_outputs(text).map_err(|e| format!("invalid_output_payloads: {}", e.message))?;
    let missing: Vec<&str> = step
        .outputs
        .iter()
        .filter(|port| !payloads.contains_key(&port.id))
        .map(|port| port.id.as_str())
        .collect();
    let extra: Vec<&str> = payloads
        .keys()
        .filter(|id| !step.outputs.iter().any(|port| &port.id == *id))
        .map(String::as_str)
        .collect();
    if payloads.is_empty() && !missing.is_empty() {
        return Err(format!(
            "invalid_output_payloads: no fenced `{}` block naming the ports {}",
            crate::contract_names::OUTPUTS,
            missing.join(", ")
        ));
    }
    if !missing.is_empty() || !extra.is_empty() {
        return Err(format!(
            "invalid_output_payloads: expected all and only declared output ports (missing: {}; not declared: {})",
            if missing.is_empty() {
                "none".into()
            } else {
                missing.join(", ")
            },
            if extra.is_empty() {
                "none".into()
            } else {
                extra.join(", ")
            },
        ));
    }
    let mut result = serde_json::to_value(payloads)
        .map_err(|e| e.to_string())?
        .as_object()
        .cloned()
        .ok_or_else(|| "invalid output payloads".to_string())?;
    crate::output_refs::materialize(step, &mut result).map_err(|e| e.to_string())?;
    Ok(result)
}
fn correction_prompt(prompt: &str, error: &str) -> String {
    format!(
        "{prompt}\nYour previous output was rejected: {error}. Correct the output contract, preserving your work. A text ref must be an absolute path to a UTF-8 file of at most 8192 bytes. To route a path as text, put it in text and omit ref. Return a fresh complete answer and the completion sentinel.\n"
    )
}
/// Whether a turn that ended with this error left its seat to go on in: it
/// stopped without its done line, never took its brief, or spent its quota.
fn keeps_seat(error: &str) -> bool {
    [
        "seat_idle_without_sentinel",
        "seat_stuck",
        crate::quota::CODE,
    ]
    .iter()
    .any(|code| error.contains(code))
}
/// A turn that stopped short in a seat it left to go on in.
fn stopped_short(result: &DispatchResult) -> bool {
    result.status == "error" && keeps_seat(&result.text)
}
fn continuation_prompt(prompt: &str) -> String {
    format!(
        "{prompt}\nThis step stopped before you said it was done, and its run goes on now. If the work is finished, give your final answer again, ending with the done line; otherwise finish it first.\n"
    )
}
/// The turn that goes on for the `n`th time from the turn `phase`.
fn continued(phase: &str, n: usize) -> String {
    match phase {
        "initial" => format!("continue-{n}"),
        phase => format!("{phase}-continue-{n}"),
    }
}
/// The dispatch id of a turn of this attempt's seat.
pub(super) fn phase_key(request: &OpenDispatch, phase: &str) -> String {
    dispatch_key(
        &request.run_id,
        &request.step_id,
        &request.seat_id,
        request.attempt,
        phase,
    )
}
/// The output correction owed by a turn (the initial one, or a continuation
/// after a resume) that completed with a rejected output contract: its
/// phase and the rejection.
fn owed_correction(
    request: &OpenDispatch,
    phase: &str,
    result: &DispatchResult,
) -> Option<(String, String)> {
    if result.status != "ok" || request.dispatch_id != phase_key(request, "initial") {
        return None;
    }
    let correction = if phase == "initial" {
        "output-correction".to_owned()
    } else {
        format!("{phase}-correction")
    };
    step_outputs(&request.step, &result.text)
        .err()
        .map(|error| (correction, error))
}
#[allow(clippy::too_many_arguments)]
fn dispatch_data(
    id: &str,
    node: &str,
    definition: &Seat,
    seat: &SeatId,
    path: &str,
    prompt: &str,
    phase: &str,
    rejection: &str,
    recorded_before_send: bool,
) -> Map<String, Value> {
    let prompt_sha = hex::encode(Sha256::digest(prompt.as_bytes()));
    let mut data = json!({"dispatch_id":id,"step_id":node,"seat_id":definition.id,"agent":definition.agent,"harness":definition.harness,"session":seat.session_name,"session_ref":format!("terminal:{}",seat.session_name),"brief_path":path,"prompt_sha256":prompt_sha,"prompt_ref":"","phase":phase,"recorded_before_send":recorded_before_send,"native_ack":false});
    if !rejection.is_empty() {
        data["rejection"] = rejection.into();
    }
    data.as_object().cloned().unwrap_or_default()
}
fn dispatch_id(request: &StepExecution, definition: &Seat, phase: &str) -> String {
    dispatch_key(
        &request.run_id,
        &request.step.id,
        &definition.id,
        request.attempt,
        phase,
    )
}
fn dispatch_key(run: &str, node: &str, definition: &str, attempt: i64, phase: &str) -> String {
    let digest =
        Sha256::digest(format!("{run}\0{node}\0{definition}\0{attempt}\0{phase}").as_bytes());
    format!("dsp_{}", hex::encode(digest))
}

/// Publishes a placed turn on its node and describes it for the run's ledger.
async fn published_turn(
    seats: &dyn SeatSide,
    dispatch: &str,
    environment: &str,
    turn: &crate::TurnWorkspace,
    definition: &str,
) -> Result<ExecutionEvent, String> {
    let published = seats
        .publish_turn(environment, turn)
        .await
        .map_err(|error| error.message)?;
    let data = json!({"dispatch_id":dispatch,"environment":environment,"commit":published.commit,"reference":published.reference});
    Ok(ExecutionEvent {
        kind: "workspace_turn".into(),
        seat_id: definition.into(),
        data: data.as_object().cloned().unwrap_or_default(),
    })
}
