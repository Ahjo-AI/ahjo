//! The user's comments beside the intent, graph and next commands.

use std::collections::BTreeSet;

use ahjo_relays_contract::{
    Comments, Finding, ON_RELAY, Relay, Seat, Step, anchor_card,
    commands::{
        HandoverComment, HandoverEnd, HandoverInput, HandoverJudge, HandoverLimit, HandoverReply,
        HandoverSeat, HandoverStep, HandoverStepDetail, HandoverWire, HandoverWorker,
        RelayHandover, RemovedComment,
    },
    flow::{self, Decider, FlowStepKind, Target},
};

use crate::commands::shell_word;

pub fn handover(
    node: String,
    relay: &Relay,
    agents: &ahjo_relay_engine::SavedAgentStore,
    comments: &Comments,
    errors: &[Finding],
    warnings: &[Finding],
) -> RelayHandover {
    let flow = flow::build(relay);
    let slug = shell_word(&relay.slug);
    let changed = (!relay.updated_at.is_empty())
        .then(|| format!("{} by {}", minute(&relay.updated_at), relay.updated_by));
    let mut placed = BTreeSet::from([ON_RELAY]);
    let anchors: BTreeSet<String> = relay.anchors().into_iter().collect();

    let input = relay
        .input_cards
        .iter()
        .map(|card| {
            placed.insert(card.id.as_str());
            let asks: Vec<_> = card
                .inputs
                .iter()
                .map(|value| {
                    let mut words = format!("{} ({}", value.name, value.kind.effective());
                    words.push_str(if value.required { ")" } else { ", optional)" });
                    if !value.description.is_empty() {
                        words.push_str(&format!(": {}", value.description));
                    }
                    words
                })
                .collect();
            let gives: Vec<_> = card
                .outputs
                .iter()
                .map(|value| {
                    let from = value
                        .from
                        .split_once(':')
                        .map(|(step, _)| format!(" from {}", relay.card_name(step)))
                        .unwrap_or_else(|| " (not wired)".into());
                    format!("{}{from}", value.name)
                })
                .collect();
            let starts = flow
                .sections
                .iter()
                .find(|section| section.input.as_deref() == Some(card.id.as_str()))
                .map(|section| targets(&section.start))
                .unwrap_or_default();
            HandoverInput {
                id: card.id.clone(),
                title: card.title.clone(),
                next: or_nothing(starts),
                asks: if asks.is_empty() {
                    "brief (text)".into()
                } else {
                    asks.join("; ")
                },
                gives: (!gives.is_empty()).then(|| gives.join("; ")),
                goal: card.goal.trim().into(),
                comments: on(comments, &anchors, &card.id),
            }
        })
        .collect();

    let mut steps = Vec::new();
    for section in &flow.sections {
        for step in &section.steps {
            placed.insert(step.id.as_str());
            let detail = match &step.kind {
                FlowStepKind::Step { next } => {
                    let Some(work_step) = relay.step(&step.id) else {
                        continue;
                    };
                    let alongside = (step.parallel.len() > 1).then(|| {
                        step.parallel
                            .iter()
                            .filter(|other| **other != step.id)
                            .map(|other| relay.card_name(other))
                            .collect::<Vec<_>>()
                            .join(", ")
                    });
                    HandoverStepDetail::Step {
                        worker: worker(relay, work_step, agents, true),
                        next: Some(or_nothing(targets(next))),
                        alongside,
                    }
                }
                FlowStepKind::Gate {
                    deciders,
                    judges,
                    pass,
                    fail,
                } => {
                    let Some(gate) = relay.gate(&step.id) else {
                        continue;
                    };
                    let by: Vec<_> = deciders
                        .iter()
                        .map(|decider| match decider {
                            Decider::You => "the user",
                            Decider::Judge => "a judge",
                            Decider::Code => "a code check",
                        })
                        .collect();
                    let judges = judges
                        .iter()
                        .filter_map(|judge| {
                            let step = relay.step(judge)?;
                            placed.insert(judge.as_str());
                            Some(HandoverJudge {
                                id: judge.clone(),
                                worker: worker(relay, step, agents, true),
                                comments: on(comments, &anchors, judge),
                            })
                        })
                        .collect();
                    HandoverStepDetail::Gate {
                        gate: gate.title.clone(),
                        decided: if by.is_empty() {
                            "by nobody yet".into()
                        } else {
                            format!("by {}", by.join(" then "))
                        },
                        pass: or_nothing(targets(pass)),
                        fail: or_nothing(targets(fail)),
                        check: (!gate.check.is_empty())
                            .then(|| format!("{} {}", gate.check, gate.check_value)),
                        checks: gate.criterion.trim().into(),
                        judges,
                    }
                }
            };
            steps.push(HandoverStep {
                n: Some(step.number),
                id: step.id.clone(),
                unreached: section.input.is_none(),
                detail,
                comments: on(comments, &anchors, &step.id),
            });
        }
    }
    // A step no wire reaches and no gate judges.
    for step in &relay.steps {
        if placed.insert(step.id.as_str()) {
            steps.push(HandoverStep {
                n: None,
                id: step.id.clone(),
                unreached: true,
                detail: HandoverStepDetail::Step {
                    worker: worker(relay, step, agents, false),
                    next: None,
                    alongside: None,
                },
                comments: on(comments, &anchors, &step.id),
            });
        }
    }

    let limits = relay
        .limits
        .iter()
        .map(|limit| {
            placed.insert(limit.id.as_str());
            let mut caps = Vec::new();
            if let Some(n) = limit.attempts {
                caps.push(format!("{n} attempts"));
            }
            if let Some(n) = limit.seconds {
                caps.push(format!("{n}s"));
            }
            if let Some(n) = limit.tokens {
                caps.push(format!("{n} tokens"));
            }
            HandoverLimit {
                id: limit.id.clone(),
                on: if relay.has_input_card(&limit.scope) {
                    "the whole relay".into()
                } else {
                    step_words(&flow, relay, &limit.scope)
                },
                caps: if caps.is_empty() {
                    "nothing yet".into()
                } else {
                    caps.join(", ")
                },
                then: match limit.when_spent.as_str() {
                    "best" => "the best attempt goes on",
                    // Only an older limit waits (AH160); unset means fail.
                    "stop" => "the run waits for the user",
                    _ => "the run fails",
                }
                .into(),
                comments: on(comments, &anchors, &limit.id),
            }
        })
        .collect();
    let ends = relay
        .ends
        .iter()
        .map(|end| {
            placed.insert(end.id.as_str());
            HandoverEnd {
                id: end.id.clone(),
                end: end.title.clone(),
                outcome: end.outcome.as_str().to_owned(),
                comments: on(comments, &anchors, &end.id),
            }
        })
        .collect();
    let wires = relay
        .wires
        .iter()
        .filter(|wire| comments.on(&wire.id).next().is_some())
        .map(|wire| {
            placed.insert(wire.id.as_str());
            HandoverWire {
                id: wire.id.clone(),
                wire: format!(
                    "{} -> {}",
                    endpoint(relay, &wire.from),
                    endpoint(relay, &wire.to)
                ),
                comments: on(comments, &anchors, &wire.id),
            }
        })
        .collect();
    // Comments left on something since removed, in the order they were
    // written.
    let removed = (comments.comments.iter())
        .filter(|comment| {
            !placed.contains(anchor_card(&comment.on)) || !anchors.contains(&comment.on)
        })
        .map(|comment| RemovedComment {
            on: comment.on.clone(),
            comment: shown(comment),
        })
        .collect();

    RelayHandover {
        relay: relay.slug.clone(),
        title: relay.title.clone(),
        rev: relay.rev,
        changed,
        open_comments: comments.open(),
        about: on(comments, &anchors, ON_RELAY),
        input,
        steps,
        limits,
        ends,
        wires,
        removed,
        runs: if errors.is_empty() { "yes" } else { "not yet" }.into(),
        problems: errors
            .iter()
            .map(|f| format!("error: {}", f.message))
            .chain(warnings.iter().map(|f| format!("warning: {}", f.message)))
            .collect(),
        next: next(&slug, comments.open()),
        node,
    }
}

/// The commands that carry on from a hand-over: the authoring round trip,
/// then answering the comments when any is open, and leaving an annotation.
fn next(slug: &str, open_comments: usize) -> Vec<String> {
    let mut next = vec![
        format!("ahjo relay export {slug} > {slug}.relay.toml"),
        format!("ahjo relay apply {slug}.relay.toml --dry-run"),
    ];
    if open_comments > 0 {
        next.push(format!(
            "ahjo relay reply {slug} <comment-id> --text '<answer or question>' --author <your-name>"
        ));
        next.push(format!(
            "ahjo relay resolve {slug} <comment-id> --text '<what you did about it>' --author <your-name>"
        ));
    }
    next.push(format!(
        "ahjo relay annotate {slug} --on <id-or-title> --text '<what you want the user to see>' --author <your-name>"
    ));
    next
}

/// The comments on a card, its seats and its ports, oldest first.
fn on(comments: &Comments, anchors: &BTreeSet<String>, card: &str) -> Vec<HandoverComment> {
    (comments.comments.iter())
        .filter(|comment| anchor_card(&comment.on) == card && anchors.contains(&comment.on))
        .map(shown)
        .collect()
}

fn shown(comment: &ahjo_relays_contract::Comment) -> HandoverComment {
    HandoverComment {
        id: comment.id.clone(),
        kind: comment.kind,
        part: (comment.on.split_once(':'))
            .map(|(_, part)| part.to_owned())
            .unwrap_or_default(),
        open: comment.open(),
        replies: (comment.replies.iter())
            .map(|reply| HandoverReply {
                id: reply.id.clone(),
                author: reply.author.clone(),
                at: minute(&reply.created_at),
                resolves: reply.resolves,
                text: reply.text.trim().into(),
            })
            .collect(),
    }
}

/// `2026-11-18T14:15:22.51Z` as `2026-11-18 14:15`.
fn minute(at: &str) -> String {
    at.chars().take(16).collect::<String>().replace('T', " ")
}

fn worker(
    relay: &Relay,
    step: &Step,
    agents: &ahjo_relay_engine::SavedAgentStore,
    include_brief: bool,
) -> HandoverWorker {
    HandoverWorker {
        step: step.title.clone(),
        who: if step.is_command() {
            format!("no seat, it runs: {}", step.command.trim())
        } else {
            who(&step.seats, agents)
        },
        seats: step
            .seats
            .iter()
            .map(|seat| {
                let agent = agents.read(&seat.agent).ok();
                let settings = seat.settings(agent.as_ref());
                HandoverSeat {
                    id: seat.id.clone(),
                    agent: seat.agent.clone(),
                    harness: settings.harness,
                    model: settings.model,
                    effort: settings.effort,
                    session: ahjo_relay_engine::seat_session_name(
                        &relay.session_prefix(),
                        step,
                        seat,
                        "<run>",
                    ),
                }
            })
            .collect(),
        brief: include_brief.then(|| {
            step.brief
                .as_ref()
                .map_or("", |brief| brief.goal.trim())
                .into()
        }),
    }
}

/// Who works a step, seat by seat: `maker: claude-code haiku low as builder`.
fn who(seats: &[Seat], agents: &ahjo_relay_engine::SavedAgentStore) -> String {
    if seats.is_empty() {
        return "nobody".into();
    }
    seats
        .iter()
        .map(|seat| {
            if !seat.staffed() {
                return format!("{}: not staffed", seat.name());
            }
            let agent = agents.read(&seat.agent).ok();
            let settings = seat.settings(agent.as_ref());
            let mut words = vec![format!("{}:", seat.name())];
            if !seat.agent.is_empty() {
                words.push(
                    agent
                        .as_ref()
                        .map_or(seat.agent.clone(), |agent| agent.name.clone()),
                );
            }
            for part in [
                settings.harness.as_str(),
                settings.model.as_str(),
                settings.effort.as_str(),
            ] {
                if !part.is_empty() {
                    words.push(part.to_owned());
                }
            }
            if seat.lead {
                words.push("(lead)".into());
            }
            words.join(" ")
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn targets(list: &[Target]) -> Vec<String> {
    list.iter()
        .map(|target| match target {
            Target::Step {
                number,
                title,
                back,
                ..
            } => {
                let at = number.map(|n| format!("{n} ")).unwrap_or_default();
                if *back {
                    format!("back to {at}{title}")
                } else {
                    format!("{at}{title}")
                }
            }
            Target::End { outcome, .. } => format!("end ({outcome})"),
            Target::Nowhere => "nothing yet".into(),
        })
        .collect()
}

fn or_nothing(words: Vec<String>) -> String {
    if words.is_empty() {
        "nothing yet".into()
    } else {
        words.join(", ")
    }
}

/// A step as the user numbers it: `3 Draft`.
fn step_words(flow: &flow::Flow, relay: &Relay, id: &str) -> String {
    match flow.numbers.get(id) {
        Some(n) => format!("{n} {}", relay.card_name(id)),
        None => relay.card_name(id).to_owned(),
    }
}

/// `node:port` as a reader names it: the node, and the port where it
/// matters (a gate's verdict).
fn endpoint(relay: &Relay, endpoint: &str) -> String {
    let (node, port) = endpoint.split_once(':').unwrap_or((endpoint, ""));
    let name = relay.card_name(node);
    match port {
        "pass" | "fail" | "judge" => format!("{name}:{port}"),
        _ => name.to_owned(),
    }
}
