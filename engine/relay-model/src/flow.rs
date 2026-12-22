//! A relay as an ordered sequence (Archon's `flow/flowModel.ts`, ported
//! as it is): each Input card's steps numbered in the order a run meets
//! them, gates inline with their deciders and routes, judges nested under
//! their gate, and loops as references back to earlier steps. The walk
//! goes breadth first along outputs, passes before fails, never enters a
//! judge chain as a step, and numbers a card once, where it is first met.

use crate::{EndOutcome, GateKind, Relay, Wire};
use std::collections::{HashMap, VecDeque};

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Step {
        card_id: String,
        number: Option<usize>,
        title: String,
        /// The route leads back to an earlier step (a loop).
        back: bool,
    },
    /// An End card: this path ends there, `done` or `rejected`.
    End {
        card_id: String,
        title: String,
        outcome: EndOutcome,
    },
    /// A route not wired yet.
    Nowhere,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decider {
    You,
    Judge,
    Code,
}

#[derive(Clone, Debug, PartialEq)]
pub enum FlowStepKind {
    Step {
        next: Vec<Target>,
    },
    Gate {
        deciders: Vec<Decider>,
        /// The judge chain's step ids.
        judges: Vec<String>,
        pass: Vec<Target>,
        fail: Vec<Target>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct FlowStep {
    pub id: String,
    pub number: usize,
    /// Siblings one output dispatches together; they share the number.
    pub parallel: Vec<String>,
    pub kind: FlowStepKind,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    /// The Input card; `None` for the steps no Input card reaches.
    pub input: Option<String>,
    pub start: Vec<Target>,
    pub steps: Vec<FlowStep>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Flow {
    pub sections: Vec<Section>,
    pub numbers: HashMap<String, usize>,
    /// Judge step id to the gate it judges.
    pub judge_of: HashMap<String, String>,
}

fn endpoint(s: &str) -> (&str, &str) {
    s.split_once(':').unwrap_or((s, ""))
}
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum CardKind {
    Input,
    Step,
    Gate,
    End,
}

/// The run-order columns, each top to bottom: Input cards, each numbered
/// step (siblings stacked), Ends, then the cards wired to nothing yet, so one just
/// added moves none of the rest.
pub fn columns(m: &Relay, flow: &Flow) -> Vec<Vec<String>> {
    let wired = |id: &str| {
        m.wires
            .iter()
            .any(|c| endpoint(&c.from).0 == id || endpoint(&c.to).0 == id)
    };
    let mut loose = vec![];
    let mut columns: Vec<Vec<String>> = vec![m.input_cards.iter().map(|c| c.id.clone()).collect()];
    let mut by_number: Vec<(usize, String)> = flow
        .numbers
        .iter()
        .map(|(id, n)| (*n, id.clone()))
        .collect();
    by_number.sort();
    let dropped = dropped_ends(m);
    for (n, id) in by_number {
        if !wired(&id) && !m.ends.iter().any(|e| e.id == id) {
            loose.push(id);
            continue;
        }
        while columns.len() <= n {
            columns.push(vec![]);
        }
        columns[n].push(id.clone());
        for (end, gate) in &dropped {
            if *gate == id {
                columns[n].push(end.clone());
            }
        }
    }
    columns.push(
        m.ends
            .iter()
            .filter(|e| !dropped.contains_key(&e.id))
            .map(|e| e.id.clone())
            .collect(),
    );
    columns.push(loose);
    columns.retain(|c| !c.is_empty());
    columns
}

/// The ends only a gate's fail reaches, each with its gate: they stand
/// under the gate, so the fail drops straight into them.
pub fn dropped_ends(m: &Relay) -> HashMap<String, String> {
    m.ends
        .iter()
        .filter_map(|e| {
            let into: Vec<_> = m
                .wires
                .iter()
                .filter(|c| endpoint(&c.to).0 == e.id)
                .collect();
            match into.as_slice() {
                [c] if endpoint(&c.from).1 == "fail" => {
                    Some((e.id.clone(), endpoint(&c.from).0.to_owned()))
                }
                _ => None,
            }
        })
        .collect()
}

impl Flow {
    pub fn is_back(&self, from: &str, to: &str) -> bool {
        from == to
            || matches!((self.numbers.get(from), self.numbers.get(to)), (Some(a),Some(b)) if b<=a)
    }
}

/// The board without text or identifiers. Wires and positions index the cards
/// in column order.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct BoardShape {
    pub columns: Vec<Vec<CardKind>>,
    pub wires: Vec<ShapeWire>,
    /// Where each card stands (x, y) on a board the user placed by hand,
    /// none for a card its layout misses. Empty for any other board, which
    /// is laid out for the room it is shown in, and from an older node.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub positions: Vec<Option<(i64, i64)>>,
}
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct ShapeWire {
    pub from: usize,
    pub to: usize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fail: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub back: bool,
}

/// Use the same reading order as the canvas. Judges and limits belong
/// to the cards that show them, not separate columns.
pub fn shape(m: &Relay) -> Option<BoardShape> {
    shape_placed(m, None)
}

/// [`shape`], each card where `layout` puts it when that was placed by hand.
pub fn shape_placed(m: &Relay, layout: Option<&crate::Layout>) -> Option<BoardShape> {
    let layout = layout.filter(|l| l.by_hand && l.relay_id == m.id);
    let mut positions = Vec::new();
    let flow = build(m);
    let mut index = HashMap::new();
    let mut kinds = Vec::new();
    for column in columns(m, &flow) {
        let mut cards = Vec::new();
        for id in column {
            let kind = if m.has_input_card(&id) {
                CardKind::Input
            } else if m.gate(&id).is_some() {
                CardKind::Gate
            } else if m.end(&id).is_some() {
                CardKind::End
            } else {
                CardKind::Step
            };
            if let Some(layout) = layout {
                let at = layout.cards.iter().find(|c| c.id == id);
                positions.push(at.map(|c| (c.x, c.y)));
            }
            if index.insert(id, index.len()).is_some() {
                return None;
            }
            cards.push(kind);
        }
        kinds.push(cards);
    }
    if index.is_empty() {
        return None;
    }
    let mut wires = vec![];
    for w in &m.wires {
        let (a, port) = endpoint(&w.from);
        let (b, _) = endpoint(&w.to);
        if flow.judge_of.contains_key(a) || flow.judge_of.contains_key(b) {
            continue;
        }
        wires.push(ShapeWire {
            from: *index.get(a)?,
            to: *index.get(b)?,
            fail: port == "fail",
            back: flow.is_back(a, b),
        });
    }
    Some(BoardShape {
        columns: kinds,
        wires,
        positions,
    })
}

fn card_of(endpoint: &str) -> &str {
    endpoint.split(':').next().unwrap_or("")
}

fn port_of(endpoint: &str) -> &str {
    endpoint.split_once(':').map(|(_, p)| p).unwrap_or("")
}

/// The gate's judge chain: the steps wired from its judge port, each to
/// the next, and back to that port. A chain that leaves the steps, loops
/// or never returns is no chain.
pub fn judge_chain(m: &Relay, gate: &str) -> Vec<String> {
    let socket = format!("{gate}:judge");
    let Some(send) = m.wires.iter().find(|c| c.from == socket) else {
        return vec![];
    };
    let is_step = |id: &str| m.steps.iter().any(|f| f.id == id);
    let mut chain: Vec<String> = vec![];
    let mut current = card_of(&send.to).to_string();
    while !current.is_empty() && !chain.contains(&current) {
        if !is_step(&current) {
            return vec![];
        }
        chain.push(current.clone());
        let out: Vec<&Wire> = m
            .wires
            .iter()
            .filter(|c| card_of(&c.from) == current)
            .collect();
        if out.iter().any(|c| c.to == socket) {
            return chain;
        }
        current = out
            .iter()
            .map(|c| card_of(&c.to))
            .find(|n| is_step(n))
            .unwrap_or("")
            .to_string();
    }
    vec![]
}

pub fn build(m: &Relay) -> Flow {
    let title_of = |id: &str| -> String {
        m.steps
            .iter()
            .find(|f| f.id == id)
            .map(|f| f.title.clone())
            .or_else(|| m.gates.iter().find(|g| g.id == id).map(|g| g.title.clone()))
            .or_else(|| {
                m.input_cards
                    .iter()
                    .find(|c| c.id == id)
                    .map(|c| c.title.clone())
            })
            .unwrap_or_else(|| id.to_string())
    };
    let mut judge_of = HashMap::new();
    for g in &m.gates {
        for j in judge_chain(m, &g.id) {
            judge_of.entry(j).or_insert_with(|| g.id.clone());
        }
    }
    // Work routes: judge sends and returns belong to the gate.
    let work_routes = |id: &str| -> Vec<&Wire> {
        m.wires
            .iter()
            .filter(|c| {
                card_of(&c.from) == id && port_of(&c.from) != "judge" && port_of(&c.to) != "judge"
            })
            .collect()
    };
    let is_step = |id: &str| {
        !judge_of.contains_key(id)
            && (m.steps.iter().any(|f| f.id == id) || m.gates.iter().any(|g| g.id == id))
    };
    // One output dispatches its siblings together; they share a number.
    let mut by_output: Vec<(String, Vec<String>)> = vec![];
    for c in &m.wires {
        if port_of(&c.from) == "judge" || port_of(&c.to) == "judge" || !is_step(card_of(&c.to)) {
            continue;
        }
        let to = card_of(&c.to).to_string();
        match by_output.iter_mut().find(|(f, _)| *f == c.from) {
            Some((_, list)) if !list.contains(&to) => list.push(to),
            Some(_) => {}
            None => by_output.push((c.from.clone(), vec![to])),
        }
    }
    let mut siblings: HashMap<String, Vec<String>> = HashMap::new();
    for (_, list) in by_output.iter().filter(|(_, l)| l.len() > 1) {
        for id in list {
            siblings.insert(id.clone(), list.clone());
        }
    }
    let mut numbers: HashMap<String, usize> = HashMap::new();
    let mut next = 0;
    let mut walk = |starts: Vec<String>, numbers: &mut HashMap<String, usize>| -> Vec<String> {
        let mut reached = vec![];
        let mut queue: VecDeque<String> = starts.into();
        while let Some(id) = queue.pop_front() {
            if numbers.contains_key(&id) || !is_step(&id) {
                continue;
            }
            let shared = siblings
                .get(&id)
                .and_then(|s| s.iter().find_map(|x| numbers.get(x).copied()));
            let n = shared.unwrap_or_else(|| {
                next += 1;
                next
            });
            numbers.insert(id.clone(), n);
            reached.push(id.clone());
            let routes = work_routes(&id);
            let onward = routes
                .iter()
                .filter(|r| port_of(&r.from) != "fail")
                .chain(routes.iter().filter(|r| port_of(&r.from) == "fail"));
            for r in onward {
                queue.push_back(card_of(&r.to).to_string());
            }
        }
        reached
    };
    let mut order: Vec<Vec<String>> = vec![];
    for card in &m.input_cards {
        let starts = work_routes(&card.id)
            .iter()
            .map(|r| card_of(&r.to).to_string())
            .collect();
        order.push(walk(starts, &mut numbers));
    }
    let unreached: Vec<String> = m
        .steps
        .iter()
        .map(|f| f.id.clone())
        .chain(m.gates.iter().map(|g| g.id.clone()))
        .filter(|id| is_step(id) && !numbers.contains_key(id))
        .collect();
    let rest = walk(unreached, &mut numbers);
    let targets = |from: usize, routes: Vec<&Wire>| -> Vec<Target> {
        routes
            .into_iter()
            .map(|r| {
                let card = card_of(&r.to).to_string();
                if let Some(end) = m.ends.iter().find(|e| e.id == card) {
                    return Target::End {
                        card_id: card,
                        title: end.title.clone(),
                        outcome: end.outcome,
                    };
                }
                let number = numbers.get(&card).copied();
                Target::Step {
                    title: title_of(&card),
                    back: number.is_some_and(|n| n <= from),
                    card_id: card,
                    number,
                }
            })
            .collect()
    };
    let or_nowhere = |t: Vec<Target>| {
        if t.is_empty() {
            vec![Target::Nowhere]
        } else {
            t
        }
    };
    let step_of = |id: &String| -> FlowStep {
        let number = numbers[id];
        let routes = work_routes(id);
        let kind = match m.gates.iter().find(|g| &g.id == id) {
            Some(g) => {
                let on = |port: &str| {
                    or_nowhere(targets(
                        number,
                        routes
                            .iter()
                            .filter(|r| port_of(&r.from) == port)
                            .copied()
                            .collect(),
                    ))
                };
                FlowStepKind::Gate {
                    deciders: [
                        (GateKind::User, Decider::You),
                        (GateKind::Judge, Decider::Judge),
                        (GateKind::Code, Decider::Code),
                    ]
                    .into_iter()
                    .filter(|(k, _)| g.kinds.contains(k))
                    .map(|(_, d)| d)
                    .collect(),
                    judges: judge_chain(m, id),
                    pass: on("pass"),
                    fail: on("fail"),
                }
            }
            None => FlowStepKind::Step {
                next: or_nowhere(targets(number, routes)),
            },
        };
        FlowStep {
            id: id.clone(),
            number,
            parallel: siblings.get(id).cloned().unwrap_or_default(),
            kind,
        }
    };
    let mut sections: Vec<Section> = m
        .input_cards
        .iter()
        .zip(&order)
        .map(|(card, ids)| Section {
            input: Some(card.id.clone()),
            start: targets(0, work_routes(&card.id)),
            steps: ids.iter().map(step_of).collect(),
        })
        .collect();
    if !rest.is_empty() {
        sections.push(Section {
            input: None,
            start: vec![],
            steps: rest.iter().map(step_of).collect(),
        });
    }
    Flow {
        sections,
        numbers,
        judge_of,
    }
}

#[cfg(test)]
mod shape_tests {
    use super::*;
    use crate::{End, Gate, InputCard, Limit, Step};

    #[test]
    fn shape_follows_the_boards_columns_fail_drops_and_loops() {
        use CardKind as K;
        let step = |id: &str| Step {
            id: id.into(),
            ..Default::default()
        };
        let wire = |from: &str, to: &str| Wire {
            from: from.into(),
            to: to.into(),
            ..Default::default()
        };
        let mut m = Relay {
            input_cards: vec![InputCard {
                id: "start".into(),
                ..Default::default()
            }],
            steps: vec![step("a"), step("b"), step("loose")],
            gates: vec![Gate {
                id: "check".into(),
                ..Default::default()
            }],
            ends: vec![End {
                id: "stop".into(),
                ..Default::default()
            }],
            limits: vec![Limit::default()],
            wires: vec![
                wire("start:out", "a:in"),
                wire("start:out", "b:in"),
                wire("b:out", "check:in"),
                wire("check:fail", "stop:in"),
            ],
            ..Default::default()
        };
        let ids = columns(&m, &build(&m));
        assert_eq!(
            ids,
            vec![
                vec!["start"],
                vec!["a", "b"],
                vec!["check", "stop"],
                vec!["loose"]
            ]
        );
        let small = shape(&m).unwrap();
        assert_eq!(
            small.columns,
            vec![
                vec![K::Input],
                vec![K::Step, K::Step],
                vec![K::Gate, K::End],
                vec![K::Step]
            ]
        );
        assert_eq!(
            small.wires[3],
            ShapeWire {
                from: 3,
                to: 4,
                fail: true,
                back: false
            }
        );
        m.wires[3].to = "a:in".into();
        assert_eq!(
            shape(&m).unwrap().wires[3],
            ShapeWire {
                from: 3,
                to: 1,
                fail: true,
                back: true
            }
        );
        m.wires[3].to = "missing:in".into();
        assert!(shape(&m).is_none());
        assert!(shape(&Relay::default()).is_none());
    }
}
