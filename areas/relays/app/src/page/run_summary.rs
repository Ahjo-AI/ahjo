//! A run as a card tells it, the same in the page's overview and in the
//! Relays panel: its number and what it was given, when it started, its
//! state, and where it stands or what it gave. The frame around it is the
//! kit's `pane::tile`.

use crate::store::run_state;
use crate::store::words;
use ahjo_app_kit::theme::{Theme, size};
use ahjo_app_kit::widgets::pane;
use ahjo_relays_contract::{Relay, RunProjection as Run};
use gpui::{Div, FontWeight, Hsla, div, prelude::*, px};

/// What a run's card says, read once from the run.
pub(super) struct RunSummary {
    pub(super) title: String,
    time: String,
    state: String,
    colour: Hsla,
    meta: String,
    /// Where it stands (a step's attempt, why it stopped) or what it gave.
    summary: String,
    /// The relay's title, where runs of several relays stand together.
    relay: Option<String>,
    /// It waits on the user.
    pub(super) asks: bool,
}

impl RunSummary {
    /// `number` is the run's place among its relay's runs; `names`, the
    /// relay as the run froze it, names its steps when it is at hand. Without
    /// it a step's id is not shown, only its attempt.
    pub(super) fn of(
        t: &Theme,
        run: &Run,
        number: usize,
        names: Option<&Relay>,
        now: time::OffsetDateTime,
    ) -> Self {
        let title = run_title(number, run);
        let summary = run_state::points(run)
            .first()
            .and_then(|p| {
                let name = names.map(|r| r.card_name(&p.card).to_owned());
                if !p.reason.is_empty() {
                    Some(p.reason.clone())
                } else if p.attempt > 1 {
                    Some(match name {
                        Some(name) => format!("{name} · attempt {}", p.attempt),
                        None => format!("Attempt {}", p.attempt),
                    })
                } else {
                    name
                }
            })
            .filter(|v| !v.is_empty())
            .or_else(|| {
                run.outputs
                    .first()
                    .map(|o| format!("{} · {}", o.name, words::output_excerpt(o)))
            })
            .unwrap_or_default();
        Self {
            title,
            time: words::short_time(&run.started_at, now),
            state: words::state_word(&run.status).to_owned(),
            colour: state_colour(t, run),
            meta: if run.relay_rev > 1 {
                format!("v{} · {}", run.relay_rev, words::run_span(run, now))
            } else {
                words::run_span(run, now)
            },
            summary,
            relay: None,
            asks: words::needs_you(run),
        }
    }

    /// What a find matches it by: its title, its relay and where it stands.
    pub(super) fn words(&self) -> Vec<String> {
        vec![
            self.title.clone(),
            self.relay.clone().unwrap_or_default(),
            self.summary.clone(),
        ]
    }

    /// Names the relay under the rest.
    pub(super) fn in_relay(mut self, title: String) -> Self {
        self.relay = Some(title);
        self
    }

    /// Its lines, to stand in a card's row.
    pub(super) fn lines(&self, t: &Theme) -> Div {
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .gap(px(size::HEAD_GAP))
                    .child(
                        pane::cell(self.title.clone())
                            .text_color(t.text)
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(pane::meta(t, self.time.clone(), None)),
            )
            .child(
                div()
                    .flex()
                    .gap(px(size::HEAD_GAP))
                    .child(pane::meta(t, self.state.clone(), Some(self.colour)))
                    .child(pane::meta(t, self.meta.clone(), None)),
            )
            .when(!self.summary.is_empty(), |d| {
                d.child(pane::cell(self.summary.clone()).text_color(t.text2))
            })
            .when_some(self.relay.clone(), |d, relay| {
                d.child(
                    pane::cell(relay)
                        .text_size(px(size::SMALL))
                        .text_color(t.dim),
                )
            })
    }
}

/// A run's name: its number and the first line it was given.
pub(super) fn run_title(number: usize, run: &Run) -> String {
    let about = words::input_excerpt(run);
    let about = about.lines().next().unwrap_or("").trim();
    if about.is_empty() {
        format!("Run {number}")
    } else {
        format!("Run {number} · {about}")
    }
}

/// A run state's colour: each of the fixed meanings, else quiet.
pub(super) fn state_colour(t: &Theme, run: &Run) -> Hsla {
    match run.status.as_str() {
        "failed" => t.error,
        "blocked" if words::needs_you(run) => t.needs,
        "blocked" => t.text2,
        "succeeded" => t.done,
        _ if !run.r#final => t.running,
        _ => t.text2,
    }
}
