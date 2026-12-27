//! A run's board reads back what each step took and gave (desk AH56 Q5,
//! AH57, the prototype `r2-board-links` in `ahjo-k8fg`): under each step
//! the brief its seats were sent and what its attempt made, under each
//! gate its verdict, every one a link that opens beside the board. A
//! step's attempt numbers switch its links to that attempt.

use super::canvas::View;
use super::*;
use crate::store::attempts as words;
use crate::store::board_links::{self as links, Link, Opens, Row};
use crate::store::evidence::Image;
use ahjo_app_kit::theme::Theme;
use ahjo_relays_contract::{Relay, StepAttempt, StepAttempts};
use gpui::{AnyElement, ObjectFit, SharedString, Stateful, img};

/// The most attempt numbers a card shows, the latest.
const MOST_NUMBERS: usize = 7;

impl RelaysPage {
    pub(super) fn step_attempts(&self, step: &str) -> Option<&StepAttempts> {
        self.run
            .attempts
            .as_ref()?
            .steps
            .iter()
            .find(|s| s.step_id == step)
    }

    /// The attempt a step's links are for.
    pub(super) fn board_attempt(&self, step: &str) -> Option<&StepAttempt> {
        let attempts = &self.step_attempts(step)?.attempts;
        links::chosen(attempts, self.run.board_attempts.get(step).copied())
    }

    /// A step's rows under its card, for one of its attempts.
    pub(super) fn board_rows(&self, relay: &Relay, attempt: &StepAttempt, step: &str) -> Vec<Row> {
        let seat = |id: &str| {
            relay
                .steps
                .iter()
                .find(|s| s.id == step)
                .and_then(|s| s.seats.iter().find(|seat| seat.id == id))
                .map(super::canvas::seat_name)
                .unwrap_or_else(|| id.to_owned())
        };
        let briefs = links::briefs(
            self.run.evidence.evidence.as_ref(),
            step,
            attempt.attempt,
            seat,
        );
        let cwd = self.selected_run().map(|r| r.cwd.as_str()).unwrap_or("");
        let grid = &self.run.grid;
        links::rows(briefs, links::outputs(attempt, cwd, |p| grid.looked(p)))
    }

    /// The room a step's links take under it: its tallest attempt's, so
    /// the wires stay put as its attempts are switched.
    pub(super) fn board_room(&self, relay: &Relay, step: &str) -> f32 {
        self.step_attempts(step)
            .map(|s| {
                s.attempts
                    .iter()
                    .map(|a| links::height(&self.board_rows(relay, a, step)))
                    .fold(0., f32::max)
            })
            .unwrap_or(0.)
    }

    /// Reads what the board's links show, for the attempt each step shows:
    /// what its outputs' paths are, and their small pictures. The attempts
    /// view reads the other attempts' when it opens.
    pub(super) fn board_read(&mut self, cx: &mut Context<Self>) {
        let (Some((node, _)), Some(run)) = (self.state.selected.clone(), self.run.selected.clone())
        else {
            return;
        };
        let Some(relay) = self.run.frozen.clone().or_else(|| self.state.relay.clone()) else {
            return;
        };
        let steps: Vec<String> = relay.steps.iter().map(|s| s.id.clone()).collect();
        let paths: Vec<(String, bool)> = steps
            .iter()
            .filter_map(|step| self.board_attempt(step))
            .flat_map(|a| {
                let working = a.status == "running";
                a.outputs.iter().filter_map(move |o| {
                    crate::store::attempts_grid::path_of(o).map(|p| (p, working))
                })
            })
            .collect();
        let at = self.run.attempts_at.unwrap_or_default();
        self.look_at(&node, &run, paths, at, cx);
        let mut pictures = Vec::new();
        for step in &steps {
            let Some(attempt) = self.board_attempt(step) else {
                continue;
            };
            for row in self.board_rows(&relay, attempt, step) {
                if let Row::Pictures(shown) = row {
                    pictures.extend(shown.into_iter().filter_map(|l| match l.opens {
                        Opens::Path(path) => Some(path),
                        Opens::Text(..) => None,
                    }));
                }
            }
        }
        for path in pictures {
            if self.run.grid.thumb(&path).is_none() {
                self.read_picture(
                    &node,
                    &run,
                    &path,
                    Some(super::attempts_grid::THUMB_MOST),
                    cx,
                );
            }
        }
    }

    /// The board shown for the first time in a run reads its attempts,
    /// whose links it shows.
    pub(super) fn show_graph(&mut self, cx: &mut Context<Self>) {
        if self.run.graph && self.run.attempts_at.is_none() {
            self.attempts(cx);
        }
    }

    /// Shows `attempt` of `step`, on its card and in its panel.
    pub(super) fn choose_board_attempt(
        &mut self,
        step: &str,
        attempt: i64,
        cx: &mut Context<Self>,
    ) {
        self.run.board_attempts.insert(step.to_owned(), attempt);
        self.board_read(cx);
        self.read_conversations(cx);
        cx.notify();
    }

    pub(super) fn open_link(&mut self, opens: &Opens, cx: &mut Context<Self>) {
        let Some((node, _)) = self.state.selected.clone() else {
            return;
        };
        match opens {
            Opens::Path(path) => self.open_beside(&node, path, cx),
            Opens::Text(title, text) => {
                let panel =
                    cx.new(|_| super::text_panel::TextPanel::new(title.clone(), text.clone()));
                let host = self.host.clone();
                cx.defer(move |cx| {
                    host.show_panel(
                        ahjo_app_kit::panel::Panel::new(super::text_panel::TEXT, panel)
                            .on_its_page(),
                        cx,
                    );
                });
            }
        }
    }

    /// A step's attempt numbers on its card, each in its gate's colour,
    /// the one its links show marked; a click shows that attempt's.
    pub(super) fn attempt_numbers(
        &self,
        t: &Theme,
        step: &str,
        z: f32,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let attempts = &self.step_attempts(step)?.attempts;
        if attempts.len() < 2 {
            return None;
        }
        let shown = self.board_attempt(step).map(|a| a.attempt);
        let deciding = self.deciding();
        let mut row = div().flex().items_center().gap(px(TAB_GAP * z));
        for a in attempts
            .iter()
            .skip(attempts.len().saturating_sub(MOST_NUMBERS))
        {
            let n = a.attempt;
            let outcome = words::outcome(a, &deciding);
            let on = shown == Some(n);
            let selector = format!("board-attempt-{step}-{n}");
            let step = step.to_owned();
            row = row.child(
                div()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .px(px(TAB_GAP * z))
                    .rounded(px(size::RADIUS * z))
                    .border_1()
                    .border_color(if on { t.accent } else { t.divider })
                    .when(on, |d| d.bg(t.raised))
                    .text_size(px(super::canvas::CARD_SMALL * z))
                    .text_color(super::attempts_grid::tone(outcome, t))
                    .cursor_pointer()
                    .hover(|d| d.border_color(t.accent))
                    .tooltip(kit::tip(format!(
                        "Attempt {n}: {}",
                        words::outcome_word(outcome)
                    )))
                    .child(n.to_string())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |p, _, _, cx| {
                        cx.stop_propagation();
                        p.choose_board_attempt(&step, n, cx);
                    })),
            );
        }
        Some(row)
    }

    /// Under each step its links, under each gate its verdict.
    pub(super) fn board_links(
        &self,
        t: &Theme,
        relay: &Relay,
        board: &board::Board,
        view: &View,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let z = view.zoom();
        let mut drawn = Vec::new();
        for card in &board.cards {
            match card.kind {
                board::Kind::Step => {
                    let Some(attempt) = self.board_attempt(&card.id) else {
                        continue;
                    };
                    let rows = self.board_rows(relay, attempt, &card.id);
                    if rows.is_empty() {
                        continue;
                    }
                    let (x, y) = view.position(card.x, card.y + card.h + links::ABOVE);
                    let mut block = div()
                        .debug_selector({
                            let s = format!("board-links-{}", card.id);
                            move || s.clone()
                        })
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(card.w * z))
                        .flex()
                        .flex_col();
                    for (i, row) in rows.iter().enumerate() {
                        block = block.child(self.board_row(t, &card.id, i, row, z, cx));
                    }
                    drawn.push(block.into_any_element());
                }
                board::Kind::Gate => {
                    if let Some(line) = self.gate_verdict(t, relay, card, view, cx) {
                        drawn.push(line);
                    }
                }
                _ => {}
            }
        }
        drawn
    }

    fn board_row(
        &self,
        t: &Theme,
        step: &str,
        i: usize,
        row: &Row,
        z: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match row {
            Row::Words(shown) => {
                let mut line = div()
                    .h(px(links::LINE * z))
                    .flex()
                    .items_center()
                    .gap(px(GAP_WORDS * z))
                    .min_w_0();
                for (j, link) in shown.iter().enumerate() {
                    line = line.child(self.word_link(
                        t,
                        format!("board-link-{step}-{i}-{j}"),
                        link,
                        z,
                        cx,
                    ));
                }
                line.into_any_element()
            }
            Row::Pictures(shown) => {
                let mut line = div()
                    .h(px((links::PICTURE_H + links::PICTURE_GAP) * z))
                    .flex()
                    .items_center()
                    .gap(px(links::PICTURE_GAP * z));
                for (j, link) in shown.iter().enumerate() {
                    let selector = format!("board-link-{step}-{i}-{j}");
                    let path = match &link.opens {
                        Opens::Path(path) => path.as_str(),
                        Opens::Text(..) => "",
                    };
                    let opens = link.opens.clone();
                    let mut picture = div()
                        .id(SharedString::from(selector.clone()))
                        .debug_selector(move || selector.clone())
                        .w(px(links::PICTURE_W * z))
                        .h(px(links::PICTURE_H * z))
                        .rounded(px(size::RADIUS * z / 2.))
                        .overflow_hidden()
                        .bg(t.raised)
                        .border_1()
                        .border_color(t.divider)
                        .cursor_pointer()
                        .hover(|d| d.border_color(t.accent))
                        .tooltip(kit::tip(link.words.clone()))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |p, _, _, cx| {
                            cx.stop_propagation();
                            p.open_link(&opens, cx);
                        }));
                    if let Some(Image::Ready(image)) = self.run.grid.thumb(path) {
                        picture = picture
                            .child(img(image.clone()).size_full().object_fit(ObjectFit::Cover));
                    }
                    line = line.child(picture);
                }
                line.into_any_element()
            }
        }
    }

    fn word_link(
        &self,
        t: &Theme,
        selector: String,
        link: &Link,
        z: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let opens = link.opens.clone();
        let tip = match &link.opens {
            Opens::Path(path) => path.clone(),
            Opens::Text(title, _) => title.clone(),
        };
        kit::link(
            t,
            SharedString::from(selector.clone()),
            link.words.clone(),
            t.accent,
        )
        .debug_selector(move || selector.clone())
        .min_w_0()
        .truncate()
        .text_size(px(super::canvas::CARD_SMALL * z))
        .tooltip(kit::tip(tip))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |p, _, _, cx| {
            cx.stop_propagation();
            p.open_link(&opens, cx);
        }))
    }

    /// A gate's verdict on the attempt shown of the step it judges, under
    /// it: its word in its colour and its first line, which opens
    /// whole.
    fn gate_verdict(
        &self,
        t: &Theme,
        relay: &Relay,
        card: &board::Card,
        view: &View,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // On the gate's own row under its fail, where it says how often it
        // may send back; under that when it does.
        let gate = relay.gates.iter().find(|g| g.id == card.id)?;
        let row = board::gate_frame(&gate.criterion).tries;
        let top = if super::canvas::tries_words(relay, &card.id, None).is_some() {
            card.y + card.h
        } else {
            card.y + row.y
        };
        let judged = relay.steps.iter().find_map(|s| {
            let attempt = self.board_attempt(&s.id)?;
            let verdict = links::verdict_of(attempt, &card.id)?;
            Some((attempt, verdict))
        })?;
        let (attempt, verdict) = judged;
        let outcome = links::gate_outcome(attempt, &card.id, &self.deciding());
        let link = links::verdict(verdict, attempt.attempt, words::outcome_word(outcome));
        let colour = super::attempts_grid::tone(outcome, t);
        let z = view.zoom();
        let (x, y) = view.position(card.x + row.x, top);
        let selector = format!("board-verdict-{}", card.id);
        Some(
            div()
                .absolute()
                .left(px(x))
                .top(px(y))
                .h(px(links::LINE * z))
                .flex()
                .items_center()
                .w(px(row.w * z))
                .child(self.word_link(t, selector, &link, z, cx).text_color(colour))
                .into_any_element(),
        )
    }
}

/// Between links on one line, at the board's scale of one.
const GAP_WORDS: f32 = 12.;
