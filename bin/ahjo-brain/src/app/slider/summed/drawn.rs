//! What is drawn of an answer: the line over the list that asks for it, and
//! its two lists in the list's place.

use super::*;
use crate::app::slider::drawn::{heading, quiet};
use ahjo_app_kit::widgets::pick::{Pick, Rows};
use ahjo_app_kit::widgets::select;
use gpui::{Div, Stateful, StrikethroughStyle, TextStyleRefinement};

/// What the question is called, wherever it is asked.
const ASK: &str = "What did this add up to?";
const SEE: &str = "See what this added up to";
const TAKES: &str =
    "Your own coding agent reads the words that changed and writes it, in about 15 seconds";

impl BrainApp {
    /// Over the list: what asks for the answer, or how it stands. Nothing
    /// with no page to ask about, or where the brain does not tell. Until the
    /// changes are counted it only has its room, so that no row moves.
    pub(in crate::app::slider) fn sum_line(
        &self,
        t: &Theme,
        k: f32,
        slider: &Slider,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if slider.list.pages.is_empty() || matches!(&slider.told, Some(Err(_))) {
            return None;
        }
        let line = || {
            div()
                .flex_none()
                .pb(px(d::ROW_PAD))
                .min_h(px(size::CONTROL + d::ROW_PAD))
                .flex()
                .items_start()
                .gap(px(chrome::INSET))
                .text_size(px(r::BODY * k))
                .line_height(px(r::BODY_LINE * k))
        };
        let says = || div().flex_1().min_w_0();
        let kept = self.sum_kept().is_some();
        // After a failure the keys stand on "Try again".
        let is_on = slider.is_on_question && !matches!(slider.summing, Summing::Failed(_));
        let link = |cx: &mut Context<Self>| {
            let words = if kept { SEE } else { ASK };
            if slider.told.is_none() {
                let words = quiet(t, k, words.into());
                return line().child(words.line_height(px(d::ROW_LINE * k)));
            }
            let link = underlined(t, k, "sum-up", words, t.text2)
                .when(is_on, |link| stood_on(t, link))
                .when(!kept, |link| link.tooltip(kit::tip(TAKES)))
                .on_click(cx.listener(|me, _, _, cx| me.see_sum(cx)));
            line().child(link)
        };
        Some(match &slider.summing {
            Summing::Writes(_) => line()
                .debug_selector(|| "sum-writes".into())
                .child(
                    says()
                        .text_color(t.text2)
                        .child("Your coding agent is writing, about 15 seconds."),
                )
                .child(
                    pane::act(t, "sum-stop", "Stop")
                        .debug_selector(|| "sum-stop".into())
                        .on_click(cx.listener(|me, _, _, cx| me.leave_sum(cx))),
                ),
            Summing::Failed(error) => {
                let ink = match error.code.as_str() {
                    OLDER | NO_AGENT => t.text2,
                    _ => t.error,
                };
                let failed = line()
                    .debug_selector(|| "sum-failed".into())
                    .child(
                        says()
                            .text_color(ink)
                            .child(select::label("sum-error", why(error))),
                    )
                    .child(self.try_again(t, slider, cx));
                // One written before is still there to read.
                match kept {
                    true => div().flex_none().child(failed).child(link(cx)),
                    false => failed,
                }
            }
            _ => link(cx),
        })
    }

    fn try_again(&self, t: &Theme, slider: &Slider, cx: &mut Context<Self>) -> Stateful<Div> {
        pane::act(t, "sum-again", "Try again")
            .debug_selector(|| "sum-again".into())
            .when(slider.is_on_question, |act| stood_on(t, act))
            .on_click(cx.listener(|me, _, _, cx| me.ask_sum(cx)))
    }

    /// The answer: what stopped being true, and what is new.
    pub(in crate::app::slider) fn summed_up(
        &self,
        t: &Theme,
        k: f32,
        slider: &Slider,
        sum: &Sum,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = slider.stated.rows(
            "statements",
            cx,
            cx.listener(|me, pick: &Pick<usize>, _, cx| match pick {
                Pick::Point(nth) => {
                    if let Some(slider) = me.slider_mut() {
                        slider.is_on_question = false;
                        if slider.stated.point(*nth) {
                            cx.notify();
                        }
                    }
                }
                Pick::Take(nth) => me.open_statement(*nth, cx),
                Pick::Act(_) => {}
            }),
        );
        let part = |words: &str| {
            heading(t, k, words.to_owned())
                .flex_none()
                .pt(px(r::HEAD_GAP))
                .pb(px(r::HEAD_ROW - d::ROW_PAD))
        };
        let said = &sum.said;
        let mut col = rows
            .scroll()
            .debug_selector(|| "summed".into())
            .size_full()
            .px(px(r::PAD_X))
            .pt(px(r::PAD_TOP))
            .pb(px(r::FOOT))
            .font_family(t.ty.reading)
            .child(self.sheet_title(t, k, slider.title()))
            .children(self.outdated(t, k, slider, sum, cx));
        let mut nth = 0..;
        let mut next = || nth.next().unwrap_or_default();
        if !said.changed.is_empty() {
            col = col.child(part("No longer true"));
        }
        for it in &said.changed {
            // One page is named once, under the last that is said of it.
            let is_one = it.now.as_ref().is_some_and(|now| now.path == it.was.path);
            let was = self.statement(t, k, slider, &rows, (next(), &it.was, true), !is_one);
            let now = (it.now.as_ref())
                .map(|now| self.statement(t, k, slider, &rows, (next(), now, false), true));
            col = col.child(
                div()
                    .flex_none()
                    .pb(px(d::ROW_PAD))
                    .child(was)
                    .children(now),
            );
        }
        if !said.new.is_empty() {
            col = col.child(part("New"));
        }
        for new in &said.new {
            let new = self.statement(t, k, slider, &rows, (next(), new, false), true);
            col = col.child(div().flex_none().pb(px(d::ROW_PAD)).child(new));
        }
        let prose = || {
            div()
                .flex_none()
                .pt(px(r::HEAD_GAP))
                .text_size(px(r::BODY * k))
                .line_height(px(r::BODY_LINE * k))
        };
        let nothing = nothing(said).map(|words| {
            prose()
                .debug_selector(|| "sum-nothing".into())
                .flex()
                .items_start()
                .gap(px(chrome::INSET))
                .text_color(t.text2)
                .child(div().flex_1().min_w_0().child(words))
                .when(sum.is_unsupported(), |line| {
                    line.child(self.try_again(t, slider, cx))
                })
        });
        let left_out = left_out(said).map(|words| {
            quiet(t, k, words)
                .debug_selector(|| "sum-left-out".into())
                .pt(px(r::HEAD_GAP))
                .line_height(px(d::ROW_LINE * k))
        });
        let (list, desk) = (slider.list.pages.len(), slider.list.desk.len());
        let all = match (list, desk) {
            (n, 0) => format!("All {}", pages(n)),
            (n, desk) => format!("All {} and {}", pages(n), count(desk, "desk record")),
        };
        col.children(nothing)
            .children(left_out)
            .child(
                prose().flex().child(
                    underlined(t, k, "sum-all", all, t.text2)
                        .on_click(cx.listener(|me, _, _, cx| me.leave_sum(cx))),
                ),
            )
            .into_any_element()
    }

    /// Pages have changed on these days since the answer was asked for.
    fn outdated(
        &self,
        t: &Theme,
        k: f32,
        slider: &Slider,
        sum: &Sum,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        slider.is_outdated(sum).then(|| {
            div()
                .debug_selector(|| "sum-outdated".into())
                .flex_none()
                .pt(px(r::HEAD_ROW))
                .flex()
                .flex_wrap()
                .gap_x(px(chrome::INSET))
                .child(quiet(t, k, "Pages changed after this was written.".into()))
                .child(
                    underlined(t, k, "sum-anew", "Write it again", t.text2)
                        .when(slider.is_on_question, |link| stood_on(t, link))
                        .tooltip(kit::tip(TAKES))
                        .on_click(cx.listener(|me, _, _, cx| me.ask_sum(cx))),
                )
        })
    }

    /// One statement, the words it rests on and their page: a press opens
    /// the page at those words.
    fn statement(
        &self,
        t: &Theme,
        k: f32,
        slider: &Slider,
        rows: &Rows<usize>,
        (nth, it, is_was): (usize, &Statement, bool),
        names_page: bool,
    ) -> AnyElement {
        let (key, is_gone) = slider.page_said(it);
        let ink = (self.data.as_ref())
            .filter(|_| !is_gone)
            .and_then(|data| {
                let page = key.page(&data.corpus)?;
                Some(tokens::words(t, data.hues[data.corpus.pages[page].subject]))
            })
            .unwrap_or(t.text2);
        let title = match it.title.as_str() {
            "" => corpus::slug_of_path(&it.path),
            title => title.to_owned(),
        };
        let title = match is_gone {
            true => format!("{title}, deleted"),
            false => title,
        };
        let quote: Vec<&str> = it.quote.split_whitespace().collect();
        let struck = TextStyleRefinement {
            strikethrough: Some(StrikethroughStyle {
                thickness: px(1.),
                color: Some(t.dim),
            }),
            ..Default::default()
        };
        let mut said = div()
            .text_size(px(r::BODY * k))
            .line_height(px(d::ROW_LINE * k))
            .text_color(if is_was { t.dim } else { t.text })
            .child(it.text.clone());
        if is_was {
            said.text_style().strikethrough = struck.strikethrough;
        }
        rows.row(nth)
            .debug_selector(move || format!("statement-{nth}"))
            .flex_none()
            .mx(px(-d::ROW_PAD))
            .px(px(d::ROW_PAD))
            .py(px(d::ROW_PAD / 2.))
            .rounded(px(r::RADIUS))
            .child(said)
            .child(
                div()
                    .my(px(d::ROW_PAD / 2.))
                    .pl(px(r::HEAD_ROW))
                    .border_l_2()
                    .border_color(t.divider)
                    .text_size(px(d::QUOTE * k))
                    .line_height(px(d::QUOTE_LINE * k))
                    .text_color(t.text2)
                    .child(format!("\u{201c}{}\u{201d}", quote.join(" "))),
            )
            .when(names_page, |row| {
                row.child(
                    div().flex().child(
                        div()
                            .when(is_gone, |page| {
                                page.debug_selector(move || format!("statement-{nth}-deleted"))
                            })
                            .min_w_0()
                            .truncate()
                            .font_family(FAMILY)
                            .text_size(px(d::COUNT * k))
                            .text_color(ink)
                            .border_b_1()
                            .border_color(alpha(ink, 0.6))
                            .child(title),
                    ),
                )
            })
            .into_any_element()
    }
}

/// An act that the keys stand on, drawn as the kit draws one with the focus.
fn stood_on(t: &Theme, act: Stateful<Div>) -> Stateful<Div> {
    act.text_color(t.text).border_color(t.accent)
}

/// A quiet act that stands alone among prose, and so shows that it is one.
fn underlined(
    t: &Theme,
    k: f32,
    id: &'static str,
    words: impl Into<SharedString>,
    ink: gpui::Hsla,
) -> Stateful<Div> {
    kit::link(t, id, words, ink)
        .debug_selector(move || id.into())
        .font_family(FAMILY)
        .text_size(px(d::COUNT * k))
        // The line under it stands by its letters.
        .line_height(px(d::COUNT * 1.4 * k))
        .border_color(alpha(ink, 0.6))
}
