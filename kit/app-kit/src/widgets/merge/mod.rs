//! A text somebody else changed under an unsaved edit: what changed shown
//! in the text, a side picked where both changed the same lines, and both
//! saved together. One element for every editor (Files' on a file, the
//! issue page's on a text).
//!
//! The page owns the [`Merge`] and every write: it draws the line of
//! [`choices`] over [`Prose`] or its own list of [`code_row`]s, and acts on
//! the [`Choice`] it is told of. What it saves is what was shown: when the
//! edit or theirs has changed since, it makes the merge again first.
mod pieces;
pub mod rows;

pub(crate) use pieces::word_puts;
pub use pieces::{Kind, Merge, Row, Side, Sign, line_puts};

use crate::theme::{Theme, alpha, fade, size};
use crate::widgets::kit::{self, Kind as Button};
use crate::widgets::pane;
use gpui::{
    AnyElement, App, Div, ElementId, HighlightStyle, IntoElement, RenderOnce, ScrollHandle,
    SharedString, StyledText, TextLayout, UnderlineStyle, Window, canvas, combine_highlights, div,
    point, prelude::*, px,
};
use rows::{WASH, line, line_box, number};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

/// The unchanged lines that stay in view beside a change in prose.
const AROUND: usize = 2;
/// The words that changed, over their line's wash.
const WORDS: f32 = 0.24;
/// The line under words that are pointed out.
const POINTED: f32 = 2.;

/// What the user chose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    /// This side of the piece both changed.
    Pick(usize, Side),
    /// The text put together, saved.
    SaveBoth,
    /// The edit as it is, over what they wrote.
    Overwrite,
    /// Back to the edit, nothing saved.
    KeepEditing,
}

pub type OnChoice = Rc<dyn Fn(Choice, &mut Window, &mut App)>;

/// What is said before their text is read. `place` is where it changed, as
/// " on disk", or nothing.
pub fn began(place: &str) -> String {
    format!("It changed{place} since you began. Your edit is kept.")
}

/// What can be done, after the words of what changed: Save both once every
/// place is picked (`ready`), the page's own way out, Overwrite theirs when
/// theirs is known, and Keep editing.
pub fn choices(
    t: &Theme,
    ready: bool,
    own: Option<AnyElement>,
    known: bool,
    on: &OnChoice,
) -> Vec<AnyElement> {
    let press = |choice: Choice| {
        let on = on.clone();
        move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| on(choice, window, cx)
    };
    let mut out = vec![];
    if ready {
        out.push(
            kit::button(t, "conflict-both", "Save both", Button::Primary)
                .debug_selector(|| "conflict-both".into())
                .on_click(press(Choice::SaveBoth))
                .into_any_element(),
        );
    }
    out.extend(own);
    if known {
        out.push(
            pane::act(t, "conflict-overwrite", "Overwrite theirs")
                .debug_selector(|| "conflict-overwrite".into())
                .on_click(press(Choice::Overwrite))
                .into_any_element(),
        );
    }
    out.push(
        pane::act(t, "conflict-cancel", "Keep editing")
            .debug_selector(|| "conflict-cancel".into())
            .on_click(press(Choice::KeepEditing))
            .into_any_element(),
    );
    out
}

/// A row's sign, and the colour it is washed with.
fn sign_of(t: &Theme, row: &Row) -> (&'static str, Option<gpui::Hsla>) {
    match row.sign {
        Sign::Came => ("+", Some(t.done)),
        Sign::Gone => ("-", Some(t.error)),
        _ => ("", None),
    }
}

fn sign_cell(t: &Theme, sign: &'static str, wash: Option<gpui::Hsla>) -> Div {
    div()
        .flex_none()
        .w(px(size::HEAD_PAD))
        .text_color(wash.unwrap_or(t.dim))
        .child(sign)
}

/// What stands where a side has no lines.
fn nothing(row: &Row, place: &str) -> Option<String> {
    match row.sign {
        Sign::Nothing(Side::Theirs) => Some(format!("Taken out{place}")),
        Sign::Nothing(Side::Mine) => Some("Taken out by you".into()),
        _ => None,
    }
}

/// Keep mine or Keep theirs, at the first line of a side to pick.
fn offer(t: &Theme, row: &Row, on: &OnChoice) -> Option<AnyElement> {
    let side = row.offers?;
    let (label, id) = match side {
        Side::Theirs => ("Keep theirs", "keep-theirs"),
        Side::Mine => ("Keep mine", "keep-mine"),
    };
    let (piece, on) = (row.piece, on.clone());
    Some(
        div()
            .id((id, piece))
            .debug_selector(move || format!("{id}-{piece}"))
            .flex_none()
            .px(px(size::HEAD_PAD))
            .text_color(t.accent)
            .cursor_pointer()
            .hover(|s| s.text_color(t.text))
            .child(label)
            .on_click(move |_, window, cx| on(Choice::Pick(piece, side), window, cx))
            .into_any_element(),
    )
}

/// A line of code, of one height, its text (`words`) drawn by the page.
pub fn code_row(
    t: &Theme,
    row: &Row,
    words: Div,
    digits: usize,
    text: f32,
    place: &str,
    on: &OnChoice,
) -> AnyElement {
    let (sign, wash) = sign_of(t, row);
    line_box(text)
        .min_h(px(line(text)))
        .when_some(wash, |d, c| d.bg(alpha(c, WASH)))
        .text_color(t.text)
        .child(number(t, row.number, digits, text))
        .child(sign_cell(t, sign, wash))
        .child(match nothing(row, place) {
            Some(words) => div().flex_1().min_w_0().text_color(t.dim).child(words),
            None => words.when(row.sign == Sign::Left, |d| d.opacity(fade::IDLE)),
        })
        .children(offer(t, row, on))
        .into_any_element()
}

/// The text put together as prose: lines wrap to the room there is, the
/// words that changed are marked, and unchanged lines away from a change
/// fold until pressed. As tall as it needs, for a page that scrolls.
#[derive(IntoElement)]
pub struct Prose {
    id: ElementId,
    rows: Vec<Row>,
    kinds: Vec<Kind>,
    place: &'static str,
    on: OnChoice,
    pointed: Option<Pointed>,
}

/// Words of the text that a reader came for.
#[derive(Clone)]
pub struct Pointed {
    /// Each a row of [`Merge::rows`] and bytes of its text, in their order.
    pub words: Arc<[(usize, Range<usize>)]>,
    /// What the text scrolls in.
    pub scroll: ScrollHandle,
    /// Brings them into view when next drawn, and is unset then.
    pub reveal: Rc<Cell<bool>>,
}

pub fn prose(id: impl Into<ElementId>, merge: &Merge, place: &'static str, on: &OnChoice) -> Prose {
    Prose {
        id: id.into(),
        rows: merge.rows(),
        kinds: merge.pieces.iter().map(|p| p.kind).collect(),
        place,
        on: on.clone(),
        pointed: None,
    }
}

impl Prose {
    /// Underlines the words `pointed` out. Their lines never fold.
    pub fn pointing(mut self, pointed: Option<Pointed>) -> Self {
        self.pointed = pointed.filter(|it| !it.words.is_empty());
        self
    }
}

/// The runs of rows drawn: whole, or folded when all of it is unchanged and
/// away from any change.
fn runs(kept: &[bool]) -> Vec<(std::ops::Range<usize>, bool)> {
    let near = |i: usize| {
        let around = i.saturating_sub(AROUND)..(i + AROUND + 1).min(kept.len());
        kept[around].iter().any(|k| !k)
    };
    let mut out: Vec<(std::ops::Range<usize>, bool)> = vec![];
    for i in 0..kept.len() {
        let folds = !near(i);
        match out.last_mut() {
            Some((run, f)) if *f == folds => run.end = i + 1,
            _ => out.push((i..i + 1, folds)),
        }
    }
    // A fold takes a line itself: one line is shown instead.
    for (run, folds) in &mut out {
        *folds &= run.len() > 1;
    }
    out
}

impl RenderOnce for Prose {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = crate::theme::theme(cx).clone();
        let open = window.use_keyed_state(self.id.clone(), cx, |_, _| HashSet::<usize>::new());
        let mut pointed: HashMap<usize, Range<usize>> = HashMap::new();
        for (row, words) in self.pointed.iter().flat_map(|it| it.words.iter()) {
            pointed.insert(*row, words.clone());
        }
        let first = (self.pointed.as_ref()).map(|it| (it.words[0].0, it));
        let kept: Vec<bool> = (self.rows.iter().enumerate())
            .map(|(i, r)| self.kinds[r.piece] == Kind::Kept && !pointed.contains_key(&i))
            .collect();
        let mut column = div()
            .debug_selector(|| "merge-prose".into())
            .w_full()
            .flex()
            .flex_col();
        for (run, folds) in runs(&kept) {
            let from = run.start;
            if folds && !open.read(cx).contains(&from) {
                let open = open.clone();
                column = column.child(
                    div()
                        .id(("merge-fold", from))
                        .debug_selector(|| "merge-fold".into())
                        .bg(t.surface)
                        .text_color(t.dim)
                        .pl(px(size::HEAD_PAD))
                        .cursor_pointer()
                        .hover(|s| s.text_color(t.text))
                        .tooltip(kit::tip("Show these lines"))
                        .child(format!("\u{22ef} {} unchanged lines", run.len()))
                        .on_click(move |_, _, cx| {
                            open.update(cx, |open, cx| {
                                open.insert(from);
                                cx.notify();
                            })
                        }),
                );
                continue;
            }
            for i in run {
                let words = pointed.get(&i).cloned().unwrap_or_default();
                let to = first.filter(|(row, _)| *row == i).map(|(_, it)| it);
                let row = &self.rows[i];
                let is_mine = row.sign == Sign::Plain
                    && matches!(self.kinds[row.piece], Kind::Mine | Kind::Both);
                let line = prose_row(&t, row, is_mine, self.place, &self.on, words, to);
                column = column.child(line);
            }
        }
        column
    }
}

/// Brings the words at `at` of the text laid out as `text` a third down the
/// view, when that is asked for: the rest of what they stand in shows too.
fn bring(text: TextLayout, at: usize, to: &Pointed) -> impl IntoElement {
    let (scroll, reveal) = (to.scroll.clone(), to.reveal.clone());
    canvas(
        move |_, window, cx| {
            let Some(words) = text.position_for_index(at).filter(|_| reveal.get()) else {
                return;
            };
            reveal.set(false);
            let view = scroll.bounds();
            let by = words.y - (view.top() + view.size.height / 3.);
            let at = scroll.offset();
            let y = (at.y - by).clamp(-scroll.max_offset().y, px(0.));
            scroll.set_offset(point(at.x, y));
            window.defer(cx, |window, _| window.refresh());
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

/// Whose the washes of [`prose`] are, for a page where a person has to
/// tell their own words from somebody else's.
pub fn legend(t: &Theme, merge: &Merge) -> Div {
    let rows = merge.rows();
    let has = |sign: Sign| rows.iter().any(|row| row.sign == sign);
    let is_mine = (merge.pieces.iter()).any(|p| matches!(p.kind, Kind::Mine | Kind::Both));
    let named = |colour: gpui::Hsla, sign: &'static str, whose: &'static str| {
        div()
            .flex()
            .items_center()
            .gap(px(size::HEAD_PAD))
            .child(
                div()
                    .w(px(size::CONTROL))
                    .flex()
                    .justify_center()
                    .bg(alpha(colour, WASH))
                    .text_color(colour)
                    // One without a sign is as tall.
                    .child(if sign.is_empty() { "\u{a0}" } else { sign }),
            )
            .child(whose)
    };
    div()
        .debug_selector(|| "merge-legend".into())
        .flex()
        .flex_wrap()
        .gap(px(size::HEAD_GAP))
        .text_size(px(size::TEXT))
        .text_color(t.text2)
        .when(is_mine, |d| d.child(named(t.accent, "", "Yours")))
        .when(has(Sign::Came), |d| d.child(named(t.done, "+", "Theirs")))
        .when(has(Sign::Gone), |d| {
            d.child(named(t.error, "-", "Taken out by them"))
        })
}

/// A line of the text, with a line under its words `pointed` out, and
/// `first` where those are the first of them.
fn prose_row(
    t: &Theme,
    row: &Row,
    is_mine: bool,
    place: &str,
    on: &OnChoice,
    pointed: Range<usize>,
    first: Option<&Pointed>,
) -> Div {
    let (sign, wash) = match is_mine {
        true => ("", Some(t.accent)),
        false => sign_of(t, row),
    };
    let words = match nothing(row, place) {
        Some(words) => div().text_color(t.dim).child(words),
        // An empty line keeps its height.
        None if row.text.is_empty() => div().child("\u{a0}"),
        None => {
            // A side left out has no colour: the accent would say it is the
            // user's own.
            let mark = HighlightStyle {
                background_color: wash.map(|c| alpha(c, WORDS)),
                ..Default::default()
            };
            let line = HighlightStyle {
                underline: Some(UnderlineStyle {
                    thickness: px(POINTED),
                    color: Some(t.accent),
                    wavy: false,
                }),
                ..Default::default()
            };
            let some = |words: &Range<usize>, style| {
                Some((words.clone(), style)).filter(|(words, _)| !words.is_empty())
            };
            let marks = combine_highlights(some(&row.changed, mark), some(&pointed, line));
            let text = SharedString::from(row.text.clone());
            let text = StyledText::new(text).with_highlights(marks);
            let bring = first.map(|to| bring(text.layout().clone(), pointed.start, to));
            div()
                .relative()
                .child(text)
                .children(bring)
                .when(row.sign == Sign::Left, |d| d.opacity(fade::IDLE))
        }
    };
    div()
        .w_full()
        .flex()
        .items_start()
        .when_some(wash, |d, c| d.bg(alpha(c, WASH)))
        .text_color(t.text)
        .child(sign_cell(t, sign, wash))
        // Beside the words the choice would take a narrow panel's room.
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(words)
                .children(offer(t, row, on).map(|o| div().flex().ml(px(-size::HEAD_PAD)).child(o))),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, Render, TestAppContext};
    use std::cell::RefCell;

    #[test]
    fn unchanged_lines_fold_away_from_a_change() {
        let mut kept = vec![true; 12];
        kept[5] = false;
        assert_eq!(runs(&kept), [(0..3, true), (3..8, false), (8..12, true)]);
        // One line is not worth a fold, and nothing unchanged folds none.
        assert_eq!(
            runs(&[true, true, true, false]),
            [(0..1, false), (1..4, false)]
        );
        assert_eq!(runs(&[false]), [(0..1, false)]);
        assert_eq!(runs(&[]), []);
    }

    struct Narrow {
        merge: Merge,
        on: OnChoice,
    }

    impl Render for Narrow {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .w(px(320.))
                .child(prose("under-test", &self.merge, "", &self.on))
        }
    }

    struct Long {
        merge: Merge,
        pointed: Pointed,
    }

    impl Render for Long {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let on: OnChoice = Rc::new(|_, _, _| {});
            pane::scroll("long")
                .w(px(320.))
                .h(px(200.))
                .track_scroll(&self.pointed.scroll)
                .child(
                    prose("under-test", &self.merge, "", &on).pointing(Some(self.pointed.clone())),
                )
        }
    }

    /// Also far from any change, and deep in a line that wraps.
    #[gpui::test]
    fn words_pointed_out_come_into_view_once(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::default()));
        let long = "a paragraph of many words that runs on ".repeat(40);
        let was = format!("{}{long}\n{}", "one\n".repeat(30), "two\n".repeat(30));
        let merge = Merge::of(&was, &was, &format!("first\n{was}"));
        let row = merge.rows().iter().position(|it| it.text == long).unwrap();
        let pointed = Pointed {
            words: Arc::new([(row, long.len() / 2..long.len() / 2 + 9)]),
            scroll: ScrollHandle::new(),
            reveal: Rc::new(Cell::new(true)),
        };
        let (scroll, reveal) = (pointed.scroll.clone(), pointed.reveal.clone());
        let (view, cx) = cx.add_window_view(move |_, _| Long { merge, pointed });
        cx.run_until_parked();
        assert!(!reveal.get());
        let (at, line) = (-scroll.offset().y, scroll.max_offset().y / 2.);
        assert!(at > line * 0.6 && at < line * 1.4, "{at} beside {line}");
        // The hand that scrolls on is not pulled back.
        scroll.set_offset(point(px(0.), px(0.)));
        view.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert_eq!(scroll.offset().y, px(0.));
    }

    #[gpui::test]
    fn prose_wraps_folds_and_offers_both_sides(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::default()));
        let long = "a paragraph of many words that runs on ".repeat(4);
        let rest = "more\n".repeat(8);
        let was = format!("{long}\n{rest}");
        let mine = format!("{long}mine\n{rest}");
        let theirs = format!("{long}theirs\n{rest}");
        let chosen = Rc::new(RefCell::new(vec![]));
        let told = chosen.clone();
        let (_, cx) = cx.add_window_view(move |_, _| Narrow {
            merge: Merge::of(&was, &mine, &theirs),
            on: Rc::new(move |choice, _, _| told.borrow_mut().push(choice)),
        });
        cx.run_until_parked();
        let bounds = |cx: &mut gpui::VisualTestContext, id| cx.debug_bounds(id).unwrap();
        let all = bounds(cx, "merge-prose");
        let mine = bounds(cx, "keep-mine-0");
        let theirs = bounds(cx, "keep-theirs-0");
        assert!(
            mine.top() - theirs.top() > theirs.size.height * 3.,
            "their long line wraps above mine"
        );
        cx.simulate_click(mine.center(), Default::default());
        assert_eq!(*chosen.borrow(), [Choice::Pick(0, Side::Mine)]);
        let fold = bounds(cx, "merge-fold");
        cx.simulate_click(fold.center(), Default::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds("merge-fold").is_none());
        assert!(bounds(cx, "merge-prose").size.height > all.size.height);
    }
}
