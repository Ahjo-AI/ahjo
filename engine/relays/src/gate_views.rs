//! Driver-facing gate state on the frozen graph.

use ahjo_relay_model::{GateState, RunGate};
use serde_json::Value;

use crate::{Coordinator, Error};

impl Coordinator {
    /// Every gate on the frozen relay, including gates not reached yet.
    pub fn gates(&self, id: &str) -> Result<Vec<RunGate>, Error> {
        let events = self.ledger(id).map_err(crate::error::io)?.read()?;
        let run = crate::project_run(&events, id)?;
        let relay = self.frozen_relay(id)?;
        Ok(relay
            .gates
            .iter()
            .map(|gate| {
                let waiting = run.waiting_gates.iter().find(|g| g.gate_id == gate.id);
                let answer = events.iter().rev().find(|e| {
                    e.gate_id == gate.id
                        && (e.kind == "user_verdict_recorded" || e.kind == "gate_verdict")
                });
                let state = if let Some(waiting) = waiting {
                    GateState::Waiting {
                        requested_seq: waiting.requested_seq,
                    }
                } else if let Some(answer) = answer {
                    let answer = answer
                        .data
                        .get("requested_seq")
                        .and_then(Value::as_u64)
                        .and_then(|seq| {
                            events.iter().rev().find(|e| {
                                e.kind == "user_verdict_recorded"
                                    && e.gate_id == gate.id
                                    && e.data.get("requested_seq").and_then(Value::as_u64)
                                        == Some(seq)
                            })
                        })
                        .unwrap_or(answer);
                    GateState::Answered {
                        verdict: answer
                            .data
                            .get("verdict")
                            .and_then(Value::as_str)
                            .unwrap_or(if answer.data.contains_key("pick") {
                                "pass"
                            } else {
                                ""
                            })
                            .into(),
                        by: answer
                            .data
                            .get("decided_by")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .unwrap_or(&answer.actor)
                            .into(),
                        seat_id: answer
                            .data
                            .get("seat_id")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned),
                    }
                } else {
                    GateState::NotReached
                };
                RunGate {
                    gate: gate.id.clone(),
                    title: gate.title.clone(),
                    state,
                }
            })
            .collect())
    }
}
