//! The one way to find a thing in a list (a session to send to, a folder,
//! a window's session): a search field over the list, keyboard first.
//! Typing narrows the list as it is typed, forgivingly ([`fuzzy`]), and
//! marks the letters that found each row; chips above it narrow by kind.
//! Up and Down move the lit row, Enter takes it, Tab marks it and moves on
//! where several can be taken at once, as fzf does; once the user has
//! marked rows, Enter is done marking and takes no more. The rows are the
//! kit's pick list ([`pick`]): the pointer's motion lights a row too, a
//! click takes a row and leaves the keyboard in the field, a click on its
//! box marks it. The owner keeps what is taken and marked and
//! hears it as [`FinderEvent`]s; the finder keeps the words, the chip and
//! the lit row.
//!
//! Where several are added on one line, as a mail's To line ([`Finder::line`]),
//! the owner draws the line, what is added and [`Finder::query`] in it, and
//! the finder under it only while that field has the keyboard. There the
//! words and the arrows alone choose what Enter adds: a pointer resting on
//! the list lights a row only while neither has, and Enter passes it by.

use crate::text::fuzzy;
use crate::theme::{Theme, size, theme};
use crate::widgets::cursor::Step;
use crate::widgets::field::{FieldEvent, TextField};
use crate::widgets::kit::{self, Kind};
use crate::widgets::pick::{self, Highlight, Pick};
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, Focusable, FontWeight, HighlightStyle,
    InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, StyledText, Subscription, Window, div, prelude::*, px,
};

/// A filter chip's height.
const CHIP: f32 = 22.;

/// One thing the list offers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choice {
    /// What the owner knows it by.
    pub id: SharedString,
    /// Its name, as the row shows it and the search reads it first.
    pub label: String,
    /// Other words the search finds it by (its program, folder, device),
    /// each a field of its own; drawn only where the typed words found it
    /// there, its letters marked.
    pub also: Vec<String>,
    /// A few dim words at the row's end.
    pub detail: Option<String>,
    pub lead: Lead,
    /// The chips it is listed under.
    pub kinds: Vec<&'static str>,
}

/// What stands before a row's name.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Lead {
    #[default]
    None,
    /// The square of the user it runs as.
    User(String),
    /// Something waits there for the user.
    Waiting,
}

/// What the user did in the list.
#[derive(Clone, Debug, PartialEq)]
pub enum FinderEvent {
    /// Took this one: Enter on it, or a click.
    Take(SharedString),
    /// Marked or unmarked this one: Tab on it, or a click on its box.
    Mark(SharedString),
    /// Marked every one shown now.
    MarkAll(Vec<SharedString>),
    /// Enter or Tab with no row lit: the user is done here.
    Leave,
    /// Shift+Tab: to the field before, whatever row is lit.
    Back,
}

pub struct Finder {
    pub query: Entity<TextField>,
    /// The field's words, as last typed.
    words: String,
    choices: Vec<Choice>,
    /// A row above the others, whatever is typed ("New agent…"); on a line,
    /// the last one.
    first: Option<Choice>,
    /// The chips: the kind each narrows to, and its words.
    chips: Vec<(&'static str, &'static str)>,
    chip: Option<&'static str>,
    /// The rows taken or marked, drawn checked.
    chosen: Vec<SharedString>,
    /// Several can be marked.
    several: bool,
    /// The lit row, among the first row and the rows shown. None until
    /// the user typed, moved or pointed: Enter on an untouched list takes
    /// nothing.
    lit: Highlight<SharedString>,
    /// Typed words or an arrow lit the row, not the pointer.
    is_keyed: bool,
    /// The user marked rows since the finder was cleared: while any is
    /// chosen, Enter leaves instead of taking the lit row too.
    marking: bool,
    /// How many rows stand before the list scrolls.
    rows: usize,
    /// The rows' debug selectors start so (`<name>-<id>`).
    name: &'static str,
    /// The list stands only once words are typed or a row is lit: a field
    /// in a form, where the whole list would bury what follows it.
    typed_only: bool,
    /// Its field stands on its owner's line, after what is added there
    /// ([`Finder::line`]).
    on_line: bool,
    /// On a line, those added already, which the list leaves out.
    added: Vec<Choice>,
    _query: Subscription,
}

impl EventEmitter<FinderEvent> for Finder {}

impl Finder {
    pub fn new(name: &'static str, placeholder: &str, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| TextField::new(cx, placeholder));
        let sub = cx.subscribe(&query, |f, _, ev: &FieldEvent, cx| f.field(ev, cx));
        Self {
            query,
            words: String::new(),
            choices: vec![],
            first: None,
            chips: vec![],
            chip: None,
            chosen: vec![],
            several: false,
            lit: Highlight::new(),
            is_keyed: false,
            marking: false,
            rows: 8,
            name,
            typed_only: false,
            on_line: false,
            added: vec![],
            _query: sub,
        }
    }

    /// Several rows can be marked (Tab, or a row's box).
    pub fn several(mut self) -> Self {
        self.several = true;
        self
    }

    /// The list shows only once words are typed or Down lights a row.
    pub fn typed_only(mut self) -> Self {
        self.typed_only = true;
        self
    }

    /// Its field stands on a line its owner draws, after what was added
    /// there: the finder draws only what can still be added, without boxes.
    /// A click adds a row; Enter and Tab add the one typed words or an arrow
    /// lit, and with neither they leave, wherever the pointer rests. Words
    /// that find nothing keep Enter on the line.
    pub fn line(mut self, cx: &mut Context<Self>) -> Self {
        self.query.update(cx, |f, _| f.set_bare());
        self.on_line = true;
        self
    }

    /// At most `rows` rows stand before the list scrolls.
    pub fn rows(mut self, rows: usize) -> Self {
        self.rows = rows;
        self
    }

    /// What the list offers now, what is chosen of it, and the chips
    /// that narrow it. Called as the owner draws, so it never notifies.
    pub fn offer(
        &mut self,
        first: Option<Choice>,
        choices: Vec<Choice>,
        chips: Vec<(&'static str, &'static str)>,
        chosen: Vec<SharedString>,
    ) {
        if self
            .chip
            .is_some_and(|c| !chips.iter().any(|(k, _)| *k == c))
        {
            self.chip = None;
        }
        let is_added = |c: &Choice| self.on_line && chosen.contains(&c.id);
        self.first = first.filter(|c| !is_added(c));
        (self.added, self.choices) = choices.into_iter().partition(is_added);
        self.chips = chips;
        self.chosen = chosen;
    }

    /// Starts again: no words, no chip, nothing lit, from the top.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.put(String::new(), cx);
    }

    /// Starts again with `words` in the field.
    pub fn put(&mut self, words: String, cx: &mut Context<Self>) {
        self.query.update(cx, |f, cx| f.set(&words, false, cx));
        self.is_keyed = !words.trim().is_empty();
        self.words = words;
        self.chip = None;
        self.lit.set(None);
        self.lit.scroll().set_offset(gpui::Point::default());
        self.marking = false;
        cx.notify();
    }

    /// The words in the field, as last typed.
    pub fn words(&self) -> &str {
        self.words.trim()
    }

    /// The ids of the rows drawn, the first row with them, in order.
    fn order(&self) -> Vec<SharedString> {
        let first = self.first.iter().map(|c| c.id.clone());
        let shown = self.shown().into_iter().map(|(c, _)| c.id.clone());
        match self.on_line {
            true => shown.chain(first).collect(),
            false => first.chain(shown).collect(),
        }
    }

    /// Where the lit row rests: on the best match, whichever side of it the
    /// first row stands.
    fn top(&self) -> Option<SharedString> {
        let best = self.shown().first().map(|(c, _)| c.id.clone());
        // On a line, words that find nothing never add the first row.
        if best.is_none() && self.on_line && !self.words().is_empty() {
            return None;
        }
        best.or_else(|| self.first.as_ref().map(|c| c.id.clone()))
    }

    /// The narrowing by chip changed: the best match is lit again, when
    /// a row was lit.
    fn narrowed(&mut self) {
        if self.lit.lit().is_some() {
            let top = self.top();
            self.lit.set(top);
        }
    }

    /// The rows shown, best first, each with the letters that matched in
    /// each of its fields: its name's first, then those of `also`.
    pub fn shown(&self) -> Vec<(&Choice, Vec<Vec<usize>>)> {
        let words = &self.words;
        let kept: Vec<&Choice> = self
            .choices
            .iter()
            .filter(|c| self.chip.is_none_or(|k| c.kinds.contains(&k)))
            .collect();
        let mut found: Vec<(usize, fuzzy::FieldsHit)> = kept
            .iter()
            .enumerate()
            .filter_map(|(i, c)| {
                let fields: Vec<&str> = std::iter::once(c.label.as_str())
                    .chain(c.also.iter().map(String::as_str))
                    .collect();
                fuzzy::find_each_field(words, &fields).map(|h| (i, h))
            })
            .collect();
        found.sort_by_key(|(i, h)| (std::cmp::Reverse(h.score), *i));
        found.into_iter().map(|(i, h)| (kept[i], h.at)).collect()
    }

    /// The id of the lit row: the one lit, while it is shown; else, once
    /// words are typed, the best match.
    fn lit(&self) -> Option<SharedString> {
        let order = self.order();
        match self.lit.lit_in(&order) {
            Some(id) => Some(id.clone()),
            None if !self.words.trim().is_empty() => self.top(),
            None => None,
        }
    }

    /// The row Enter and Tab take: the lit one, but on a line none that the
    /// pointer alone lit.
    fn takes(&self) -> Option<SharedString> {
        self.lit().filter(|_| !self.on_line || self.is_keyed)
    }

    /// What the user did to a row: the pointer lit it, or a click took it.
    fn picked(&mut self, pick: &Pick<SharedString>, cx: &mut Context<Self>) {
        match pick {
            // The lit row is what Enter adds: the pointer does not move it.
            Pick::Point(_) if self.on_line && self.is_keyed && self.lit().is_some() => {}
            Pick::Point(id) => {
                if self.lit.point(id.clone()) {
                    cx.notify();
                }
            }
            Pick::Take(id) => cx.emit(FinderEvent::Take(id.clone())),
            Pick::Act(_) => {}
        }
    }

    fn field(&mut self, ev: &FieldEvent, cx: &mut Context<Self>) {
        if *ev == FieldEvent::Changed {
            self.words = self.query.read(cx).text.clone();
        }
        let order = self.order();
        let first = self.first.as_ref().map(|c| c.id.clone());
        match ev {
            FieldEvent::Changed => {
                self.is_keyed = !self.words().is_empty();
                // Nothing typed on a line lights nothing: Enter leaves it.
                let top = self.top().filter(|_| !self.on_line || self.is_keyed);
                self.lit.set(top);
            }
            FieldEvent::Up | FieldEvent::Down => {
                self.is_keyed = true;
                match self.lit() {
                    Some(at) => {
                        self.lit.set(Some(at));
                        let by = if *ev == FieldEvent::Up { -1 } else { 1 };
                        self.lit.step(&order, Step::By(by));
                    }
                    // The first move lights the row the list rests on.
                    None => {
                        let top = self.top();
                        self.lit.set(top);
                    }
                }
            }
            FieldEvent::Submit => match self.takes() {
                Some(_) if self.marking && !self.chosen.is_empty() => cx.emit(FinderEvent::Leave),
                Some(id) => cx.emit(FinderEvent::Take(id)),
                // Nothing was found to add: the words stay to be mended.
                None if self.on_line && !self.words.trim().is_empty() => {}
                None => cx.emit(FinderEvent::Leave),
            },
            FieldEvent::Tab => {
                match (self.takes()).filter(|id| self.on_line || Some(id) != first.as_ref()) {
                    Some(id) if self.several => {
                        self.marking = true;
                        cx.emit(FinderEvent::Mark(id.clone()));
                        self.lit.set(Some(id));
                        self.lit.step(&order, Step::By(1));
                    }
                    Some(id) => cx.emit(FinderEvent::Take(id)),
                    None => cx.emit(FinderEvent::Leave),
                }
            }
            FieldEvent::TabBack => cx.emit(FinderEvent::Back),
            _ => return,
        }
        cx.notify();
    }

    fn row(
        &self,
        rows: &pick::Rows<SharedString>,
        c: &Choice,
        at: &[Vec<usize>],
        first: bool,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chosen = self.chosen.contains(&c.id);
        let selector = if first {
            format!("{}-first", self.name)
        } else {
            format!("{}-{}", self.name, c.id)
        };
        let id = c.id.clone();
        let mark = cx.listener(move |f: &mut Self, _, _, cx: &mut Context<Self>| {
            cx.stop_propagation();
            f.marking = true;
            cx.emit(FinderEvent::Mark(id.clone()));
        });
        rows.row(c.id.clone())
            .debug_selector(move || selector.clone())
            // Rows keep their height; the list scrolls instead.
            .flex_none()
            .h(px(size::ROW))
            .pl(px(6.))
            .pr(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(size::RADIUS))
            // Taken or marked: the chosen look of every list's row; the
            // lit row's fill is the pick list's.
            .when(chosen && !rows.is_lit(&c.id), |d| d.bg(t.raised))
            .when(self.several && !first, |d| {
                d.child(
                    kit::tick(t, chosen)
                        .id(SharedString::from(format!("{}-mark-{}", self.name, c.id)))
                        .debug_selector({
                            let s = format!("{}-mark-{}", self.name, c.id);
                            move || s.clone()
                        })
                        .on_click(mark),
                )
            })
            .map(|d| match &c.lead {
                Lead::None => d,
                Lead::User(u) => d.child(kit::user_square(t, u)),
                Lead::Waiting => d.child(kit::waiting_dot(t)),
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .when(first, |d| d.text_color(t.text2))
                    .when(chosen, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .child(marked_letters(&c.label, at.first().map_or(&[], |a| a), t)),
            )
            .children(found_by(c, at, t))
            .into_any_element()
    }
}

/// What a row says at its end, each with its letters marked: the other
/// fields the typed words found it by, then its detail, marked too where
/// it is one of them.
fn row_end<'a>(c: &'a Choice, at: &'a [Vec<usize>]) -> Vec<(&'a str, &'a [usize])> {
    let mut detail: Option<(&str, &[usize])> = c.detail.as_deref().map(|d| (d, &[][..]));
    let mut out = vec![];
    for (field, marks) in c.also.iter().zip(at.iter().skip(1)) {
        if marks.is_empty() {
            continue;
        }
        match detail {
            Some((words, _)) if words == field => detail = Some((words, marks)),
            _ => out.push((field.as_str(), marks.as_slice())),
        }
    }
    out.extend(detail);
    out
}

fn found_by(c: &Choice, at: &[Vec<usize>], t: &Theme) -> Vec<AnyElement> {
    row_end(c, at)
        .into_iter()
        .map(|(words, marks)| {
            div()
                .flex_none()
                .max_w(px(size::FINDER_FOUND_BY))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(size::SMALL))
                .text_color(t.dim)
                .child(marked_letters(words, marks, t))
                .into_any_element()
        })
        .collect()
}

/// `label` with the letters at `at` (character indices) in the accent.
pub fn marked_letters(label: &str, at: &[usize], t: &Theme) -> StyledText {
    let mut ranges = vec![];
    for (i, (b, ch)) in label.char_indices().enumerate() {
        if at.contains(&i) {
            ranges.push((
                b..b + ch.len_utf8(),
                HighlightStyle {
                    color: Some(t.accent),
                    font_weight: Some(FontWeight::BOLD),
                    ..Default::default()
                },
            ));
        }
    }
    StyledText::new(label.to_string()).with_highlights(ranges)
}

impl Render for Finder {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let shown: Vec<(Choice, Vec<Vec<usize>>)> = self
            .shown()
            .into_iter()
            .map(|(c, at)| (c.clone(), at))
            .collect();
        let words = self.words.clone();
        let rows = self
            .lit
            .rows(
                format!("{}-rows", self.name),
                cx,
                cx.listener(|f, pick, _, cx| f.picked(pick, cx)),
            )
            // Lit as Enter would take it: the best match once words are typed.
            .lit(self.lit())
            .keeps(&self.query.read(cx).focus_handle(cx));
        let mut list = rows
            .scroll()
            .debug_selector({
                let s = format!("{}-list", self.name);
                move || s.clone()
            })
            // On a line it gives way to the room its owner has for it.
            .map(|d| match self.on_line {
                true => d.flex_initial().min_h(px(size::ROW)),
                false => d.flex_none(),
            })
            // Whole rows, so the last one shown is never cut through.
            .max_h(px(self.rows as f32 * size::ROW));
        let first = self.first.clone();
        let mut first = first.map(|first| self.row(&rows, &first, &[], true, &t, cx));
        if !self.on_line {
            list = list.children(first.take());
        }
        for (c, at) in &shown {
            list = list.child(self.row(&rows, c, at, false, &t, cx));
        }
        list = list.children(first);
        // The chips, each with how many it holds; only when one of them
        // tells some rows from the others.
        let counts: Vec<usize> = self
            .chips
            .iter()
            .map(|(k, _)| self.choices.iter().filter(|c| c.kinds.contains(k)).count())
            .collect();
        let chips = counts
            .iter()
            .any(|n| *n > 0 && *n < self.choices.len())
            .then(|| {
                let mut row = div().flex().flex_wrap().items_center().gap(px(4.));
                let chip = |id: &'static str, words: String, on: bool, t: &Theme| {
                    div()
                        .id(SharedString::from(format!("{}-chip-{id}", self.name)))
                        .debug_selector({
                            let s = format!("{}-chip-{id}", self.name);
                            move || s.clone()
                        })
                        .h(px(CHIP))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .rounded_full()
                        .border_1()
                        .text_size(px(size::SMALL))
                        .cursor_pointer()
                        .when(on, |d| {
                            d.bg(t.accent_light())
                                .border_color(t.accent)
                                .text_color(t.text)
                        })
                        .when(!on, |d| {
                            d.border_color(t.divider)
                                .text_color(t.text2)
                                .hover(|d| d.text_color(t.text))
                        })
                        .child(words)
                };
                row = row.child(chip("all", "All".into(), self.chip.is_none(), &t).on_click(
                    cx.listener(|f, _, _, cx| {
                        f.chip = None;
                        f.narrowed();
                        cx.notify();
                    }),
                ));
                for ((kind, words), n) in self.chips.clone().into_iter().zip(counts) {
                    if n == 0 {
                        continue;
                    }
                    row = row.child(
                        chip(kind, format!("{words} {n}"), self.chip == Some(kind), &t).on_click(
                            cx.listener(move |f, _, _, cx| {
                                f.chip = if f.chip == Some(kind) {
                                    None
                                } else {
                                    Some(kind)
                                };
                                f.narrowed();
                                cx.notify();
                            }),
                        ),
                    );
                }
                row
            });
        // Narrowed, every row shown can be marked at once.
        let narrowed = !words.trim().is_empty() || self.chip.is_some();
        let all: Vec<SharedString> = shown.iter().map(|(c, _)| c.id.clone()).collect();
        let mark_all = ((self.several || self.on_line) && narrowed && all.len() > 1).then(|| {
            let verb = if self.on_line { "Add" } else { "Mark" };
            kit::button(
                &t,
                (self.name, usize::MAX - 1),
                format!("{verb} all {}", all.len()),
                Kind::Quiet,
            )
            .debug_selector({
                let s = format!("{}-mark-all", self.name);
                move || s.clone()
            })
            .on_click(cx.listener(move |f, _, _, cx| {
                f.marking = true;
                cx.emit(FinderEvent::MarkAll(all.clone()));
            }))
        });
        let nothing = (shown.is_empty() && !words.trim().is_empty()).then(|| {
            let has_it = |c: &Choice| fuzzy::find(&words, &c.label).is_some();
            let said = match self.added.iter().find(|c| has_it(c)) {
                Some(added) => format!("{} is added already", added.label),
                // The first row stands there, and it is what they say.
                None if self.first.as_ref().is_some_and(has_it) => return None,
                None => format!("Nothing here matches “{}”", words.trim()),
            };
            let note = kit::note(&t, said, Some(t.dim));
            Some(note.px(px(8.)).py(px(4.)))
        });
        let listed = !self.typed_only || !words.trim().is_empty() || self.lit().is_some();
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .when(self.on_line, |d| d.min_h_0())
            .when(!self.on_line, |d| d.child(self.query.clone()))
            .when(chips.is_some() || mark_all.is_some(), |d| {
                d.child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .map(|d| match self.on_line {
                            // Cut to its first line before the rows are.
                            true => d.flex_shrink(1000.).min_h(px(CHIP)).overflow_hidden(),
                            false => d.items_center(),
                        })
                        .child(div().flex_1().children(chips))
                        .children(mark_all),
                )
            })
            .when(listed, |d| d.child(list))
            .children(nothing.flatten())
    }
}

/// The marks after `ev`, for an owner that keeps them as the finder's ids.
pub fn marks_after(ev: &FinderEvent, marked: &mut Vec<SharedString>) {
    match ev {
        FinderEvent::Take(_) | FinderEvent::Leave | FinderEvent::Back => {}
        FinderEvent::Mark(id) => {
            if let Some(i) = marked.iter().position(|m| m == id) {
                marked.remove(i);
            } else {
                marked.push(id.clone());
            }
        }
        FinderEvent::MarkAll(ids) => {
            for id in ids {
                if !marked.contains(id) {
                    marked.push(id.clone());
                }
            }
        }
    }
}

/// The finder's field has the keyboard.
pub fn focus(finder: &Entity<Finder>, window: &mut Window, cx: &mut App) {
    let q = finder.read(cx).query.clone();
    crate::widgets::field::focus(&q, window, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_found_by_another_field_shows_it_marked() {
        let c = Choice {
            label: "api-tests".into(),
            also: vec!["claude".into(), "harbour".into(), "box".into()],
            detail: Some("claude".into()),
            ..Default::default()
        };
        let none: Vec<usize> = vec![];
        // Found by its name: the detail alone, unmarked.
        let at = vec![vec![0], none.clone(), none.clone(), none.clone()];
        assert_eq!(row_end(&c, &at), vec![("claude", &[][..])]);
        // Found by its folder: the folder, marked, before the detail.
        let at = vec![none.clone(), none.clone(), vec![0, 2], none.clone()];
        assert_eq!(
            row_end(&c, &at),
            vec![("harbour", &[0, 2][..]), ("claude", &[][..])]
        );
        // Found by its program, which the detail says: the detail marked.
        let at = vec![none.clone(), vec![0, 1], none.clone(), none];
        assert_eq!(row_end(&c, &at), vec![("claude", &[0, 1][..])]);
    }

    /// Enter takes the lit row, even beside one already chosen (the session
    /// Send was aimed at); once the user has marked rows, it is done
    /// marking and takes no more.
    #[gpui::test]
    fn enter_after_marking_leaves_instead_of_taking(cx: &mut gpui::TestAppContext) {
        use std::{cell::RefCell, rc::Rc};
        cx.update(|cx| cx.set_global(crate::theme::Theme::default()));
        let (f, cx) = cx.add_window_view(|_, cx| Finder::new("t", "", cx).several());
        let heard = Rc::new(RefCell::new(Vec::new()));
        let into = heard.clone();
        cx.update(|_, cx| {
            cx.subscribe(&f, move |_, ev: &FinderEvent, _| {
                into.borrow_mut().push(ev.clone())
            })
            .detach()
        });
        let row = |id: &str| Choice {
            id: id.to_string().into(),
            label: id.into(),
            ..Default::default()
        };
        let offer = |f: &mut Finder, chosen: &[&str]| {
            let chosen = chosen.iter().map(|c| c.to_string().into()).collect();
            f.offer(None, vec![row("a"), row("b"), row("c")], vec![], chosen);
        };
        let last = |heard: &Rc<RefCell<Vec<FinderEvent>>>| heard.borrow().last().cloned();
        f.update(cx, |f, cx| {
            offer(f, &["c"]);
            f.field(&FieldEvent::Down, cx);
            f.field(&FieldEvent::Submit, cx);
        });
        cx.run_until_parked();
        assert_eq!(last(&heard), Some(FinderEvent::Take("a".into())));
        f.update(cx, |f, cx| {
            f.clear(cx);
            offer(f, &["c"]);
            f.field(&FieldEvent::Down, cx);
            f.field(&FieldEvent::Tab, cx);
            offer(f, &["a", "c"]);
            f.field(&FieldEvent::Submit, cx);
            // Shift+Tab marks nothing, whatever row is lit.
            f.field(&FieldEvent::TabBack, cx);
        });
        cx.run_until_parked();
        assert_eq!(
            heard.borrow()[1..],
            [
                FinderEvent::Mark("a".into()),
                FinderEvent::Leave,
                FinderEvent::Back
            ]
        );
    }

    /// On a line, a row the pointer lit is not what Enter and Tab add: with
    /// nothing typed they leave, and else they take what the words or an
    /// arrow lit.
    #[gpui::test]
    fn on_a_line_the_pointer_does_not_choose_what_enter_adds(cx: &mut gpui::TestAppContext) {
        use std::{cell::RefCell, rc::Rc};
        cx.update(|cx| cx.set_global(crate::theme::Theme::default()));
        let (f, cx) = cx.add_window_view(|_, cx| Finder::new("t", "", cx).line(cx));
        let heard = Rc::new(RefCell::new(Vec::new()));
        let into = heard.clone();
        cx.update(|_, cx| {
            cx.subscribe(&f, move |_, ev: &FinderEvent, _| {
                into.borrow_mut().push(ev.clone())
            })
            .detach()
        });
        let row = |id: &str| Choice {
            id: id.to_string().into(),
            label: id.into(),
            ..Default::default()
        };
        let take = |id: &str| FinderEvent::Take(id.to_string().into());
        let typed = |f: &mut Finder, words: &str, cx: &mut Context<Finder>| {
            f.query.update(cx, |q, cx| q.set(words, false, cx));
            f.field(&FieldEvent::Changed, cx);
        };
        let point = |f: &mut Finder, id: &str, cx: &mut Context<Finder>| {
            f.picked(&Pick::Point(id.to_string().into()), cx)
        };
        f.update(cx, |f, cx| {
            let rows = vec![row("ant"), row("bee"), row("beetle")];
            f.offer(Some(row("new")), rows, vec![], vec![]);
            assert_eq!(f.order().last().unwrap(), "new", "the first row is last");
            for ev in [FieldEvent::Submit, FieldEvent::Tab] {
                point(f, "bee", cx);
                f.field(&ev, cx);
            }
            // An arrow goes on from there, and now Enter takes it.
            f.field(&FieldEvent::Down, cx);
            point(f, "ant", cx);
            f.field(&FieldEvent::Submit, cx);
            f.clear(cx);
            typed(f, "bee", cx);
            point(f, "beetle", cx);
            f.field(&FieldEvent::Tab, cx);
            // The words taken back, nothing is typed again.
            typed(f, "", cx);
            f.field(&FieldEvent::Submit, cx);
            // Words that find nothing do not add the new one.
            typed(f, "zz", cx);
            f.field(&FieldEvent::Submit, cx);
        });
        cx.run_until_parked();
        let leave = FinderEvent::Leave;
        assert_eq!(
            *heard.borrow(),
            [
                leave.clone(),
                leave.clone(),
                take("beetle"),
                take("bee"),
                leave
            ]
        );
    }
}
