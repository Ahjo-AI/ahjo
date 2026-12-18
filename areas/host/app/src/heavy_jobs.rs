//! heavy's jobs in the Machine page's column: its entry, up to five lines
//! from `heavy_show` ([`crate::heavy_store::lines`]: running and waiting
//! now, the day's and week's ends, the longest wait, what was not read), and
//! the week day by day in a card beside it. Counts and durations only:
//! the node names no job. Asked for as the page comes forward and again
//! once the answer has stood [`crate::heavy_store::FRESH`].

use crate::heavy_store::{self as store, NodeHeavy};
use crate::machine::entry;
use crate::page::HostPage;
use crate::software_store::Mark;
use crate::tokens;
use ahjo_app_kit::{
    hub::now_ms,
    popup::{self, OpensPopupOnClick},
    theme::{Theme, size, theme},
    widgets::{
        kit,
        pane::{self, Col},
    },
};
use ahjo_core::NodeId;
use ahjo_host_contract::heavy::{HeavyShow, HeavyTally};
use gpui::{AnyElement, Context, Div, Hsla, Stateful, div, prelude::*, px};

/// The card's width.
pub(crate) const CARD_W: f32 = 600.;
/// The day table's columns; ends that could not be read have one only
/// when some day has any.
fn columns(unread: bool) -> Vec<Col> {
    let mut cols = vec![
        Col::fill("Day"),
        Col::fixed("Done", tokens::FIGURE_COL),
        Col::fixed("Failed", tokens::FIGURE_COL),
        Col::fixed("For memory", tokens::FIGURE_COL * 1.5),
    ];
    if unread {
        cols.push(Col::fixed("Ends not read", tokens::FIGURE_COL * 1.8));
    }
    cols.push(Col::fixed("Longest wait", tokens::FIGURE_COL * 1.5));
    cols
}

impl HostPage {
    /// Asks a node how its heavy jobs have fared, when it has not or the
    /// answer has stood [`store::FRESH`].
    pub(crate) fn read_heavy(&mut self, node: &str, cx: &mut Context<Self>) {
        let now = now_ms();
        let state = self.heavy_jobs.entry(node.to_owned()).or_default();
        if !state.stale(now) {
            return;
        }
        state.reading = true;
        state.asked_at = now;
        let at = node.to_owned();
        let asked = self
            .host
            .call::<HeavyShow>(NodeId(at.clone()), HeavyShow {}, cx);
        cx.spawn(async move |this, cx| {
            let answer = asked.await;
            let _ = this.update(cx, |s, cx| {
                let state = s.heavy_jobs.entry(at).or_default();
                state.reading = false;
                match answer {
                    Ok(shown) => {
                        state.shown = Some(shown);
                        state.error = None;
                    }
                    Err(e) => state.error = Some(e.message),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The heavy jobs' entry in the column; none while nothing has been
    /// read. A node that keeps no records refuses, and the entry says so
    /// in one line, `Not read:` and the node's words.
    pub(crate) fn heavy_entry(
        &self,
        t: &Theme,
        node: &str,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let lines: Vec<(Hsla, String)> = match self.heavy_jobs.get(node)? {
            NodeHeavy { shown: Some(s), .. } => store::lines(s)
                .into_iter()
                .map(|l| (dot(t, l.mark), l.words))
                .collect(),
            NodeHeavy { error: Some(e), .. } => vec![(t.error, format!("Not read: {e}"))],
            _ => return None,
        };
        let node = node.to_owned();
        let page = cx.entity();
        Some(
            entry(t, "Heavy jobs", lines).on_popup_click(move |spot, _, cx| {
                let node = node.clone();
                page.update(cx, |page, cx| {
                    let view = popup::drawn(
                        &cx.entity(),
                        move |page, _, cx| page.heavy_card(&node, cx),
                        cx,
                    );
                    page.open_card(spot, CARD_W, view.into(), cx);
                });
            }),
        )
    }

    /// The week day by day, for the card the entry opens.
    fn heavy_card(&self, node: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = theme(cx).clone();
        let state = self.heavy_jobs.get(node)?;
        let body = div().flex().flex_col().gap(px(size::HEAD_PAD));
        let body =
            match &state.shown {
                Some(s) => {
                    let zone = jiff::tz::TimeZone::system();
                    let mut days = store::by_day(s, &zone);
                    days.reverse();
                    let unread = days.iter().any(|(_, tally)| tally.end_not_read > 0);
                    let cols = columns(unread);
                    let rows = days
                        .iter()
                        .map(|(start, tally)| day_row(&t, &cols, unread, *start, tally, &zone))
                        .collect();
                    let now = store::lines(s).remove(0);
                    body.child(kit::note(&t, format!("Now: {}", now.words), None))
                        .child(pane::table(&t, &cols, rows))
                        .children(s.ends_from.map(|at| {
                            let day = crate::load_store::day_label(at, &zone);
                            kit::note(&t, format!("Jobs are recorded from {day}"), None)
                        }))
                        .children(s.waits_from.map(|at| {
                            let day = crate::load_store::day_label(at, &zone);
                            kit::note(&t, format!("Waits are recorded from {day}"), None)
                        }))
                        .children(s.not_read.as_ref().map(|why| {
                            kit::note(&t, format!("Not all read: {why}"), Some(t.error))
                        }))
                }
                None => {
                    let words = match &state.error {
                        Some(e) => format!("The heavy jobs could not be read: {e}"),
                        None => "Reading the heavy jobs…".into(),
                    };
                    body.child(kit::note(&t, words, None))
                }
            };
        let head = div().text_size(px(size::TEXT)).child("Heavy jobs");
        Some(
            popup::card(
                &t,
                "machine-heavy-card",
                &self.card_focus,
                head,
                body,
                None,
                vec![],
            )
            .debug_selector(|| "machine-heavy-card".into())
            .w(px(CARD_W))
            .text_color(t.text)
            .into_any_element(),
        )
    }
}

fn dot(t: &Theme, mark: Mark) -> Hsla {
    match mark {
        Mark::Look => t.needs,
        Mark::Fine => t.done,
        Mark::Unread => t.dim,
    }
}

/// A day of the week: how its jobs ended, a count in the failed colour
/// where there is one to look at.
fn day_row(
    t: &Theme,
    cols: &[Col],
    unread: bool,
    start: u64,
    tally: &HeavyTally,
    zone: &jiff::tz::TimeZone,
) -> AnyElement {
    let label = crate::load_store::day_label(start, zone);
    let selector = format!(
        "machine-heavy-day-{label}-{}-{}-{}",
        tally.done, tally.failed, tally.stopped_for_memory
    );
    let count = |n: u32, bad: bool| {
        let colour = match (n, bad) {
            (0, _) => t.text2,
            (_, true) => t.error,
            (_, false) => t.text,
        };
        div()
            .text_color(colour)
            .child(n.to_string())
            .into_any_element()
    };
    let mut cells = vec![
        pane::cell(label)
            .debug_selector(move || selector)
            .into_any_element(),
        count(tally.done, false),
        count(tally.failed, true),
        count(tally.stopped_for_memory, true),
    ];
    if unread {
        cells.push(count(tally.end_not_read, true));
    }
    cells.push(
        div()
            .text_color(t.text2)
            .child(
                tally
                    .longest_wait_ms
                    .map_or_else(|| "–".into(), store::wait),
            )
            .into_any_element(),
    );
    pane::table_row(t, cols, cells).into_any_element()
}
