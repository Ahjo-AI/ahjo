//! A card's panel on a run's board: what the card did in this run, and
//! what the plan says it does, to read. The plan is changed on the
//! relay's own board; the run only takes the user's answers.
use super::*;
use crate::store::run_state::project;
use ahjo_app_kit::theme::Theme;
use ahjo_relays_contract::{EndOutcome, GateKind};

impl RelaysPage {
    /// Opens card `id`'s read-only panel on the run's board.
    pub(super) fn open_run_card(&mut self, id: &str, cx: &mut Context<Self>) {
        self.editor = None;
        self.canvas.wire = None;
        self.run.inspect = Some(id.to_owned());
        self.is_card_chosen = true;
        // A step's panel shows its attempts and follows its live seats.
        if self
            .state
            .relay
            .as_ref()
            .is_some_and(|m| m.steps.iter().any(|s| s.id == id))
        {
            self.attempts(cx);
        }
        self.follow_seats(true, cx);
        cx.notify();
    }

    /// The open card's head in the run shown: its name (the panel's Close
    /// beside it).
    pub(super) fn run_card_head(
        &self,
        id: &str,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let t = theme(cx).clone();
        let relay = self.state.relay.as_ref()?;
        Some(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .items_center()
                .child(ahjo_app_kit::widgets::pane::title(
                    &t,
                    relay.card_name(id).to_owned(),
                ))
                .into_any_element(),
        )
    }

    /// The open card's panel in the run shown: what it did and what it is.
    pub(super) fn run_card_column(
        &self,
        id: &str,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let t = theme(cx).clone();
        let relay = self.state.relay.as_ref()?;
        let body = pane::scroll("run-card-panel")
            .track_scroll(&self.run.columns.scroll)
            .flex_1()
            .p(px(PAD))
            .gap(px(TAB_GAP));
        let body = if relay.steps.iter().any(|s| s.id == id) {
            body.children(self.step_run_part(&t, id, cx))
        } else {
            body.child(self.run_facts(&t, id, false, cx)?)
        };
        let selector = format!("run-card-{id}");
        Some(
            div()
                .debug_selector(move || selector)
                .size_full()
                .flex()
                .flex_col()
                .child(body)
                .into_any_element(),
        )
    }

    /// What a gate, an end or the run's start card is, and did in the run
    /// shown: few enough lines to read in its details card as in its
    /// panel (whose gate answers are the card's acts there). None for a
    /// step, or a card not on the relay.
    pub(super) fn run_facts(
        &self,
        t: &Theme,
        id: &str,
        in_card: bool,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let relay = self.state.relay.as_ref()?;
        let run = self.selected_run()?;
        let fact = |label: &'static str, words: String| fact(t, label, words);
        let mut body = div().flex().flex_col().gap(px(TAB_GAP));
        if let Some(gate) = relay.gate(id) {
            body = body.children(self.gate_run_part(t, id, in_card, cx));
            if !gate.criterion.trim().is_empty() {
                body = body.child(fact("Lets through when", gate.criterion.clone()));
            }
            let who = gate
                .kinds
                .iter()
                .map(|kind| match kind {
                    GateKind::Code => "A check",
                    GateKind::Judge => "A judge",
                    GateKind::User => "You",
                })
                .collect::<Vec<_>>()
                .join(", ");
            body = body.child(fact("Who decides", who));
            let fails = match canvas::back_loop(relay, id) {
                Some((target, limit)) => {
                    let tries = limit
                        .and_then(|l| l.attempts.map(|r| (r, l.when_spent)))
                        .map(|(r, spent)| {
                            let then = match spent {
                                ahjo_relays_contract::WhenSpent::Best => "the best goes on",
                                ahjo_relays_contract::WhenSpent::Stop => "it waits for you",
                                _ => "the run fails",
                            };
                            format!(", up to {r} attempts; then {then}")
                        })
                        .unwrap_or_else(|| ", until it passes".into());
                    format!("Goes back to {}{tries}", relay.card_name(&target))
                }
                None => match relay.wires.iter().find(|c| c.from == format!("{id}:fail")) {
                    Some(c) => format!(
                        "The run ends: {}",
                        relay.card_name(c.to.split(':').next().unwrap_or(&c.to))
                    ),
                    None => "Nothing is wired to its fail exit.".into(),
                },
            };
            body = body.child(fact("When it fails", fails));
        } else if let Some(end) = relay.end(id) {
            let reached = project(&run.events).states.contains_key(id);
            body = body
                .child(fact(
                    "A run that ends here is",
                    match end.outcome {
                        EndOutcome::Rejected => "Rejected",
                        EndOutcome::Desk => "Posted to Desk",
                        _ => "Done",
                    }
                    .into(),
                ))
                .child(fact(
                    "This run",
                    if reached {
                        "Ended here"
                    } else {
                        "Has not ended here"
                    }
                    .into(),
                ));
        } else if relay.input_cards.iter().any(|c| c.id == id) {
            if run.input_card_id == id {
                body = body.child(kit::label(t, "This run was given"));
                for input in &run.inputs {
                    body = body.child(fact_line(t, &input.name, &input.value));
                }
                if run.inputs.is_empty() {
                    body = body.child(div().text_color(t.text2).child("Nothing."));
                }
            } else {
                body = body.child(
                    div()
                        .text_color(t.text2)
                        .child("This run started elsewhere."),
                );
            }
        } else {
            return None;
        }
        Some(body)
    }
}

/// One thing a card is, under its label.
fn fact(t: &Theme, label: &'static str, words: String) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(EDGE))
        .child(kit::label(t, label))
        .child({
            let selector = format!("run-fact: {words}");
            div().debug_selector(move || selector).child(words)
        })
}

/// One value a run was given: its name over what it held.
fn fact_line(t: &Theme, name: &str, value: &str) -> Div {
    let selector = format!("run-given-{name}: {value}");
    div()
        .flex()
        .flex_col()
        .debug_selector(move || selector)
        .child(div().text_color(t.text2).child(name.to_owned()))
        .child(div().child(value.to_owned()))
}
