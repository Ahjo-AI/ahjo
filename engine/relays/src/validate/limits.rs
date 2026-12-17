//! Limit cards: each covers one step or the Input card, no target has two,
//! each knob it sets is a positive whole number, and a card that picks the
//! best attempt when spent has a gate to pick with.

use std::collections::HashMap;

use crate::graph;
use crate::limits::duration_words;
use ahjo_relay_model::{Code, Finding, Limit, Relay, WhenSpent};

const DEFAULT_TITLE: &str = "Limit";

/// The errors, then the warnings.
pub fn findings(relay: &Relay) -> (Vec<Finding>, Vec<Finding>) {
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let mut covered: HashMap<&str, &str> = HashMap::new();
    for limit in &relay.limits {
        let name = card_name(relay, &limit.id);
        let mut add =
            |message: String| errors.push(Finding::new(Code::InvalidLimit, &limit.id, message));
        let target = limit.scope.as_str();
        if target.trim().is_empty() {
            add(format!(
                "{name} is wired to nothing: wire it to a step, or to the Input card for the whole relay"
            ));
        } else if !covers_step_or_input_card(relay, target) {
            add(format!(
                "{name} covers {target}, which is not a step or the Input card: wire it to a step, or to the Input card for the whole relay"
            ));
        } else if let Some(first) = covered.get(target) {
            add(format!(
                "{} has two Limit cards, {} and {}: keep one",
                relay.card_name(target),
                relay.card_name(first),
                relay.card_name(&limit.id)
            ));
        } else {
            covered.insert(target, &limit.id);
        }
        for (key, value, what) in [
            (
                "attempts",
                limit.attempts,
                "attempts must be a positive whole number",
            ),
            (
                "seconds",
                limit.seconds,
                "time must be a positive whole number of seconds",
            ),
        ] {
            if let Some(value) = value.filter(|value| *value <= 0) {
                add(format!("{name} holds {key} = {value}: {what}"));
            }
        }
        match (limit.warn_seconds, limit.seconds) {
            (None, _) => {}
            (Some(warn), _) if warn <= 0 => add(format!(
                "{name} holds warn_seconds = {warn}: the warning must be a positive whole number of seconds"
            )),
            (Some(warn), None) => add(format!(
                "{name} warns with {} left but sets no time: give it time, or clear the warning",
                duration_words(warn)
            )),
            (Some(warn), Some(seconds)) if seconds > 0 && warn >= seconds => add(format!(
                "{name} warns with {} left of {}, before any issue: warn with less time left",
                duration_words(warn),
                duration_words(seconds)
            )),
            _ => {}
        }
        if let Some(tokens) = limit.tokens.filter(|tokens| *tokens <= 0) {
            add(format!(
                "{name} holds tokens = {tokens}: tokens must be a positive whole number"
            ));
        }
        if let Some(problem) = when_spent_problem(relay, limit, &name) {
            add(problem);
        }
        if limit.attempts.is_none() && limit.seconds.is_none() && limit.tokens.is_none() {
            warnings.push(Finding::new(
                Code::EmptyLimit,
                &limit.id,
                format!("{name} sets no limit: give it attempts, time or tokens, or delete it"),
            ));
        }
    }
    (errors, warnings)
}

fn covers_step_or_input_card(relay: &Relay, target: &str) -> bool {
    relay.step(target).is_some() || relay.has_input_card(target)
}

/// "Limit Beads cap", without repeating a default-titled card's kind.
fn card_name(relay: &Relay, id: &str) -> String {
    match relay.card_name(id) {
        DEFAULT_TITLE => DEFAULT_TITLE.to_owned(),
        name => format!("Limit {name}"),
    }
}

/// Why a card cannot do what its when_spent asks: best needs a step whose
/// selecting gate a judge or the user decides, so someone can pick.
fn when_spent_problem(relay: &Relay, limit: &Limit, name: &str) -> Option<String> {
    if limit.when_spent != WhenSpent::Best {
        return None;
    }
    if relay.has_input_card(&limit.scope) {
        return Some(format!(
            "{name} picks the best attempt when spent, but it covers the whole relay: only a step's card can pick; set it to fail"
        ));
    }
    relay.step(&limit.scope)?;
    let problem = graph::selecting_gate(relay, &limit.scope).err()?;
    Some(format!(
        "{name} picks the best attempt of {} when spent, but {problem}",
        relay.card_name(&limit.scope)
    ))
}
