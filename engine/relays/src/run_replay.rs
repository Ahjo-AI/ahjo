//! Rebuild pending deliveries and open work in ledger order.
use crate::graph::{endpoint_card, endpoint_port, judge_chain, outgoing, outgoing_from_port};
use crate::{GateFeedback, GateReason, RoutedInput, RunEvent, merge_port_inputs};
use ahjo_relay_model::old_user_gates::{ASKED, asked_seq};
use ahjo_relay_model::{PublicOrigin, Relay};
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};

#[derive(Default)]
pub(crate) struct Replay {
    pub ports: BTreeMap<String, BTreeMap<String, (RoutedInput, bool)>>,
    pub queue: BTreeMap<String, VecDeque<RoutedInput>>,
    pub attempts: BTreeMap<String, i64>,
    pub open: BTreeMap<String, RunEvent>,
    pub evaluating: BTreeMap<String, RunEvent>,
    pub ended: Vec<EndDelivery>,
    pub waiting: BTreeMap<u64, Vec<String>>,
    pub unfinished: BTreeSet<String>,
    /// Gates picking a step's best attempt: they take no new input until
    /// the pick ends.
    pub picking: BTreeSet<String>,
    /// For each gate fed by several steps, the latest output of each since
    /// its last pick, by step: the gate picks once every step has one.
    pub gathered: BTreeMap<String, BTreeMap<String, RoutedInput>>,
}

pub(crate) struct EndDelivery {
    pub end_id: String,
    pub outcome: ahjo_relay_model::EndOutcome,
    pub gate_id: String,
    pub reason: String,
    pub actor: String,
    pub findings: String,
}

impl Replay {
    pub fn read(relay: &Relay, events: &[RunEvent]) -> Self {
        let mut state = Self::default();
        let judges: HashSet<_> = relay
            .gates
            .iter()
            .flat_map(|g| judge_chain(relay, &g.id))
            .map(|f| f.id.as_str())
            .collect();
        for event in events {
            match event.kind.as_str() {
                "card_started"
                    if relay.step(&event.card_id).is_some()
                        && !judges.contains(event.card_id.as_str()) =>
                {
                    state.attempts.insert(event.card_id.clone(), event.attempt);
                    if !state.open.contains_key(&event.card_id)
                        && let Some(ports) = state.ports.get_mut(&event.card_id)
                    {
                        for (_, unread) in ports.values_mut() {
                            *unread = false;
                        }
                    }
                    state.open.insert(event.card_id.clone(), event.clone());
                }
                "card_output" => {
                    state.open.remove(&event.card_id);
                    if judges.contains(event.card_id.as_str()) {
                        continue;
                    }
                    if let Some(step) = relay.step(&event.card_id) {
                        let outputs = event
                            .data
                            .get("outputs")
                            .and_then(|value| value.as_object());
                        if step.outputs.iter().any(|port| {
                            !outputs.is_some_and(|outputs| outputs.contains_key(&port.id))
                        }) {
                            state.unfinished.insert(event.card_id.clone());
                        } else {
                            state.unfinished.remove(&event.card_id);
                        }
                    }
                    for edge in outgoing(relay, &event.card_id) {
                        let port = endpoint_port(&edge.from);
                        let Some(payload) = event.data.get("outputs").and_then(|v| v.get(port))
                        else {
                            continue;
                        };
                        let input = RoutedInput {
                            wire_id: edge.id.clone(),
                            from_card_id: event.card_id.clone(),
                            from_port_id: port.into(),
                            to_port_id: endpoint_port(&edge.to).into(),
                            text: payload["text"].as_str().unwrap_or("").into(),
                            r#ref: payload["ref"]
                                .as_str()
                                .filter(|s| !s.is_empty())
                                .map(str::to_owned)
                                .unwrap_or_else(|| {
                                    format!("ledger://{}/{}", event.run_id, edge.id)
                                }),
                            report_ref: payload["report_ref"].as_str().unwrap_or("").into(),
                            artifact_ref: payload["artifact_ref"].as_str().unwrap_or("").into(),
                            kind: payload["kind"].as_str().unwrap_or("").into(),
                            origin: Some(PublicOrigin {
                                card_id: event.card_id.clone(),
                                port_id: port.into(),
                                attempt: event.attempt,
                            }),
                            ..Default::default()
                        };
                        state.deliver(relay, &edge.to, input, "", "", event);
                    }
                }
                // A pick settles the step's pending send-back, as its output
                // would: the step runs no more on those inputs.
                "pick_started" => {
                    state.open.remove(&event.card_id);
                    if let Some(ports) = state.ports.get_mut(&event.card_id) {
                        for (_, unread) in ports.values_mut() {
                            *unread = false;
                        }
                    }
                    state.picking.insert(event.gate_id.clone());
                    if event.card_id == event.gate_id {
                        state.gathered.remove(&event.gate_id);
                    }
                }
                ASKED if crate::run_pick::is_pick(event) => {}
                "gate_evaluating" => {
                    if let Some(queue) = state.queue.get_mut(&event.gate_id) {
                        queue.pop_front();
                    }
                    state
                        .evaluating
                        .insert(event.gate_id.clone(), event.clone());
                }
                ASKED => {
                    state.evaluating.remove(&event.gate_id);
                }
                "gate_verdict" => {
                    let pick = crate::run_pick::is_pick(event);
                    if pick {
                        state.picking.remove(&event.gate_id);
                    } else if asked_seq(&event.data).is_none() {
                        state.evaluating.remove(&event.gate_id);
                    }
                    let route = event
                        .data
                        .get("route_port")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if route != "pass" && route != "fail" {
                        continue;
                    }
                    let Ok(input) = serde_json::from_value::<RoutedInput>(
                        event.data.get("input_ref").cloned().unwrap_or_default(),
                    ) else {
                        continue;
                    };
                    let reason = event
                        .data
                        .get("reason")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let routed: HashSet<&str> = event
                        .data
                        .get("routed_wires")
                        .and_then(|v| v.as_array())
                        .into_iter()
                        .flatten()
                        .filter_map(|v| v.as_str())
                        .collect();
                    for edge in outgoing_from_port(relay, &event.gate_id, route) {
                        if !routed.is_empty() && !routed.contains(edge.id.as_str()) {
                            continue;
                        }
                        let mut next = input.clone();
                        if route == "fail" {
                            next.r#ref = format!("ledger://{}/{}", event.run_id, edge.id);
                            next.kind.clear();
                            next.feedback = Some(Box::new(GateFeedback {
                                gate_id: event.gate_id.clone(),
                                gate_attempt: event.attempt,
                                verdict: "fail".into(),
                                reason: reason.into(),
                                original_ref: input.r#ref.clone(),
                                original_text: input.text.clone(),
                                original_kind: input.kind.clone(),
                                evidence: event
                                    .data
                                    .get("evidence")
                                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                                    .unwrap_or_default(),
                                earlier: input.feedback.clone(),
                            }));
                        } else if !pick
                            && let Some(decision) = crate::old_user_gates::answer_to(events, event)
                        {
                            let text = decision
                                .data
                                .get("reason")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            if !text.is_empty() {
                                next.reason = Some(Box::new(GateReason {
                                    gate_id: event.gate_id.clone(),
                                    gate_attempt: event.attempt,
                                    requested_seq: asked_seq(&event.data).unwrap_or(0),
                                    decided_by: decision
                                        .data
                                        .get("decided_by")
                                        .and_then(|v| v.as_str())
                                        .filter(|s| !s.is_empty())
                                        .unwrap_or(&decision.actor)
                                        .to_owned(),
                                    text: text.into(),
                                    original_ref: input.r#ref.clone(),
                                    original_text: input.text.clone(),
                                    original_kind: input.kind.clone(),
                                    earlier: input.reason.clone(),
                                }));
                            }
                        }
                        if route == "fail" {
                            next.wire_id = edge.id.clone();
                            next.from_card_id = event.gate_id.clone();
                            next.from_port_id = route.into();
                        }
                        next.to_port_id = endpoint_port(&edge.to).into();
                        state.deliver(relay, &edge.to, next, &event.gate_id, reason, event);
                    }
                }
                _ => {}
            }
        }
        state
    }
    fn deliver(
        &mut self,
        relay: &Relay,
        endpoint: &str,
        input: RoutedInput,
        gate: &str,
        reason: &str,
        event: &RunEvent,
    ) {
        let node = endpoint_card(endpoint);
        if relay.gate(node).is_some() {
            if crate::graph::gathers(relay, node)
                && crate::graph::gate_feeders(relay, node).contains(&input.from_card_id.as_str())
            {
                (self.gathered.entry(node.into()).or_default())
                    .insert(input.from_card_id.clone(), input);
            } else {
                self.queue.entry(node.into()).or_default().push_back(input);
            }
        } else if let Some(end) = relay.end(node) {
            self.ended.push(EndDelivery {
                end_id: end.id.clone(),
                outcome: end.outcome,
                gate_id: gate.into(),
                reason: if gate.is_empty() {
                    format!("the path ended at {} (rejected)", end.title)
                } else {
                    reason.into()
                },
                actor: event.actor.clone(),
                findings: input.text,
            });
        } else if relay.step(node).is_some() {
            let port = endpoint_port(endpoint).to_owned();
            let ports = self.ports.entry(node.into()).or_default();
            let next = match ports.remove(&port) {
                Some((older, true)) => merge_port_inputs(older, input),
                _ => input,
            };
            ports.insert(port, (next, true));
            if let Some(step) = relay.step(node)
                && step
                    .inputs
                    .iter()
                    .any(|input| !ports.contains_key(&input.id))
            {
                let waiting = self.waiting.entry(event.seq).or_default();
                if !waiting.iter().any(|id| id == node) {
                    waiting.push(node.into());
                }
            }
        }
    }
}

pub(crate) fn note_waiting(
    c: &crate::Coordinator,
    id: &str,
    control: &crate::coordinator::Control,
    relay: &Relay,
    replay: &Replay,
    range: (u64, u64),
) -> std::io::Result<bool> {
    use crate::run_worker::event;
    use serde_json::json;
    fn append(
        c: &crate::Coordinator,
        id: &str,
        control: &crate::coordinator::Control,
        event: RunEvent,
    ) -> std::io::Result<()> {
        crate::run_worker::append_live(c, id, control, event).map(|_| ())
    }
    let mut noted_waiting = false;
    for (_, nodes) in replay
        .waiting
        .iter()
        .filter(|(seq, _)| **seq > range.0 && **seq <= range.1)
    {
        for node in nodes {
            let Some(step) = relay.step(node) else {
                continue;
            };
            let Some(ports) = replay.ports.get(node) else {
                continue;
            };
            let missing: Vec<_> = step
                .inputs
                .iter()
                .filter(|p| !ports.contains_key(&p.id))
                .map(|p| p.id.clone())
                .collect();
            if missing.is_empty() {
                continue;
            }
            append(
                c,
                id,
                control,
                event(
                    "card_waiting",
                    node,
                    0,
                    json!({"needed_inputs":missing.len(),"ready_inputs":ports.len(),"total_inputs":step.inputs.len(),"waiting_for":missing}),
                ),
            )?;
            noted_waiting = true;
        }
    }
    Ok(noted_waiting)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_relay_model::{Gate, Port, Step, Wire};
    use serde_json::json;
    fn ev(seq: u64, kind: &str, node: &str, data: serde_json::Value) -> RunEvent {
        RunEvent {
            seq,
            run_id: "run_test".into(),
            kind: kind.into(),
            card_id: node.into(),
            data: data.as_object().unwrap().clone(),
            ..Default::default()
        }
    }
    #[test]
    fn a_delivery_during_work_stays_unread_after_its_output() {
        let relay = Relay {
            steps: vec![Step {
                id: "work".into(),
                inputs: vec![Port {
                    id: "in".into(),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            wires: vec![Wire {
                id: "edge".into(),
                from: "input:out".into(),
                to: "work:in".into(),
            }],
            ..Default::default()
        };
        let output = |seq, text| {
            ev(
                seq,
                "card_output",
                "input",
                json!({"outputs":{"out":{"text":text}}}),
            )
        };
        let started = ev(
            2,
            "card_started",
            "work",
            json!({"input_refs":[{"text":"first"}]}),
        );
        let replay = Replay::read(
            &relay,
            &[
                output(1, "first"),
                started,
                output(3, "second"),
                ev(4, "card_output", "work", json!({"outputs":{}})),
            ],
        );
        assert_eq!(replay.ports["work"]["in"].0.text, "second");
        assert!(replay.ports["work"]["in"].1);
        assert!(!replay.open.contains_key("work"));
    }
    #[test]
    fn replay_uses_the_edges_recorded_by_the_verdict() {
        let relay = Relay {
            gates: vec![Gate {
                id: "gate".into(),
                ..Default::default()
            }],
            steps: ["a", "b"]
                .into_iter()
                .map(|id| Step {
                    id: id.into(),
                    inputs: vec![Port {
                        id: "in".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                })
                .collect(),
            wires: vec![
                Wire {
                    id: "edge_a".into(),
                    from: "gate:pass".into(),
                    to: "a:in".into(),
                },
                Wire {
                    id: "edge_b".into(),
                    from: "gate:pass".into(),
                    to: "b:in".into(),
                },
            ],
            ..Default::default()
        };
        let mut verdict = ev(
            1,
            "gate_verdict",
            "gate",
            json!({"route_port":"pass","routed_wires":["edge_b"],"input_ref":{"text":"work"}}),
        );
        verdict.gate_id = "gate".into();
        let replay = Replay::read(&relay, &[verdict]);
        assert!(!replay.ports.contains_key("a"));
        assert_eq!(replay.ports["b"]["in"].0.text, "work");
    }
    #[test]
    fn rejected_end_keeps_an_empty_gate_reason() {
        let relay = Relay {
            gates: vec![Gate {
                id: "gate".into(),
                ..Default::default()
            }],
            ends: vec![ahjo_relay_model::End {
                id: "end".into(),
                title: "No".into(),
                outcome: ahjo_relay_model::EndOutcome::Rejected,
            }],
            wires: vec![Wire {
                id: "fail".into(),
                from: "gate:fail".into(),
                to: "end:in".into(),
            }],
            ..Default::default()
        };
        let mut verdict = ev(
            1,
            "gate_verdict",
            "gate",
            json!({"route_port":"fail","reason":"","input_ref":{"text":"work"}}),
        );
        verdict.gate_id = "gate".into();
        let replay = Replay::read(&relay, &[verdict]);
        assert_eq!(replay.ended[0].reason, "");
    }
    #[test]
    fn routed_user_answer_keeps_the_recorded_actor() {
        let relay = Relay {
            gates: vec![Gate {
                id: "gate".into(),
                ..Default::default()
            }],
            steps: vec![Step {
                id: "work".into(),
                inputs: vec![Port {
                    id: "in".into(),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            wires: vec![Wire {
                id: "edge".into(),
                from: "gate:pass".into(),
                to: "work:in".into(),
            }],
            ..Default::default()
        };
        let mut decision = ev(
            2,
            "user_verdict_recorded",
            "gate",
            json!({"requested_seq":1,"reason":"approved","decided_by":"agent:alice"}),
        );
        decision.gate_id = "gate".into();
        decision.actor = "agent:alice".into();
        let mut verdict = ev(
            3,
            "gate_verdict",
            "gate",
            json!({"requested_seq":1,"route_port":"pass","routed_wires":["edge"],"input_ref":{"text":"work"}}),
        );
        verdict.gate_id = "gate".into();
        let replay = Replay::read(&relay, &[decision, verdict]);
        let reason = replay.ports["work"]["in"].0.reason.as_ref().unwrap();
        assert_eq!(reason.decided_by, "agent:alice");
        assert_eq!(reason.text, "approved");
    }
    #[test]
    fn routing_an_old_user_verdict_keeps_a_newer_evaluation_open() {
        let relay = Relay {
            gates: vec![Gate {
                id: "gate".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let gate_event = |seq, kind, data| {
            let mut event = ev(seq, kind, "gate", data);
            event.gate_id = "gate".into();
            event
        };
        let events = vec![
            gate_event(1, "gate_evaluating", json!({"input_ref":{"text":"first"}})),
            gate_event(
                2,
                "user_input_requested",
                json!({"input_ref":{"text":"first"}}),
            ),
            gate_event(
                3,
                "user_verdict_recorded",
                json!({"requested_seq":2,"verdict":"pass","reason":"ok"}),
            ),
            gate_event(4, "gate_evaluating", json!({"input_ref":{"text":"new"}})),
            gate_event(
                5,
                "gate_verdict",
                json!({"requested_seq":2,"verdict":"pass","reason":"ok","route_port":"pass","input_ref":{"text":"first"}}),
            ),
        ];
        assert_eq!(Replay::read(&relay, &events).evaluating["gate"].seq, 4);
    }
}
