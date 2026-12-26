//! Wires and routes: every wire joins existing ports, each input has
//! one producer (a gate may take several steps and pick one), every gate can
//! route, every route leads somewhere, and the Input card reaches the rest.

use std::collections::{HashMap, HashSet};

use super::possessive;
use crate::code_check::{code_check, code_check_names};
use crate::graph::{self, Direction};
use ahjo_relay_model::{Code, Finding, GATE_FAIL, GATE_PASS, Gate, GateKind, Relay};

pub fn wire_findings(relay: &Relay) -> Vec<Finding> {
    let mut findings = Vec::new();
    for wire in &relay.wires {
        if !graph::endpoint_allows(relay, &wire.from, Direction::Output) {
            findings.push(Finding::new(
                Code::DanglingWire,
                &wire.id,
                format!(
                    "wire {:?} has a broken 'from' endpoint {:?}: it does not reference an existing card output",
                    wire.id, wire.from
                ),
            ));
        }
        if !graph::endpoint_allows(relay, &wire.to, Direction::Input) {
            findings.push(Finding::new(
                Code::DanglingWire,
                &wire.id,
                format!(
                    "wire {:?} has a broken 'to' endpoint {:?}: it does not reference an existing card input",
                    wire.id, wire.to
                ),
            ));
        }
    }
    // A gate's fail route into a fed input is the pushback route, an End
    // takes any number of routes, and a gate picks among several steps that
    // feed it; none of these counts as a second producer.
    let mut producers: HashMap<&str, Vec<&ahjo_relay_model::Wire>> = HashMap::new();
    for wire in &relay.wires {
        if graph::is_gate_fail(relay, &wire.from) || graph::is_end_input(relay, &wire.to) {
            continue;
        }
        let earlier = producers.entry(&wire.to).or_default();
        let froms: Vec<&str> = earlier.iter().map(|c| c.from.as_str()).collect();
        if let Some(first) = earlier.first()
            && !graph::joins_gate(relay, &froms, &wire.from, &wire.to)
        {
            findings.push(Finding::new(
                Code::DuplicateInputProducer,
                &wire.id,
                format!(
                    "wire {:?} is a second producer for input {:?}; it is already produced by wire {:?}",
                    wire.id, wire.to, first.id
                ),
            ));
            continue;
        }
        earlier.push(wire);
    }
    findings
}

pub fn gate_findings(relay: &Relay) -> Vec<Finding> {
    (relay.gates.iter())
        .filter_map(|gate| {
            let gaps = route_gaps(relay, gate);
            (!gaps.is_empty()).then(|| {
                Finding::new(
                    Code::GateNotRoutable,
                    &gate.id,
                    format!("gate {:?} needs {}", gate.id, gaps.join("; ")),
                )
            })
        })
        .collect()
}

/// What a gate still needs before a run can route through it.
fn route_gaps(relay: &Relay, gate: &Gate) -> Vec<String> {
    if gate.kinds.is_empty() {
        return vec!["at least one kind".to_owned()];
    }
    let mut gaps = Vec::new();
    let mut seen = HashSet::new();
    let gathers = graph::gathers(relay, &gate.id);
    for kind in &gate.kinds {
        if !seen.insert(*kind) {
            continue;
        }
        match kind {
            GateKind::Code if gathers => gaps.push(
                "a judge in place of its code check: several steps feed it, and a check cannot pick one of their outputs".to_owned(),
            ),
            GateKind::Code => gaps.extend(code_check_gap(relay, gate)),
            GateKind::Judge if graph::judge_chain(relay, &gate.id).is_empty() => {
                gaps.push(
                    "a judge chain wired from its judge port through a step and back".to_owned(),
                );
            }
            GateKind::Judge | GateKind::User => {}
        }
    }
    gaps
}

/// Names the missing or malformed part of a gate's code check.
fn code_check_gap(relay: &Relay, gate: &Gate) -> Option<String> {
    let (check, version) = (gate.check.trim(), gate.check_version.trim());
    let registered = code_check_names().join(" or ");
    if check.is_empty() && version.is_empty() {
        return Some(format!("a code check ({registered})"));
    }
    let Some(profile) = code_check(check, version) else {
        return Some(if version.is_empty() {
            format!("a version for code check {check:?}")
        } else if check.is_empty() {
            format!("a code check for version {version:?}")
        } else {
            format!("a registered code check in place of unknown {check}@{version} ({registered})")
        });
    };
    if gate.check_value.trim().is_empty() {
        return Some(format!(
            "{} for code check {}@{}",
            profile.parameter.to_lowercase(),
            profile.id,
            profile.version
        ));
    }
    if profile.id != "exit_code" {
        return None;
    }
    if gate.check_value.trim().parse::<i64>().is_err() {
        return Some(format!(
            "a whole number for code check exit_code@1 in place of {:?}",
            gate.check_value
        ));
    }
    // Only a command step records an exit code.
    let socket = format!("{}:{}", gate.id, ahjo_relay_model::GATE_IN);
    let others: Vec<_> = (relay.wires.iter())
        .filter(|wire| wire.to == socket)
        .map(|wire| graph::endpoint_card(&wire.from))
        .filter(|card| !relay.step(card).is_some_and(|step| step.is_command()))
        .map(|card| format!("{:?}", relay.card_name(card)))
        .collect();
    (!others.is_empty()).then(|| {
        format!(
            "a command step feeding it in place of {}: exit_code@1 reads the exit code a command step recorded",
            others.join(" and ")
        )
    })
}

/// Every step output and gate pass or fail route without a wire.
pub fn route_findings(relay: &Relay) -> Vec<Finding> {
    let wired: HashSet<&str> = relay.wires.iter().map(|c| c.from.as_str()).collect();
    let mut findings = Vec::new();
    let mut add = |card: &str, route: String| {
        findings.push(Finding::new(
            Code::RouteLeadsNowhere,
            card,
            format!(
                "{} {route} leads nowhere: wire it to a step or an End card",
                possessive(relay.card_name(card))
            ),
        ));
    };
    for step in &relay.steps {
        for port in &step.outputs {
            if !wired.contains(format!("{}:{}", step.id, port.id).as_str()) {
                let route = if step.outputs.len() > 1 {
                    format!("{:?} output", port.name())
                } else {
                    "output".to_owned()
                };
                add(&step.id, route);
            }
        }
    }
    for gate in &relay.gates {
        for port in [GATE_PASS, GATE_FAIL] {
            if !wired.contains(format!("{}:{port}", gate.id).as_str()) {
                add(&gate.id, format!("{port} route"));
            }
        }
    }
    findings
}

/// Every input of a step a run reaches that nothing feeds before the step
/// first runs. A step runs once each of its inputs holds work, so a run that
/// reaches it would wait there and stop. That holds for an input no wire
/// feeds, and for one only the fail routes of gates downstream of the step
/// feed: those gates decide only after the step has run (ahjo-b5j.14). A
/// step no run reaches is warned of as unreachable instead.
pub fn unfed_input_findings(relay: &Relay) -> Vec<Finding> {
    let reached: HashSet<String> = (relay.input_cards.iter())
        .flat_map(|card| graph::reachable(relay, &card.id))
        .collect();
    let mut findings = Vec::new();
    for step in relay.steps.iter().filter(|f| reached.contains(&f.id)) {
        let mut reached_before: Option<HashSet<String>> = None;
        for port in &step.inputs {
            let socket = format!("{}:{}", step.id, port.id);
            let producers: Vec<&str> = (relay.wires.iter())
                .filter(|wire| wire.to == socket)
                .map(|wire| wire.from.as_str())
                .collect();
            let input = format!(
                "{} input {:?} ({})",
                possessive(relay.card_name(&step.id)),
                port.name(),
                port.id
            );
            let message = if producers.is_empty() {
                format!(
                    "{input} has no wire into it, so a run that reaches the step \
                     waits there and stops; wire an earlier step's output to it or remove the input"
                )
            } else {
                let before = reached_before.get_or_insert_with(|| reached_without(relay, &step.id));
                let late: Vec<&str> = (producers.iter())
                    .filter(|from| graph::is_gate_fail(relay, from))
                    .map(|from| graph::endpoint_card(from))
                    .filter(|gate| !before.contains(*gate))
                    .collect();
                if late.len() < producers.len() {
                    continue;
                }
                let gates: Vec<_> = (late.iter())
                    .map(|gate| format!("{:?}", relay.card_name(gate)))
                    .collect();
                let others: Vec<_> = (step.inputs.iter())
                    .filter(|other| other.id != port.id)
                    .map(|other| format!("{:?}", other.name()))
                    .collect();
                format!(
                    "{input} is fed only by the fail route of {}, which decides only after the step has run, \
                     so the step never starts and a run that reaches it stops there; wire the fail route \
                     into an input the step already has ({}) and remove this one: on a reject the step \
                     runs again on the reason, its rejected work and its other inputs",
                    gates.join(" and "),
                    others.join(" or ")
                )
            };
            findings.push(Finding::new(Code::InputWithoutProducer, &step.id, message));
        }
    }
    findings
}

/// Every card a run reaches from the Input cards without passing `step`.
fn reached_without(relay: &Relay, step: &str) -> HashSet<String> {
    let mut reached: HashSet<String> = (relay.input_cards.iter())
        .map(|card| card.id.clone())
        .collect();
    let mut queue: Vec<String> = reached.iter().cloned().collect();
    while let Some(card) = queue.pop() {
        for wire in graph::outgoing(relay, &card) {
            let next = graph::endpoint_card(&wire.to);
            if next != step && !next.is_empty() && reached.insert(next.to_owned()) {
                queue.push(next.to_owned());
            }
        }
    }
    reached
}

/// One Input card per relay, on a channel the user can be reached by.
pub fn input_card_findings(relay: &Relay) -> Vec<Finding> {
    let mut findings = Vec::new();
    match relay.input_cards.len() {
        0 => findings.push(Finding::new(
            Code::RelayCount,
            "",
            "a relay needs its Input card to run; add one on the canvas".to_owned(),
        )),
        1 => {}
        count => {
            let cards: Vec<_> = (relay.input_cards.iter())
                .map(|card| format!("{:?} ({})", card.title, card.id))
                .collect();
            findings.push(Finding::new(
                Code::SeveralInputCards,
                "",
                format!(
                    "relay {slug:?} holds {count} Input cards, {}; a relay has one, so no run can start from it. \
                     Split it: copy {slug}.relay.toml beside itself under a new slug and give the copy a new id, slug and title, \
                     then delete from each file the Input cards, and the steps only they reach, that belong to the other",
                    cards.join(", "),
                    slug = relay.slug,
                ),
            ));
        }
    }
    findings
}

/// An Input card with no wire out cannot start a run.
pub fn not_runnable_findings(relay: &Relay) -> Vec<Finding> {
    (relay.input_cards.iter())
        .filter(|card| graph::outgoing(relay, &card.id).next().is_none())
        .map(|card| {
            Finding::new(
                Code::RelayNotRunnable,
                &card.id,
                format!(
                    "Input card {:?} has no outgoing wire, so it cannot start a run; wire it to a first step",
                    card.id
                ),
            )
        })
        .collect()
}

/// Every step, gate and End card no path from the Input card reaches. A
/// judge is reached through its gate's judge port.
pub fn unreachable_findings(relay: &Relay) -> Vec<Finding> {
    if relay.input_cards.is_empty() {
        return Vec::new();
    }
    let reached: HashSet<String> = (relay.input_cards.iter())
        .flat_map(|card| graph::reachable(relay, &card.id))
        .collect();
    let cards = (relay.steps.iter().map(|n| (&n.id, "step")))
        .chain(relay.gates.iter().map(|n| (&n.id, "gate")))
        .chain(relay.ends.iter().map(|n| (&n.id, "End card")));
    cards
        .filter(|(id, _)| !reached.contains(id.as_str()))
        .map(|(id, kind)| {
            Finding::new(
                Code::UnreachableCard,
                id,
                format!(
                    "No path from the Input card reaches {kind} {}, so no run will get there; wire a route into it or delete it",
                    relay.card_name(id)
                ),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_relay_model::{Port, Step, Wire};

    fn relay(kinds: Vec<GateKind>, wires: &[(&str, &str)]) -> Relay {
        let port = |id: &str| {
            vec![Port {
                id: id.into(),
                ..Port::default()
            }]
        };
        Relay {
            steps: ["a", "b"]
                .map(|id| Step {
                    id: id.into(),
                    inputs: port("in"),
                    outputs: port("out"),
                    ..Step::default()
                })
                .into(),
            gates: ["gate", "other"]
                .map(|id| Gate {
                    id: id.into(),
                    kinds: kinds.clone(),
                    ..Gate::default()
                })
                .into(),
            wires: (wires.iter().enumerate())
                .map(|(i, (from, to))| Wire {
                    id: format!("wire_{i}"),
                    from: (*from).into(),
                    to: (*to).into(),
                })
                .collect(),
            ..Relay::default()
        }
    }

    #[test]
    fn several_steps_may_feed_a_gate_that_a_judge_or_you_decide() {
        let gathered = [("a:out", "gate:in"), ("b:out", "gate:in")];
        let user = relay(vec![GateKind::User], &gathered);
        assert!(wire_findings(&user).is_empty());
        assert!(route_gaps(&user, &user.gates[0]).is_empty());
        let code = relay(vec![GateKind::Code], &gathered);
        assert!(route_gaps(&code, &code.gates[0])[0].contains("a check cannot pick"));
        for mixed in [
            [("a:out", "gate:in"), ("a:out", "gate:in")],
            [("a:out", "gate:in"), ("other:pass", "gate:in")],
            [("a:out", "b:in"), ("other:pass", "b:in")],
        ] {
            let findings = wire_findings(&relay(vec![GateKind::User], &mixed));
            assert_eq!(findings.len(), 1, "{mixed:?}");
            assert_eq!(findings[0].code, Code::DuplicateInputProducer);
        }
    }

    /// An Input card, the user gate "Approved?", and the given steps (id,
    /// inputs) and wires.
    fn routed(steps: &[(&str, &[&str])], wires: &[(&str, &str)]) -> Relay {
        let mut text = String::from(
            "[[input_card]]\nid = \"inp\"\n[[gate]]\nid = \"gate\"\ntitle = \"Approved?\"\nkinds = [\"user\"]\n",
        );
        for (id, inputs) in steps {
            text += &format!("[[step]]\nid = \"{id}\"\n[[step.output]]\nid = \"out\"\n");
            for input in *inputs {
                text += &format!("[[step.input]]\nid = \"{input}\"\n");
            }
        }
        for (i, (from, to)) in wires.iter().enumerate() {
            text += &format!("[[wire]]\nid = \"w{i}\"\nfrom = \"{from}\"\nto = \"{to}\"\n");
        }
        toml::from_str(&text).unwrap()
    }

    #[test]
    fn an_input_only_a_downstream_gates_reject_feeds_is_unfed() {
        let join = |reject_into: &str| {
            let mut inputs = vec!["be", "fe"];
            if reject_into == "back" {
                inputs.push("back");
            }
            routed(
                &[("be", &["in"]), ("fe", &["in"]), ("merge", &inputs)],
                &[
                    ("inp:out", "be:in"),
                    ("inp:out", "fe:in"),
                    ("be:out", "merge:be"),
                    ("fe:out", "merge:fe"),
                    ("merge:out", "gate:in"),
                    ("gate:fail", &format!("merge:{reject_into}")),
                ],
            )
        };
        let findings = unfed_input_findings(&join("back"));
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].card_id, "merge");
        let message = &findings[0].message;
        assert!(
            message.contains("\"back\" (back) is fed only by the fail route of \"Approved?\""),
            "{message}"
        );
        assert!(
            message.contains("into an input the step already has (\"be\" or \"fe\")"),
            "{message}"
        );
        // The reject into an input the join already has is the pushback route.
        assert_eq!(unfed_input_findings(&join("be")), vec![]);
        // A fix step only the reject feeds runs after a gate other work reaches.
        let fix_loop = routed(
            &[("work", &["in"]), ("fix", &["in"])],
            &[
                ("inp:out", "work:in"),
                ("work:out", "gate:in"),
                ("gate:fail", "fix:in"),
                ("fix:out", "gate:in"),
            ],
        );
        assert_eq!(unfed_input_findings(&fix_loop), vec![]);
    }
}
