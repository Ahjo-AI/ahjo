//! A card on a run's board opens its details beside it (AH84 Q6 B): how
//! it stands, who does it and what it gave, each output a link that opens
//! beside the board through Files. A gate, an end or the run's start is
//! read whole in its card. A step's long reading (what came in, the brief
//! as sent, its attempts) stays in the panel, through Open.

use super::*;
use crate::store::attempts as words;
use crate::store::board_links::{Opens, Row};
use crate::store::run_state;
use crate::store::seats;
use ahjo_app_kit::popup::CardAct;
use ahjo_app_kit::theme::Theme;
use ahjo_relays_contract::Relay;
use gpui::{AnyElement, SharedString};

/// The card's width: a glance, narrower than the panel.
const CARD_W: f32 = 340.;

impl RelaysPage {
    /// Opens card `id`'s details beside `spot`, one card at a time.
    pub(super) fn open_run_details(
        &mut self,
        id: &str,
        spot: Spot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((old, _)) = self.details.take() {
            self.host.close_popup(old, cx);
        }
        // A step's links read the attempt shown from what the run made.
        if self
            .run_relay()
            .is_some_and(|m| m.steps.iter().any(|s| s.id == id))
            && self.run.attempts_at.is_none()
        {
            self.attempts(cx);
        }
        self.details_opened += 1;
        let opened = self.details_opened;
        let view = popup::drawn(&cx.entity(), |p: &mut Self, _, cx| p.run_details(cx), cx);
        let closed = cx.entity().downgrade();
        let popup = self.host.popup(
            Popup::beside(spot, view)
                .focus(self.details_focus.clone())
                .on_dismiss(move |_, cx| {
                    let _ = closed.update(cx, |p, cx| {
                        if p.details_opened == opened {
                            p.details = None;
                        }
                        cx.notify();
                    });
                }),
            cx,
        );
        self.details = popup.map(|popup| (popup, id.to_owned()));
        window.focus(&self.details_focus, cx);
        cx.notify();
    }

    /// Closes the details card, if one is open.
    pub(super) fn close_run_details(&mut self, cx: &mut Context<Self>) {
        if let Some((popup, _)) = self.details.take() {
            self.host.close_popup(popup, cx);
        }
    }

    /// The open details card's content. Once its card is gone from the
    /// run shown it closes rather than stand empty.
    fn run_details(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let drawn = self.details_content(cx);
        if drawn.is_none() && self.details.is_some() {
            let page = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = page.update(cx, |p, cx| p.close_run_details(cx));
            });
        }
        drawn
    }

    fn details_content(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = self.details.as_ref()?.1.clone();
        let t = theme(cx).clone();
        let relay = self.run_relay()?.clone();
        let run = self.selected_run()?;
        let state = run_state::project(&run.events).states.get(&id).copied();
        let asks_you = run.waiting_gates.iter().any(|w| w.gate_id == id);
        let word = run_view::state_word(state, asks_you);
        let head = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(size::HEAD_GAP))
            .child(
                div()
                    .debug_selector({
                        let s = format!("run-details-title-{id}");
                        move || s
                    })
                    .min_w_0()
                    .truncate()
                    .font_weight(gpui::FontWeight::BOLD)
                    .child(relay.card_name(&id).to_owned()),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(run_view::state_colour(&t, state, word))
                    .child(word),
            );
        let (body, acts) = if relay.steps.iter().any(|s| s.id == id) {
            let open = cx.entity().downgrade();
            let step = id.clone();
            let act = CardAct::new("run-details-open", "Open", move |_, cx| {
                let _ = open.update(cx, |p, cx| {
                    p.close_run_details(cx);
                    p.open_run_card(&step, cx);
                });
            })
            .key('o')
            .verb();
            (self.step_details(&t, &relay, &id, cx), vec![act])
        } else {
            (self.run_facts(&t, &id, true, cx)?, self.gate_acts(&id, cx))
        };
        // What the user's answer met, while the card is open: the page
        // behind says it too, hidden by the card.
        let body = div()
            .flex()
            .flex_col()
            .gap(px(TAB_GAP))
            .children(self.run.error.clone().map(|error| {
                div()
                    .debug_selector(|| "run-details-error".into())
                    .text_color(t.error)
                    .child(ahjo_app_kit::widgets::select::label(
                        "run-details-error",
                        error,
                    ))
            }))
            .child(body);
        Some(
            popup::card(
                &t,
                "run-details",
                &self.details_focus,
                head,
                body,
                None,
                acts,
            )
            .debug_selector(|| "run-details".into())
            .w(px(CARD_W))
            .text_color(t.text)
            .into_any_element(),
        )
    }

    /// A gate's answers, as the card's acts: each with the first letter
    /// of its words the other left free, dim while an answer is out.
    fn gate_acts(&self, gate: &str, cx: &mut Context<Self>) -> Vec<CardAct> {
        let Some((seq, answers)) = self.gate_answers(gate) else {
            return vec![];
        };
        let mut taken = vec![];
        let mut acts = vec![];
        for (word, verdict) in answers {
            let key = word
                .chars()
                .filter(|c| c.is_ascii_alphabetic())
                .map(|c| c.to_ascii_lowercase())
                .find(|c| !taken.contains(c));
            let page = cx.entity().downgrade();
            let id = gate.to_owned();
            let mut act =
                CardAct::new(format!("run-details-gate-{verdict}"), word, move |_, cx| {
                    let _ = page.update(cx, |p, cx| p.verdict(&id, seq, verdict, cx));
                })
                .waiting(self.run.busy);
            if let Some(k) = key {
                taken.push(k);
                act = act.key(k);
            }
            if verdict == "pass" {
                act = act.verb();
            }
            acts.push(act);
        }
        acts
    }

    /// A step at a glance: who does it and how each stands, the attempt
    /// shown and how it went, and what went in and came out of it.
    fn step_details(&self, t: &Theme, relay: &Relay, id: &str, cx: &mut Context<Self>) -> Div {
        let mut body = div().flex().flex_col().gap(px(TAB_GAP));
        let Some(step) = relay.steps.iter().find(|s| s.id == id) else {
            return body;
        };
        let in_run = self.selected_run().map(seats::seats).unwrap_or_default();
        for seat in &step.seats {
            let sat = in_run
                .iter()
                .rev()
                .find(|s| s.step == id && s.seat == seat.id);
            // A seat the run kept no session of is named alone: a step
            // that is done may have run it all the same.
            let how = match sat.map(|s| s.state) {
                None => String::new(),
                Some(seats::State::Live) => ": session open".into(),
                Some(seats::State::Ended) => ": session closed".into(),
                Some(seats::State::Unavailable) => ": session gone".into(),
            };
            body = body.child(
                div()
                    .debug_selector({
                        let s = format!("run-details-seat-{}", seat.id);
                        move || s
                    })
                    .child(format!("{}{how}", self.seat_name(seat))),
            );
        }
        let Some(attempt) = self.board_attempt(id) else {
            return body.child(div().text_color(t.text2).child("Not reached yet."));
        };
        let outcome = words::outcome(attempt, &self.deciding());
        let tried = self
            .step_attempts(id)
            .map(|s| s.attempts.len())
            .unwrap_or(1);
        body = body.child(
            div()
                .text_color(attempts_grid::tone(outcome, t))
                .child(format!(
                    "Attempt {} of {tried}: {}",
                    attempt.attempt,
                    words::outcome_word(outcome)
                )),
        );
        for (i, row) in self.board_rows(relay, attempt, id).iter().enumerate() {
            let shown = match row {
                Row::Words(shown) | Row::Pictures(shown) => shown,
            };
            let mut line = div().flex().flex_wrap().gap_x(px(size::HEAD_GAP));
            for (j, link) in shown.iter().enumerate() {
                let selector = format!("run-details-link-{i}-{j}");
                let opens = link.opens.clone();
                let tip = match &link.opens {
                    Opens::Path(path) => path.clone(),
                    Opens::Text(title, _) => title.clone(),
                };
                line = line.child(
                    kit::link(
                        t,
                        SharedString::from(selector.clone()),
                        link.words.clone(),
                        t.accent,
                    )
                    .debug_selector(move || selector.clone())
                    .min_w_0()
                    .truncate()
                    .tooltip(kit::tip(tip))
                    .on_click(cx.listener(move |p, _, _, cx| {
                        p.close_run_details(cx);
                        p.open_link(&opens, cx);
                    })),
                );
            }
            body = body.child(line);
        }
        body
    }
}
