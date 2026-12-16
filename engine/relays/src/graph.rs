//! Reading a relay as a graph: endpoints, wires, reach and judge chains.

use std::collections::{HashSet, VecDeque};

use ahjo_relay_model::{
    END_IN, GATE_FAIL, GATE_IN, GATE_JUDGE, GATE_PASS, Gate, INPUT_CARD_OUT, Relay, Step, Wire,
};

/// Which way a port carries work.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Input,
    Output,
}

/// Splits `node:port` at its first colon; both parts must be present.
pub fn split_endpoint(endpoint: &str) -> Option<(&str, &str)> {
    endpoint
        .split_once(':')
        .filter(|(node, port)| !node.is_empty() && !port.is_empty())
}

/// The node of an endpoint: everything before its first colon.
pub fn endpoint_card(endpoint: &str) -> &str {
    endpoint.split_once(':').map_or(endpoint, |(node, _)| node)
}

/// The port of an endpoint, or "" when it names none.
pub fn endpoint_port(endpoint: &str) -> &str {
    endpoint.split_once(':').map_or("", |(_, port)| port)
}

/// Whether an endpoint names an existing port that carries work this way.
/// A gate's judge port goes both ways: it sends work to its judges and takes
/// their verdict back.
pub fn endpoint_allows(relay: &Relay, endpoint: &str, direction: Direction) -> bool {
    let Some((node, port)) = split_endpoint(endpoint) else {
        return false;
    };
    if let Some(step) = relay.step(node) {
        let ports = match direction {
            Direction::Input => &step.inputs,
            Direction::Output => &step.outputs,
        };
        return ports.iter().any(|candidate| candidate.id == port);
    }
    if relay.gate(node).is_some() {
        return match port {
            GATE_IN => direction == Direction::Input,
            GATE_PASS | GATE_FAIL => direction == Direction::Output,
            GATE_JUDGE => true,
            _ => false,
        };
    }
    if relay.has_input_card(node) {
        return port == INPUT_CARD_OUT && direction == Direction::Output;
    }
    if relay.end(node).is_some() {
        return port == END_IN && direction == Direction::Input;
    }
    false
}

/// Every wire leaving a node, from any of its ports.
pub fn outgoing<'a>(relay: &'a Relay, node: &'a str) -> impl Iterator<Item = &'a Wire> {
    (relay.wires.iter()).filter(move |wire| endpoint_card(&wire.from) == node)
}

/// Every wire leaving one port of a node.
pub fn outgoing_from_port<'a>(
    relay: &'a Relay,
    node: &'a str,
    port: &'a str,
) -> impl Iterator<Item = &'a Wire> {
    outgoing(relay, node).filter(move |wire| endpoint_port(&wire.from) == port)
}

/// Whether an endpoint is a gate's fail port: the sanctioned pushback route,
/// which may feed an input another wire already feeds.
pub fn is_gate_fail(relay: &Relay, endpoint: &str) -> bool {
    endpoint
        .split_once(':')
        .is_some_and(|(node, port)| port == GATE_FAIL && relay.gate(node).is_some())
}

/// Whether an endpoint is an End node's input, which takes any number of routes.
pub fn is_end_input(relay: &Relay, endpoint: &str) -> bool {
    split_endpoint(endpoint).is_some_and(|(node, port)| port == END_IN && relay.end(node).is_some())
}

/// The steps whose output feeds a gate's `in`, in wire order, each once.
pub fn gate_feeders<'a>(relay: &'a Relay, gate: &str) -> Vec<&'a str> {
    let mut feeders = Vec::new();
    for wire in &relay.wires {
        let from = endpoint_card(&wire.from);
        if endpoint_card(&wire.to) == gate
            && endpoint_port(&wire.to) == GATE_IN
            && relay.gate(gate).is_some()
            && relay.step(from).is_some()
            && !feeders.contains(&from)
        {
            feeders.push(from);
        }
    }
    feeders
}

/// Whether a gate picks one output among several steps that feed it.
pub fn gathers(relay: &Relay, gate: &str) -> bool {
    gate_feeders(relay, gate).len() > 1
}

/// Whether a wire from `from` may feed the gate input `to` beside the wires
/// from `earlier` already there: each comes from the output of a step of its
/// own, and the gate picks one of their outputs.
pub fn joins_gate(relay: &Relay, earlier: &[&str], from: &str, to: &str) -> bool {
    let step_output = |endpoint: &str| {
        relay.step(endpoint_card(endpoint)).is_some()
            && endpoint_allows(relay, endpoint, Direction::Output)
    };
    relay.gate(endpoint_card(to)).is_some()
        && endpoint_port(to) == GATE_IN
        && step_output(from)
        && earlier
            .iter()
            .all(|e| step_output(e) && endpoint_card(e) != endpoint_card(from))
}

/// Every node a run reaches from `root` by following wires, `root` included.
pub fn reachable(relay: &Relay, root: &str) -> HashSet<String> {
    let mut reached = HashSet::from([root.to_owned()]);
    let mut queue = VecDeque::from([root.to_owned()]);
    while let Some(node) = queue.pop_front() {
        for wire in outgoing(relay, &node) {
            let next = endpoint_card(&wire.to);
            if !next.is_empty() && reached.insert(next.to_owned()) {
                queue.push_back(next.to_owned());
            }
        }
    }
    reached
}

/// The gate's judge chain: the steps wired from its judge port, each to the
/// next, and back to that port. From the step the judge port feeds, each step
/// either returns to the port, which completes the chain, or hands on to the
/// first step it feeds. A chain that leaves the steps, loops or never returns
/// is no chain, and the result is empty.
pub fn judge_chain<'a>(relay: &'a Relay, gate: &str) -> Vec<&'a Step> {
    let Some(entry) = outgoing_from_port(relay, gate, GATE_JUDGE).next() else {
        return Vec::new();
    };
    let mut current = endpoint_card(&entry.to);
    let mut visited = HashSet::new();
    let mut chain = Vec::new();
    while !current.is_empty() && visited.insert(current) {
        let Some(step) = relay.step(current) else {
            return Vec::new();
        };
        chain.push(step);
        let mut next = "";
        for wire in outgoing(relay, current) {
            let to = endpoint_card(&wire.to);
            if to == gate && endpoint_port(&wire.to) == GATE_JUDGE {
                return chain;
            }
            if next.is_empty() && relay.step(to).is_some() {
                next = to;
            }
        }
        current = next;
    }
    Vec::new()
}

/// The one gate that judges a step and sends it back: only the step feeds its
/// input, and its fail route returns to the step. Otherwise says why there is
/// none, or why there are too many.
pub fn selecting_gate<'a>(relay: &'a Relay, step: &str) -> Result<&'a Gate, String> {
    let found: Vec<_> = (relay.gates.iter())
        .filter(|gate| {
            let feeds = (relay.wires.iter()).filter(|wire| {
                endpoint_card(&wire.to) == gate.id && endpoint_port(&wire.to) == GATE_IN
            });
            let (mut fed, mut other) = (false, false);
            for wire in feeds {
                if endpoint_card(&wire.from) == step {
                    fed = true;
                } else {
                    other = true;
                }
            }
            fed && !other
                && outgoing_from_port(relay, &gate.id, GATE_FAIL)
                    .any(|wire| endpoint_card(&wire.to) == step)
        })
        .collect();
    let gate = match found.as_slice() {
        [] => {
            return Err("no gate judges it and sends it back: wire a judge gate that only it feeds and whose fail returns to it, or set it to stop or fail".to_owned());
        }
        [gate] => *gate,
        [first, second, ..] => {
            return Err(format!(
                "{} and {} both judge it and send it back, so neither can pick: keep one, or set it to stop or fail",
                relay.card_name(&first.id),
                relay.card_name(&second.id)
            ));
        }
    };
    if !gate.kinds.iter().any(|kind| {
        matches!(
            kind,
            ahjo_relay_model::GateKind::Judge | ahjo_relay_model::GateKind::User
        )
    }) {
        return Err(format!(
            "its gate {} checks with code only, which cannot compare attempts: give it a judge, or set it to stop or fail",
            relay.card_name(&gate.id)
        ));
    }
    Ok(gate)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_relay_model::Port;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Case {
        name: String,
        steps: Vec<String>,
        wires: Vec<(String, String)>,
        chain: Vec<String>,
    }

    /// Archon's shared judge-chain cases, which its engine and cockpit both
    /// follow. Tools are gone, so a Tool there is a node that is not a step.
    #[test]
    fn judge_chains_follow_archons_cases() {
        let cases: Vec<Case> =
            serde_json::from_str(include_str!("../tests/fixtures/judge_chains.json")).unwrap();
        for case in cases {
            let port = |id: &str| {
                vec![Port {
                    id: id.into(),
                    ..Port::default()
                }]
            };
            let relay = Relay {
                steps: (case.steps.iter())
                    .map(|id| Step {
                        id: id.clone(),
                        inputs: port("in"),
                        outputs: port("out"),
                        ..Step::default()
                    })
                    .collect(),
                gates: ["gate_g", "gate_h"]
                    .map(|id| Gate {
                        id: id.into(),
                        ..Gate::default()
                    })
                    .into(),
                wires: (case.wires.iter().enumerate())
                    .map(|(i, (from, to))| Wire {
                        id: format!("wire_{i}"),
                        from: from.clone(),
                        to: to.clone(),
                    })
                    .collect(),
                ..Relay::default()
            };
            let chain: Vec<_> = judge_chain(&relay, "gate_g")
                .iter()
                .map(|f| f.id.clone())
                .collect();
            assert_eq!(chain, case.chain, "{}", case.name);
        }
    }
}
