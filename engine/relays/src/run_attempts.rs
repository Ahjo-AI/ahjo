//! A run's attempts (Archon's run attempts evidence, `run_evidence_attempts.go`):
//! for each step, every attempt in order with when it ran, what it output,
//! the gate verdicts that judged that output and the pick that took it. Each
//! gate evaluation names the output it judges (its input_ref's origin), so a
//! verdict joins the attempt it judged whichever route brought it there.
//!
//! Trimmed from Archon until the rest of the run evidence lands (#111): an
//! attempt's artifact directory listing; a file output carries its path,
//! read through Files.
use crate::RunEvent;
use ahjo_relay_model::{
    AttemptCommand, AttemptInput, AttemptOutput, AttemptPick, AttemptSeat, AttemptTokens,
    AttemptVerdict, EvidenceItem, EvidenceText, ModelTokens, Relay, RunAttempts, StepAttempt,
    StepAttempts, StepPort,
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// The whole answer's cap (Archon's `EvidenceNodeBudgetBytes`); one
/// served text's is `EvidenceText::of`'s.
const BUDGET: usize = 2 << 20;
/// How many evidence items one verdict serves.
const ITEMS_MAX: usize = 100;

pub const RUNNING: &str = "running";
pub const DONE: &str = "done";
pub const STOPPED: &str = "stopped";

fn text(event: &RunEvent, name: &str) -> String {
    str_of(event.data.get(name))
}
/// Adds what a turn spent, by model, to `seat`, whose turns ran on
/// `earlier` until now. The split is kept only once a second model spent
/// some of the seat's tokens.
fn spend(seat: &mut AttemptSeat, earlier: String, turn: Vec<(String, AttemptTokens)>) {
    let before = seat.tokens;
    let total = seat.tokens.get_or_insert_with(AttemptTokens::default);
    for (_, tokens) in &turn {
        total.add(*tokens);
    }
    if seat.by_model.is_empty() {
        let is_split = turn.len() > 1;
        match before {
            Some(tokens) if is_split || turn.iter().any(|(model, _)| *model != earlier) => {
                seat.by_model.push(ModelTokens {
                    model: earlier,
                    tokens,
                });
            }
            _ if is_split => {}
            _ => return,
        }
    }
    for (model, tokens) in turn {
        match seat.by_model.iter_mut().find(|m| m.model == model) {
            Some(known) => known.tokens.add(tokens),
            None => seat.by_model.push(ModelTokens { model, tokens }),
        }
    }
}

fn tokens_of(usage: &Value) -> AttemptTokens {
    let part = |key: &str| usage.get(key).and_then(Value::as_i64).unwrap_or(0);
    AttemptTokens {
        input: part("input"),
        cache_write: part("cache_write"),
        cache_read: part("cache_read"),
        output: part("output"),
    }
}

fn str_of(value: Option<&Value>) -> String {
    value.and_then(Value::as_str).unwrap_or("").to_owned()
}
fn origin(event: &RunEvent) -> Option<(String, i64)> {
    let origin = event.data.get("input_ref")?.get("origin")?;
    Some((
        str_of(origin.get("card_id")),
        origin.get("attempt").and_then(Value::as_i64).unwrap_or(0),
    ))
}

/// Where one evaluation's verdict is: step, attempt and index.
type At = (String, i64, usize);
/// One seat in one attempt: step, attempt and seat.
type SeatAt = (String, i64, String);

/// Milliseconds from one RFC 3339 time to a later one; 0 when either is
/// missing or unreadable.
fn wall_ms(from: &str, to: &str) -> u64 {
    let at = |t: &str| OffsetDateTime::parse(t, &Rfc3339).ok();
    at(from)
        .zip(at(to))
        .map(|(from, to)| (to - from).whole_milliseconds().max(0) as u64)
        .unwrap_or(0)
}

struct Walk<'a> {
    relay: &'a Relay,
    steps: Vec<StepAttempts>,
    index: HashMap<String, usize>,
    /// Each gate's latest evaluation still waiting on its verdict, and
    /// whether it asked the user.
    open: HashMap<String, (At, bool)>,
    /// Each user request's evaluation, by request seq.
    asked: HashMap<u64, At>,
    /// Steps a pick settled: a resume carries none of their attempts on.
    picking: HashMap<String, bool>,
    /// When each seat of each attempt was first sent work and last finished.
    seat_times: HashMap<SeatAt, (String, String)>,
    /// Dispatches whose result is counted, so a replayed result counts once.
    finished: HashSet<String>,
    /// The dispatches of each seat of each attempt whose tokens are not
    /// known.
    uncounted: HashMap<SeatAt, HashSet<String>>,
    /// The run's inputs as `run_started` recorded them: name, kind, value.
    run_inputs: Vec<ahjo_relay_model::RunInput>,
    /// Each seat's first dispatch in each attempt, with the brief path the
    /// dispatch recorded.
    briefs: HashMap<SeatAt, (String, String)>,
}

impl Walk<'_> {
    fn current(&mut self, node: &str) -> Option<&mut StepAttempt> {
        let i = *self.index.get(node)?;
        self.steps[i].attempts.last_mut()
    }
    fn find(&mut self, node: &str, attempt: i64) -> Option<&mut StepAttempt> {
        let i = *self.index.get(node)?;
        self.steps[i]
            .attempts
            .iter_mut()
            .rev()
            .find(|a| a.attempt == attempt)
    }
    fn verdict(&mut self, at: &At) -> Option<&mut AttemptVerdict> {
        self.find(&at.0, at.1)?.verdicts.get_mut(at.2)
    }
    fn gate_title(&self, gate: &str) -> String {
        (self.relay.gates.iter())
            .find(|g| g.id == gate)
            .map(|g| g.title.clone())
            .unwrap_or_default()
    }

    fn started(&mut self, event: &RunEvent) {
        let Some(step) = self.relay.step(&event.card_id) else {
            return;
        };
        if let Some(previous) = self.current(&event.card_id)
            && previous.status == RUNNING
        {
            previous.status = STOPPED.into();
            if previous.ended_at.is_empty() {
                previous.ended_at.clone_from(&event.timestamp);
            }
        }
        if !self.index.contains_key(&event.card_id) {
            let judge_of = (self.relay.gates.iter())
                .filter(|g| {
                    crate::graph::judge_chain(self.relay, &g.id)
                        .iter()
                        .any(|f| f.id == step.id)
                })
                .map(|g| g.id.clone())
                .collect();
            self.index.insert(event.card_id.clone(), self.steps.len());
            self.steps.push(StepAttempts {
                step_id: step.id.clone(),
                title: step.title.clone(),
                judge_of,
                outputs: (step.outputs.iter())
                    .map(|p| StepPort {
                        id: p.id.clone(),
                        label: p.label.clone(),
                        kind: p.kind().as_str().to_owned(),
                    })
                    .collect(),
                attempts: Vec::new(),
            });
        }
        self.picking.remove(&event.card_id);
        let number = event.attempt.max(1);
        // A restart before dispatch records the same attempt again.
        if let Some(last) = self.current(&event.card_id)
            && last.attempt == number
            && last.output_seq == 0
        {
            last.status = RUNNING.into();
            last.ended_at.clear();
            last.stop_reason = None;
            return;
        }
        let i = self.index[&event.card_id];
        let inputs = self.inputs(step, event);
        self.steps[i].attempts.push(StepAttempt {
            attempt: number,
            status: RUNNING.into(),
            started_seq: event.seq,
            started_at: event.timestamp.clone(),
            ended_at: String::new(),
            inputs,
            stop_reason: None,
            output_seq: 0,
            outputs: Vec::new(),
            verdicts: Vec::new(),
            picked: None,
            seats: Vec::new(),
            command: None,
            wall_ms: 0,
        });
    }

    /// What an attempt's `card_started` says came in. The input card's one
    /// output carries every run input, so it comes in as those inputs.
    fn inputs(&self, step: &ahjo_relay_model::Step, event: &RunEvent) -> Vec<AttemptInput> {
        let refs = event.data.get("input_refs").and_then(Value::as_array);
        let mut inputs = Vec::new();
        for routed in refs.into_iter().flatten() {
            let origin = routed.get("origin");
            let from_card = str_of(routed.get("from_card_id"));
            let from = origin
                .map(|o| str_of(o.get("card_id")))
                .filter(|card| !card.is_empty())
                .unwrap_or_else(|| from_card.clone());
            let from_attempt = origin
                .and_then(|o| o.get("attempt"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let (gate, feedback) = match (routed.get("feedback"), routed.get("reason")) {
                (Some(back), _) => (str_of(back.get("gate_id")), str_of(back.get("reason"))),
                (None, Some(passed)) => (str_of(passed.get("gate_id")), str_of(passed.get("text"))),
                (None, None) => (String::new(), String::new()),
            };
            let feedback = (!feedback.is_empty()).then(|| EvidenceText::of(&feedback));
            if self.relay.input_cards.iter().any(|card| card.id == from)
                && !self.run_inputs.is_empty()
            {
                for input in &self.run_inputs {
                    let path = if input.kind == "text" {
                        ""
                    } else {
                        input.value.trim()
                    };
                    inputs.push(AttemptInput {
                        name: input.name.clone(),
                        from: from.clone(),
                        kind: input.kind.clone(),
                        text: EvidenceText::of(&input.value),
                        path: path.to_owned(),
                        ..AttemptInput::default()
                    });
                }
                continue;
            }
            let to_port = str_of(routed.get("to_port_id"));
            let name = (step.inputs.iter())
                .find(|port| port.id == to_port)
                .map(|port| port.label.clone())
                .filter(|label| !label.is_empty())
                .unwrap_or(to_port);
            let from_port = origin
                .map(|o| str_of(o.get("port_id")))
                .unwrap_or_else(|| str_of(routed.get("from_port_id")));
            let mut kind = str_of(routed.get("kind"));
            if kind.is_empty() {
                kind = (self.relay.step(&from))
                    .and_then(|made| made.outputs.iter().find(|port| port.id == from_port))
                    .map(|port| port.kind().as_str().to_owned())
                    .unwrap_or_else(|| "text".into());
            }
            let text = str_of(routed.get("text"));
            let path = [
                str_of(routed.get("ref")),
                str_of(routed.get("artifact_ref")),
            ]
            .into_iter()
            .find(|path| !path.is_empty() && !path.starts_with("ledger://"))
            .or_else(|| {
                (kind != "text" && !text.trim().contains('\n')).then(|| text.trim().to_owned())
            })
            .unwrap_or_default();
            inputs.push(AttemptInput {
                name,
                from,
                from_attempt,
                gate,
                feedback,
                kind,
                text: EvidenceText::of(&text),
                path,
            });
        }
        inputs
    }

    /// A command step's command starts, or ends.
    fn command(&mut self, event: &RunEvent) {
        let Some(attempt) = self.find(&event.card_id, event.attempt.max(1)) else {
            return;
        };
        let number = |key: &str| event.data.get(key).and_then(Value::as_u64).unwrap_or(0);
        if event.kind == "command_started" {
            attempt.command = Some(AttemptCommand {
                command: text(event, "command"),
                timeout_seconds: number("timeout_seconds") as i64,
                ..AttemptCommand::default()
            });
            return;
        }
        let command = attempt.command.get_or_insert_with(AttemptCommand::default);
        command.exit_code = event.data.get("exit_code").and_then(Value::as_i64);
        command.stopped = event
            .data
            .get("stopped")
            .and_then(|stop| serde_json::from_value(stop.clone()).ok());
        command.error = text(event, "error");
        command.stdout_bytes = number("stdout_bytes");
        command.stderr_bytes = number("stderr_bytes");
        command.truncated = event.data.get("truncated").and_then(Value::as_bool) == Some(true);
        command.output = event
            .data
            .get("output")
            .and_then(Value::as_str)
            .map(EvidenceText::of);
    }

    /// The seat of the attempt an event of one of its dispatches belongs to.
    fn seat(&mut self, event: &RunEvent) -> Option<&mut AttemptSeat> {
        let attempt = self.find(&event.card_id, event.attempt.max(1))?;
        let at = match attempt
            .seats
            .iter()
            .position(|s| s.seat_id == event.seat_id)
        {
            Some(at) => at,
            None => {
                attempt.seats.push(AttemptSeat {
                    seat_id: event.seat_id.clone(),
                    ..AttemptSeat::default()
                });
                attempt.seats.len() - 1
            }
        };
        Some(&mut attempt.seats[at])
    }

    /// A seat is sent work: who sits there, on which harness and session.
    fn dispatched(&mut self, event: &RunEvent) {
        if event.seat_id.is_empty() {
            return;
        }
        let Some(seat) = self.seat(event) else {
            return;
        };
        for (field, key) in [
            (&mut seat.agent, "agent"),
            (&mut seat.harness, "harness"),
            (&mut seat.session, "session"),
        ] {
            let value = text(event, key);
            if !value.is_empty() {
                *field = value;
            }
        }
        let key = (
            event.card_id.clone(),
            event.attempt.max(1),
            event.seat_id.clone(),
        );
        let dispatch = text(event, "dispatch_id");
        if !self.finished.contains(&dispatch) {
            let turns = self.uncounted.entry(key.clone()).or_default();
            turns.insert(dispatch);
        }
        self.briefs
            .entry(key.clone())
            .or_insert_with(|| (text(event, "dispatch_id"), text(event, "brief_path")));
        self.seat_times
            .entry(key)
            .or_insert_with(|| (event.timestamp.clone(), String::new()));
    }

    /// A seat's turn finished: the model and effort its transcript names,
    /// the harness's conversation, and the tokens the turn spent.
    fn seat_finished(&mut self, event: &RunEvent) {
        let dispatch = text(event, "dispatch_id");
        if event.seat_id.is_empty() || !self.finished.insert(dispatch.clone()) {
            return;
        }
        let key = (
            event.card_id.clone(),
            event.attempt.max(1),
            event.seat_id.clone(),
        );
        let Some(seat) = self.seat(event) else {
            return;
        };
        // The model its turns ran on until this one.
        let earlier = seat.model.clone();
        for (field, key) in [
            (&mut seat.model, "model"),
            (&mut seat.effort, "effort"),
            (&mut seat.conversation, "native_session_id"),
        ] {
            let value = text(event, key);
            if !value.is_empty() {
                *field = value;
            }
        }
        // No turn spends nothing: all zeros is a transcript in which the
        // turn was not found.
        let spent = (event.data.get("usage").map(tokens_of))
            .filter(|spent| *spent != AttemptTokens::default());
        if let Some(spent) = spent {
            let model = text(event, "model");
            let split = event.data.get("usage_by_model").and_then(Value::as_object);
            let turn: Vec<(String, AttemptTokens)> = match split {
                Some(split) => split
                    .iter()
                    .map(|(model, usage)| (model.clone(), tokens_of(usage)))
                    .collect(),
                None => vec![(model, spent)],
            };
            spend(seat, earlier, turn);
        }
        let turns = self.uncounted.entry(key.clone()).or_default();
        if spent.is_some() {
            turns.remove(&dispatch);
        } else {
            turns.insert(dispatch);
        }
        let mut finished = text(event, "finished_at");
        if finished.is_empty() {
            finished.clone_from(&event.timestamp);
        }
        let times = self
            .seat_times
            .entry(key)
            .or_insert_with(|| (event.timestamp.clone(), String::new()));
        times.1 = finished;
    }

    fn output(&mut self, event: &RunEvent) {
        let Some(&i) = self.index.get(&event.card_id) else {
            return;
        };
        let ports = self.steps[i].outputs.clone();
        let Some(attempt) = self.find(&event.card_id, event.attempt.max(1)) else {
            return;
        };
        attempt.status = DONE.into();
        attempt.output_seq = event.seq;
        attempt.ended_at.clone_from(&event.timestamp);
        let payloads = event.data.get("outputs").and_then(Value::as_object);
        let payload_of = |port: &str, label: &str, kind: &str| {
            let payload = payloads.and_then(|p| p.get(port))?;
            Some(AttemptOutput {
                port_id: port.to_owned(),
                label: label.to_owned(),
                kind: kind.to_owned(),
                text: EvidenceText::of(&str_of(payload.get("text"))),
                path: str_of(payload.get("ref")),
            })
        };
        // In the step's port order, then any port it no longer has.
        let mut outputs: Vec<_> = (ports.iter())
            .filter_map(|p| payload_of(&p.id, &p.label, &p.kind))
            .collect();
        for (port, payload) in payloads.into_iter().flatten() {
            if !ports.iter().any(|p| &p.id == port) {
                let kind = str_of(payload.get("kind"));
                let kind = if kind.is_empty() { "text" } else { &kind };
                outputs.extend(payload_of(port, "", kind));
            }
        }
        attempt.outputs = outputs;
    }

    fn evaluating(&mut self, event: &RunEvent, finished: bool) {
        let gate = event.gate_id.clone();
        // A new evaluation replaces a request still waiting.
        if let Some((at, asked)) = self.open.remove(&gate)
            && asked
            && let Some(replaced) = self.verdict(&at)
        {
            replaced.pending = false;
            replaced.superseded = true;
        }
        let Some((node, number)) = origin(event) else {
            return;
        };
        let gate_title = self.gate_title(&gate);
        let Some(attempt) = self.find(&node, number) else {
            return;
        };
        attempt.verdicts.push(AttemptVerdict {
            gate_id: gate.clone(),
            gate_title,
            evaluation_seq: event.seq,
            seq: 0,
            verdict: String::new(),
            pending: !finished,
            superseded: false,
            reason: EvidenceText::default(),
            evidence: Vec::new(),
            decided_by: String::new(),
        });
        let at = (node, number, attempt.verdicts.len() - 1);
        self.open.insert(gate, (at, false));
    }

    fn user_answer(&mut self, event: &RunEvent) {
        let requested = event.data.get("requested_seq").and_then(Value::as_u64);
        let Some(at) = requested.and_then(|seq| self.asked.get(&seq)).cloned() else {
            return;
        };
        if let Some(decided) = self.verdict(&at) {
            decided.verdict = text(event, "verdict");
            decided.pending = false;
            decided.reason = EvidenceText::of(&text(event, "reason"));
            decided.decided_by = text(event, "decided_by");
        }
        if self.open.get(&event.gate_id).is_some_and(|(o, _)| *o == at) {
            self.open.remove(&event.gate_id);
        }
    }

    fn gate_verdict(&mut self, event: &RunEvent) {
        if let Some(pick) = event.data.get("pick") {
            let gate_title = self.gate_title(&event.gate_id);
            let number = pick.get("attempt").and_then(Value::as_i64).unwrap_or(0);
            if let Some(attempt) = self.find(&str_of(pick.get("step_id")), number)
                && attempt.output_seq != 0
            {
                attempt.picked = Some(AttemptPick {
                    gate_id: event.gate_id.clone(),
                    gate_title,
                    seq: event.seq,
                    reason: EvidenceText::of(&text(event, "reason")),
                    decided_by: str_of(pick.get("decided_by")),
                    candidates: (pick.get("candidates").and_then(Value::as_array))
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_i64)
                        .collect(),
                    trigger: str_of(pick.get("trigger")),
                });
            }
            return;
        }
        let waiting = self.open.get(&event.gate_id).map(|(at, _)| at.clone());
        let at = match event.data.get("requested_seq").and_then(Value::as_u64) {
            Some(seq) if seq > 0 => self.asked.get(&seq).cloned(),
            _ => waiting.clone(),
        };
        let Some(at) = at else {
            return;
        };
        if waiting.as_ref() == Some(&at) {
            self.open.remove(&event.gate_id);
        }
        let Some(decided) = self.verdict(&at) else {
            return;
        };
        decided.seq = event.seq;
        decided.verdict = text(event, "verdict");
        decided.pending = false;
        decided.superseded = false;
        decided.reason = EvidenceText::of(&text(event, "reason"));
        decided.evidence = (event.data.get("evidence").and_then(Value::as_array))
            .into_iter()
            .flatten()
            .take(ITEMS_MAX)
            .filter_map(|item| match item {
                Value::String(s) => Some(EvidenceItem {
                    kind: String::new(),
                    text: EvidenceText::of(s),
                }),
                Value::Object(o) => Some(EvidenceItem {
                    kind: str_of(o.get("kind")),
                    text: EvidenceText::of(&str_of(o.get("text"))),
                }),
                _ => None,
            })
            .collect();
        let by = text(event, "decided_by");
        if !by.is_empty() {
            decided.decided_by = by;
        }
    }

    /// The step's limit is spent: its working attempt stopped.
    fn pick_started(&mut self, event: &RunEvent) {
        self.picking.insert(event.card_id.clone(), true);
        let reason = (event.data.get("limit"))
            .and_then(|l| serde_json::from_value::<crate::LimitUse>(l.clone()).ok())
            .map(|l| crate::limits::reason(self.relay, &l))
            .unwrap_or_else(|| "picking the best attempt".into());
        if let Some(attempt) = self.current(&event.card_id)
            && attempt.status == RUNNING
        {
            attempt.status = STOPPED.into();
            attempt.ended_at.clone_from(&event.timestamp);
            attempt.stop_reason = Some(EvidenceText::of(&reason));
        }
    }

    /// A block, failure or cancel stops the running attempts of the steps it
    /// names, with its reason.
    fn stopped(&mut self, event: &RunEvent) {
        let mut nodes = vec![event.card_id.clone(), event.gate_id.clone()];
        for key in ["blocked_card_id", "blocked_gate_id", "card_id"] {
            nodes.push(text(event, key));
        }
        if let Some(limit) = event.data.get("limit") {
            nodes.push(str_of(limit.get("card_id")));
        }
        for dispatch in (event.data.get("open_dispatches").and_then(Value::as_array))
            .into_iter()
            .flatten()
        {
            nodes.push(str_of(dispatch.get("step_id")));
        }
        let mut reason = text(event, "reason");
        if event.kind == "run_failed" && !text(event, "detail").is_empty() {
            reason = text(event, "detail");
        }
        for node in nodes.iter().filter(|n| !n.is_empty()) {
            if let Some(attempt) = self.current(node)
                && attempt.status == RUNNING
            {
                attempt.status = STOPPED.into();
                attempt.ended_at.clone_from(&event.timestamp);
                attempt.stop_reason = Some(EvidenceText::of(&reason));
            }
        }
    }

    /// A resume carries on the attempts a block stopped before they output,
    /// except where a pick settled the step; a redispatch runs them again.
    fn resumed(&mut self, event: &RunEvent) {
        if text(event, "resume_mode") == "redispatch" {
            return;
        }
        for step in &mut self.steps {
            if self.picking.contains_key(&step.step_id) {
                continue;
            }
            if let Some(attempt) = step.attempts.last_mut()
                && attempt.status == STOPPED
                && attempt.output_seq == 0
            {
                attempt.status = RUNNING.into();
                attempt.ended_at.clear();
                attempt.stop_reason = None;
            }
        }
    }
}

/// Reads the brief of a dispatch, by its id and the path recorded for it:
/// where it was read from, and what it says.
pub type ReadBrief<'a> = dyn Fn(&str, &str) -> Option<(String, String)> + 'a;

/// Every attempt of every step of a run, or of the one step `only` names.
/// `brief` reads the brief a dispatch sent, by its id and the path it
/// recorded.
pub fn project_attempts(
    run_id: &str,
    relay: &Relay,
    events: &[RunEvent],
    only: Option<&str>,
    brief: &ReadBrief<'_>,
) -> Result<RunAttempts, crate::Error> {
    (|| -> std::io::Result<RunAttempts> {
        let status = crate::project_run(events, run_id).map_err(crate::error::to_io)?;
        let mut walk = Walk {
            relay,
            steps: Vec::new(),
            index: HashMap::new(),
            open: HashMap::new(),
            asked: HashMap::new(),
            picking: HashMap::new(),
            seat_times: HashMap::new(),
            finished: HashSet::new(),
            uncounted: HashMap::new(),
            run_inputs: Vec::new(),
            briefs: HashMap::new(),
        };
        for event in events {
            match event.kind.as_str() {
                "run_started" => {
                    let inputs = event.data.get("inputs").and_then(Value::as_array);
                    walk.run_inputs = (inputs.into_iter().flatten())
                        .map(|input| {
                            let kind = str_of(input.get("kind"));
                            ahjo_relay_model::RunInput {
                                name: str_of(input.get("name")),
                                kind: if kind.is_empty() { "text".into() } else { kind },
                                value: str_of(input.get("value")),
                            }
                        })
                        .collect();
                }
                "card_started" => walk.started(event),
                "card_output" => walk.output(event),
                "gate_evaluating" => walk.evaluating(event, status.r#final),
                "user_input_requested" => {
                    if let Some((at, asked)) = walk.open.get_mut(&event.gate_id) {
                        *asked = true;
                        walk.asked.insert(event.seq, at.clone());
                    }
                }
                "user_verdict_recorded" => walk.user_answer(event),
                "pick_started" => walk.pick_started(event),
                "gate_verdict" => walk.gate_verdict(event),
                "run_blocked" | "run_failed" | "run_canceled" => walk.stopped(event),
                "run_resumed" => walk.resumed(event),
                "seat_dispatch" => walk.dispatched(event),
                "seat_result" => walk.seat_finished(event),
                "command_started" | "command_ended" => walk.command(event),
                _ => {}
            }
        }
        if status.r#final {
            let end = format!("run {}", status.status);
            for attempt in walk.steps.iter_mut().flat_map(|s| &mut s.attempts) {
                if attempt.status == RUNNING {
                    attempt.status = STOPPED.into();
                    attempt.ended_at.clone_from(&status.updated_at);
                    attempt.stop_reason = Some(EvidenceText::of(&end));
                }
            }
        }
        for step in &mut walk.steps {
            for attempt in &mut step.attempts {
                if !attempt.ended_at.is_empty() {
                    attempt.wall_ms = wall_ms(&attempt.started_at, &attempt.ended_at);
                }
                for seat in &mut attempt.seats {
                    let key = (step.step_id.clone(), attempt.attempt, seat.seat_id.clone());
                    if let Some((from, to)) = walk.seat_times.get(&key) {
                        seat.wall_ms = wall_ms(from, to);
                    }
                    if let Some(turns) = walk.uncounted.get(&key) {
                        seat.uncounted_turns = turns.len() as u64;
                    }
                    if let Some((dispatch, path)) = walk.briefs.get(&key)
                        && let Some((path, text)) = brief(dispatch, path)
                    {
                        seat.brief = Some(EvidenceText::of(&text));
                        seat.brief_path = path;
                    }
                }
            }
        }
        let mut steps = walk.steps;
        if let Some(only) = only {
            steps.retain(|s| s.step_id == only);
        }
        spend_budget(&mut steps);
        Ok(RunAttempts {
            run_id: run_id.to_owned(),
            steps,
        })
    })()
    .map_err(crate::error::io)
}

/// Spends the answer's budget newest attempt first, so a long run keeps its
/// latest attempts whole and its oldest give way.
fn spend_budget(steps: &mut [StepAttempts]) {
    let mut remaining = BUDGET;
    let mut newest_first: Vec<&mut StepAttempt> =
        steps.iter_mut().flat_map(|s| &mut s.attempts).collect();
    newest_first.sort_by_key(|a| std::cmp::Reverse(a.started_seq));
    let mut spend = |t: &mut EvidenceText| {
        t.cap(remaining);
        remaining -= t.text.len();
    };
    for attempt in newest_first {
        if let Some(r) = &mut attempt.stop_reason {
            spend(r);
        }
        for input in &mut attempt.inputs {
            spend(&mut input.text);
            if let Some(feedback) = &mut input.feedback {
                spend(feedback);
            }
        }
        for brief in attempt.seats.iter_mut().filter_map(|s| s.brief.as_mut()) {
            spend(brief);
        }
        for o in &mut attempt.outputs {
            spend(&mut o.text);
        }
        for v in &mut attempt.verdicts {
            spend(&mut v.reason);
            for e in &mut v.evidence {
                spend(&mut e.text);
            }
        }
        if let Some(p) = &mut attempt.picked {
            spend(&mut p.reason);
        }
        if let Some(output) = attempt.command.as_mut().and_then(|c| c.output.as_mut()) {
            spend(output);
        }
    }
}

impl crate::Coordinator {
    /// Every attempt of every step of run `id`, or of step `only`.
    pub fn attempts(
        &self,
        id: &str,
        only: Option<&str>,
    ) -> Result<ahjo_relay_model::RunAttempts, crate::Error> {
        (|| -> std::io::Result<ahjo_relay_model::RunAttempts> {
            let events = self.ledger(id)?.read().map_err(crate::error::to_io)?;
            let relay = self.frozen_relay(id).map_err(crate::error::to_io)?;
            if let Some(step) = only
                && relay.step(step).is_none()
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!("step {step:?} not found"),
                ));
            }
            // A brief is kept in the seat records under the node's root;
            // a seat store kept elsewhere is found by the path recorded.
            let records = crate::SeatRecords::new(&self.inner.root);
            let brief = |dispatch: &str, recorded: &str| {
                let path: std::path::PathBuf = (!dispatch.is_empty())
                    .then(|| records.brief_path(dispatch).ok())
                    .flatten()
                    .unwrap_or_else(|| recorded.into());
                let text = std::fs::read_to_string(&path).ok()?;
                Some((path.to_string_lossy().into_owned(), text))
            };
            crate::run_attempts::project_attempts(id, &relay, &events, only, &brief)
                .map_err(crate::error::to_io)
        })()
        .map_err(crate::error::io)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_seats_tokens_are_split_by_model_once_a_second_one_spends() {
        let out = |output| AttemptTokens {
            output,
            ..Default::default()
        };
        let split = |seat: &AttemptSeat| -> Vec<(String, i64)> {
            let models = seat.by_model.iter();
            models.map(|m| (m.model.clone(), m.tokens.output)).collect()
        };
        let mut seat = AttemptSeat::default();
        // The first turn names what "default" ran on: no second model.
        spend(&mut seat, "default".into(), vec![("a".into(), out(1))]);
        spend(&mut seat, "a".into(), vec![("a".into(), out(2))]);
        assert_eq!((seat.tokens, split(&seat)), (Some(out(3)), vec![]));
        spend(&mut seat, "a".into(), vec![("b".into(), out(4))]);
        spend(
            &mut seat,
            "b".into(),
            vec![("a".into(), out(5)), ("b".into(), out(6))],
        );
        assert_eq!(seat.tokens, Some(out(18)));
        assert_eq!(split(&seat), [("a".into(), 8), ("b".into(), 10)]);
    }

    #[test]
    fn a_seat_says_how_many_of_its_turns_tokens_are_not_known() {
        let relay = Relay {
            steps: vec![ahjo_relay_model::Step {
                id: "work".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        // Each seat's turns, and how each one's result tells its tokens:
        // `None` never came to a result.
        let seat = |turns: &[Option<Value>]| {
            let mut events = vec![("run_started", json!({})), ("card_started", json!({}))];
            for (n, result) in turns.iter().enumerate() {
                let id = format!("dsp_{n}");
                events.push(("seat_dispatch", json!({"dispatch_id": id})));
                if let Some(result) = result {
                    let mut data = result.clone();
                    data["dispatch_id"] = json!(id);
                    events.push(("seat_result", data.clone()));
                    // Replayed after a restart, a turn is still one turn.
                    events.push(("seat_dispatch", json!({"dispatch_id": id})));
                    events.push(("seat_result", data));
                }
            }
            let events: Vec<_> = (events.into_iter().enumerate())
                .map(|(at, (kind, data))| RunEvent {
                    timestamp: "2026-12-25T10:00:00Z".into(),
                    run_id: "run_a".into(),
                    seq: at as u64 + 1,
                    schema: if at == 0 { crate::LEDGER_SCHEMA } else { 0 },
                    kind: kind.into(),
                    actor: "agent:ahjo".into(),
                    card_id: if at == 0 { "" } else { "work" }.into(),
                    seat_id: if at < 2 { "" } else { "seat" }.into(),
                    attempt: 1,
                    data: data.as_object().unwrap().clone(),
                    ..Default::default()
                })
                .collect();
            let told = project_attempts("run_a", &relay, &events, None, &|_, _| None).unwrap();
            let seat = &told.steps[0].attempts[0].seats[0];
            (seat.tokens.map(|t| t.output), seat.uncounted_turns)
        };
        let spent = |output: i64| {
            let usage = json!({"input": 0, "cache_write": 0, "cache_read": 0, "output": output});
            Some(json!({"model": "opus", "usage": usage}))
        };
        let unread = Some(json!({"model": "opus", "usage_error": "no transcript"}));
        assert_eq!(seat(&[spent(3), spent(4)]), (Some(7), 0));
        assert_eq!(seat(&[None]), (None, 1), "lost in its first turn");
        assert_eq!(seat(&[spent(3), None]), (Some(3), 1), "lost in a later one");
        assert_eq!(seat(&[spent(3), unread]), (Some(3), 1));
        assert_eq!(seat(&[spent(0)]), (None, 1), "all zeros");
        assert_eq!(seat(&[spent(3), spent(0)]), (Some(3), 1));
    }
}
