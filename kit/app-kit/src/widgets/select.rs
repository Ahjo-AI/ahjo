//! Selectable prose: the texts of a column, drawn with the selection laid
//! behind their runs and kept from one frame to the next so a press, a drag
//! or a release can find the byte under the pointer.
//!
//! Only a text that was drawn is ever looked up. A caller may build a text
//! and not draw it (a parent that drops it, a list that measures an item
//! and does not show it): it is passed over, never read for its place
//! (ahjo-ised: such a text took the Desk down on the next mouse move).
//!
//! [`label`] is one such text standing alone, with its own state: any
//! words a person might copy (an error, an id, a path, a status line)
//! where no column of prose holds them.
//!
//! One selection shows in a window at a time: a press that selects lets
//! the one before it go ([`track`]). Ctrl+C copies a loose one (a label,
//! the notices) through `frame::copy_key`; a column copies its own.
//!
//! A press selects from where it lands, a double press the word there and
//! a triple press the whole text. A text drawn with [`Selectable::linked`]
//! shows its web addresses as links that open in the browser.

use super::document::Document;
use crate::menu::MenuRow;
use crate::text::text_select::{self, Piece, Selection, Spot};
use gpui::{
    AnyElement, App, ClipboardItem, ElementId, EntityId, FocusHandle, HighlightStyle, Hsla,
    InteractiveElement, InteractiveText, IntoElement, MouseButton, ParentElement, Pixels, Point,
    RenderOnce, SharedString, Styled, StyledText, TextLayout, UnderlineStyle, Window, point, px,
};
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

/// How far the pointer moves from the press before it selects, so a click
/// that wobbles still follows its link.
pub(super) const SLOP: f32 = 3.;

#[derive(Default)]
pub struct Selectable {
    pub selection: Selection,
    texts: Vec<Laid>,
    /// Where the button went down, until the pointer leaves its slop.
    pressed: Option<Point<Pixels>>,
    /// Still a drag when the pointer comes back to the same letter.
    dragged: bool,
    /// A press in a padded group, on its way up to the column.
    padding: Option<Spot>,
    /// A press away from every text selects nothing, so a column whose
    /// texts stand among buttons and fields leaves their presses to them.
    pub on_text_only: bool,
    /// What a link's own listeners read between frames.
    shared: Rc<Shared>,
    /// It stands on its own (a label, the notices), and Ctrl+C reaches it
    /// through the frame rather than through a page's keys.
    pub loose: bool,
    /// Where its words take the keyboard, for one that stands on its own:
    /// Ctrl+C copies them only while the keyboard is there, so in a
    /// terminal, a field or an editor it is always theirs ([`keyboard_on`]).
    pub focus: Vec<FocusHandle>,
    /// The texts of the frame before, in order: a selected text that
    /// comes back with other words lets its selection go, as its places
    /// no longer hold them.
    before: Vec<String>,
}

/// One of the column's texts as drawn this frame.
struct Laid {
    layout: TextLayout,
    piece: Piece,
    /// The web addresses in it, where they are.
    links: Vec<Range<usize>>,
}

#[derive(Default)]
struct Shared {
    /// The link under the pointer: its text and its number there.
    hover: Cell<Option<(usize, usize)>>,
    /// Something is selected: a release on a link then ends a drag, not a
    /// click.
    selected: Cell<bool>,
}

impl Selectable {
    /// A column whose presses select only on its texts.
    pub fn on_text_only() -> Self {
        Self {
            on_text_only: true,
            ..Self::default()
        }
    }

    /// Texts standing on their own, outside any page's keys ([`label`],
    /// the notices): presses select only on them.
    pub fn loose() -> Self {
        Self {
            on_text_only: true,
            loose: true,
            focus: Vec::new(),
            ..Self::default()
        }
    }

    /// A new frame: its texts follow, each found once it is drawn.
    pub fn begin(&mut self) {
        self.padding = None;
        self.before = self.texts.drain(..).map(|l| l.piece.text).collect();
    }

    /// The column's next text, `sep` after the one before it when copied,
    /// with the selected part marked.
    pub fn text(
        &mut self,
        text: String,
        styles: Vec<(Range<usize>, HighlightStyle)>,
        sep: &'static str,
        mark: Hsla,
    ) -> StyledText {
        self.push(text, styles, vec![], sep, mark)
    }

    /// [`Self::text`] with its web addresses drawn as links in `ink`,
    /// underlined under the pointer, opened in the browser by a click.
    /// `styles` must not overlap.
    pub fn linked(
        &mut self,
        text: impl Into<String>,
        styles: Vec<(Range<usize>, HighlightStyle)>,
        sep: &'static str,
        mark: Hsla,
        ink: Hsla,
    ) -> AnyElement {
        let text = text.into();
        let links = super::markdown::urls(&text);
        if links.is_empty() {
            return self.text(text, styles, sep, mark).into_any_element();
        }
        let i = self.texts.len();
        let hovered = self.shared.hover.get().filter(|(at, _)| *at == i);
        let link_styles = links.iter().enumerate().map(|(n, r)| {
            let link = HighlightStyle {
                color: Some(ink),
                underline: (hovered == Some((i, n))).then_some(UnderlineStyle {
                    color: Some(ink),
                    thickness: px(1.),
                    wavy: false,
                }),
                ..Default::default()
            };
            (r.clone(), link)
        });
        let styles = layered(styles, link_styles.collect());
        let urls: Vec<String> = links.iter().map(|r| text[r.clone()].to_string()).collect();
        let styled = self.push(text, styles, links.clone(), sep, mark);
        let shared = self.shared.clone();
        // The pointer's way on and off a link is followed by `track`, which
        // sees it leave the text too.
        InteractiveText::new(ElementId::Name(format!("select-text-{i}").into()), styled)
            .on_click(links, move |n, _, cx| {
                // A drag that selected words is not a click on a link.
                if !shared.selected.get()
                    && let Some(url) = urls.get(n)
                {
                    cx.open_url(url);
                }
            })
            .into_any_element()
    }

    fn push(
        &mut self,
        text: String,
        styles: Vec<(Range<usize>, HighlightStyle)>,
        links: Vec<Range<usize>>,
        sep: &'static str,
        mark: Hsla,
    ) -> StyledText {
        let i = self.texts.len();
        if self.selection.within(i, &text).is_some() && self.before.get(i) != Some(&text) {
            self.selection.clear();
            self.sync();
        }
        let styles = match self.selection.within(i, &text) {
            Some(r) if !r.is_empty() => text_select::overlay(&styles, r, |s| HighlightStyle {
                background_color: Some(mark),
                ..s
            }),
            _ => styles,
        };
        let styled = StyledText::new(text.clone()).with_highlights(styles);
        self.texts.push(Laid {
            layout: styled.layout().clone(),
            piece: Piece { text, sep },
            links,
        });
        styled
    }

    /// The left button went down at `p`, the `clicks`th press in a row;
    /// whether the selection changed.
    pub fn press(&mut self, p: Point<Pixels>, shift: bool, clicks: usize) -> bool {
        self.dragged = false;
        let at = if self.on_text_only {
            self.padding.take().or_else(|| self.on_text(p))
        } else {
            self.hit(p)
        };
        let Some(at) = at else {
            let had = !self.selection.is_empty();
            self.selection.clear();
            self.sync();
            return had;
        };
        self.pressed = None;
        if shift {
            self.selection.extend(at);
        } else if clicks >= 2 {
            let text = &self.texts[at.text].piece.text;
            let r = if clicks == 2 {
                text_select::word_at(text, at.at)
            } else {
                0..text.len()
            };
            self.selection.span(at.text, r.start, r.end);
        } else {
            self.selection.press(at);
            self.pressed = Some(p);
        }
        self.sync();
        true
    }

    /// The pointer moved to `p` with the button held; whether the
    /// selection changed.
    pub fn drag(&mut self, p: Point<Pixels>) -> bool {
        if !self.selection.dragging {
            return false;
        }
        if let Some(from) = self.pressed {
            let (dx, dy) = (p.x - from.x, p.y - from.y);
            if dx.abs() < px(SLOP) && dy.abs() < px(SLOP) {
                return false;
            }
            self.pressed = None;
        }
        let moved = self.hit(p).is_some_and(|at| self.selection.drag(at));
        self.dragged |= !self.selection.is_empty();
        self.sync();
        moved
    }

    /// The button is let go: the selected words if a press selected any.
    pub fn release(&mut self) -> Option<String> {
        self.pressed = None;
        self.selection.release().then(|| self.copied()).flatten()
    }

    /// Nothing is selected any more.
    pub fn clear(&mut self) {
        self.selection.clear();
        self.sync();
    }

    /// The selected words, each text after its separator.
    pub fn copied(&self) -> Option<String> {
        let pieces: Vec<Piece> = self.texts.iter().map(|l| l.piece.clone()).collect();
        self.selection.copied(&pieces)
    }

    /// The whole of the text under `p`, if one is there.
    pub fn text_at(&self, p: Point<Pixels>) -> Option<String> {
        let at = self.on_text(p)?;
        Some(self.texts[at.text].piece.text.clone())
    }

    /// The text under `p`, whole, and the byte of it that is there.
    pub fn spot_at(&self, p: Point<Pixels>) -> Option<(String, usize)> {
        let at = self.on_text(p)?;
        Some((self.texts[at.text].piece.text.clone(), at.at))
    }

    /// The web address under `p`, if a link is there.
    pub fn link_at(&self, p: Point<Pixels>) -> Option<String> {
        let (i, n) = self.link_under(p)?;
        let laid = &self.texts[i];
        Some(laid.piece.text[laid.links[n].clone()].to_string())
    }

    /// The pointer is at `p`: whether that moved it onto or off a link,
    /// which is underlined while it is there.
    pub fn hover(&mut self, p: Point<Pixels>) -> bool {
        let now = self.link_under(p);
        self.shared.hover.replace(now) != now
    }

    /// The link under `p`: its text and its number there.
    fn link_under(&self, p: Point<Pixels>) -> Option<(usize, usize)> {
        let at = self.on_text(p)?;
        let n = self.texts[at.text]
            .links
            .iter()
            .position(|r| r.contains(&at.at))?;
        Some((at.text, n))
    }

    /// A click let go at `p` is the column's, not what holds the text
    /// there: it ended a selection, or it is on a link.
    pub fn claims(&self, p: Point<Pixels>) -> bool {
        self.dragged || !self.selection.is_empty() || self.link_at(p).is_some()
    }

    /// Where `words` stand in the first text holding them, as last laid
    /// out: the middle of their first line's height at their start and at
    /// their end, for a test to point at them.
    pub fn where_is(&self, words: &str) -> Option<(Point<Pixels>, Point<Pixels>)> {
        let (_, laid, _) = self
            .placed()
            .find(|(_, l, _)| l.piece.text.contains(words))?;
        let start = laid.piece.text.find(words)?;
        let half = point(px(0.), laid.layout.line_height() / 2.);
        let at = |i: usize| laid.layout.position_for_index(i).map(|p| p + half);
        Some((at(start)?, at(start + words.len())?))
    }

    fn sync(&self) {
        self.shared
            .selected
            .set(self.dragged || !self.selection.is_empty());
    }

    /// The texts drawn this frame, each with its number and where it is:
    /// the only ones a lookup reads.
    fn placed(&self) -> impl Iterator<Item = (usize, &Laid, gpui::Bounds<Pixels>)> {
        self.texts
            .iter()
            .enumerate()
            .filter_map(|(i, l)| l.layout.placed_bounds().map(|b| (i, l, b)))
    }

    /// The spot under `p` when `p` is on one of the texts.
    fn on_text(&self, p: Point<Pixels>) -> Option<Spot> {
        let (i, laid, _) = self.placed().find(|(_, _, b)| b.contains(&p))?;
        let at = index(&laid.layout, &laid.piece.text, p);
        Some(Spot { text: i, at })
    }

    /// The spot under `p`, or the nearest: past a text's foot its end,
    /// beside a line that line's nearest end, above the column its start.
    fn hit(&self, p: Point<Pixels>) -> Option<Spot> {
        let first = self.placed().next()?.0;
        if let Some(at) = self.on_text(p) {
            return Some(at);
        }
        let above = self.placed().filter(|(_, _, b)| b.top() <= p.y).last();
        let Some((i, laid, b)) = above else {
            return Some(Spot { text: first, at: 0 });
        };
        let at = if p.y >= b.bottom() {
            laid.layout.len()
        } else {
            let x = p.x.clamp(b.left(), b.right() - px(1.));
            index(&laid.layout, &laid.piece.text, point(x, p.y))
        };
        Some(Spot { text: i, at })
    }
}

/// Let a drag start in the padding of this group of texts, even in an
/// `on_text_only` column. A press above the first line starts there,
/// not at the end of the text before the group.
pub fn padded<E: InteractiveElement>(
    select: &Rc<RefCell<Selectable>>,
    build: impl FnOnce() -> E,
) -> E {
    let first = select.borrow().texts.len();
    let el = build();
    let group = first..select.borrow().texts.len();
    let select = select.clone();
    el.on_mouse_down(MouseButton::Left, move |e, _, _| {
        let mut s = select.borrow_mut();
        let Some(first) = s
            .placed()
            .find(|(i, _, _)| group.contains(i))
            .map(|(i, _, _)| i)
        else {
            return;
        };
        s.padding = s.hit(e.position).map(|at| {
            if at.text < first {
                Spot { text: first, at: 0 }
            } else {
                at
            }
        });
    })
}

/// `styles` with `over` laid on top: where they meet, `over` wins what it
/// sets. Both sorted and apart within themselves.
fn layered(
    styles: Vec<(Range<usize>, HighlightStyle)>,
    over: Vec<(Range<usize>, HighlightStyle)>,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut out = styles;
    for (r, s) in over {
        out = text_select::overlay(&out, r, |under| under.highlight(s));
    }
    out
}

/// The mouse on `el`, the area a column of selectable texts scrolls in: a
/// press starts a selection where it lands (Shift extends the one there
/// is; a double press takes the word, a triple the whole text), a drag
/// moves its head, and a release hands what a press selected to
/// `released` (a page copies it when Copy on select is on, as the terminals
/// do). `owner` is the view that draws the column.
pub fn track<E: InteractiveElement>(
    el: E,
    select: &Rc<RefCell<Selectable>>,
    owner: EntityId,
    released: impl Fn(String, &mut App) + 'static,
) -> E {
    let (down, moved, up, out) = (
        select.clone(),
        select.clone(),
        select.clone(),
        select.clone(),
    );
    let released = Rc::new(move |s: &RefCell<Selectable>, cx: &mut App| {
        let Some(text) = s.borrow_mut().release() else {
            return;
        };
        released(text, cx);
    });
    let released_out = released.clone();
    el.on_mouse_down(MouseButton::Left, move |e, _, cx| {
        let changed = down
            .borrow_mut()
            .press(e.position, e.modifiers.shift, e.click_count);
        let selecting = {
            let s = down.borrow();
            s.selection.dragging || !s.selection.is_empty()
        };
        if selecting {
            claim(&down, owner, cx);
        }
        if changed {
            cx.notify(owner);
        }
    })
    .on_mouse_move(move |e, _, cx| {
        let mut s = moved.borrow_mut();
        let changed = if e.pressed_button == Some(MouseButton::Left) {
            s.drag(e.position)
        } else {
            s.hover(e.position)
        };
        if changed {
            cx.notify(owner);
        }
    })
    .on_mouse_up(MouseButton::Left, move |_, _, cx| released(&up, cx))
    .on_mouse_up_out(MouseButton::Left, move |_, _, cx| released_out(&out, cx))
}

/// The selection shown in the window now.
#[derive(Default)]
struct Current(Option<Holder>);

/// What has a selection: a column and who draws it, or a document.
#[derive(Clone)]
pub(super) enum Holder {
    Column(std::rc::Weak<RefCell<Selectable>>, EntityId),
    Document(gpui::WeakEntity<Document>),
}

impl gpui::Global for Current {}

fn claim(select: &Rc<RefCell<Selectable>>, owner: EntityId, cx: &mut App) {
    take(Holder::Column(Rc::downgrade(select), owner), cx);
}

/// `now` begins a selection: the one shown before it, elsewhere, lets go,
/// so one selection shows at a time and Ctrl+C means it.
pub(super) fn take(now: Holder, cx: &mut App) {
    let before = cx.default_global::<Current>().0.replace(now.clone());
    match (before, now) {
        (Some(Holder::Column(before, _)), Holder::Column(now, _)) if before.ptr_eq(&now) => {}
        (Some(Holder::Document(before)), Holder::Document(now)) if before == now => {}
        (Some(Holder::Column(before, by)), _) => {
            if let Some(before) = before.upgrade()
                && !before.borrow().selection.is_empty()
            {
                before.borrow_mut().clear();
                cx.notify(by);
            }
        }
        (Some(Holder::Document(before)), _) => {
            let _ = before.update(cx, |d, cx| d.let_go(cx));
        }
        (None, _) => {}
    }
}

/// Ctrl+C for a loose selection ([`label`]): its words are copied. False
/// when the selection shown is a column's or there is none, so the key
/// goes on.
pub fn copy_loose(window: &Window, cx: &mut App) -> bool {
    let Some(Holder::Column(select, _)) = cx.try_global::<Current>().and_then(|c| c.0.clone())
    else {
        return false;
    };
    let Some(select) = select.upgrade() else {
        return false;
    };
    let words = {
        let s = select.borrow();
        if !s.loose || !keyboard_on(&s, window, cx) {
            return false;
        }
        s.copied()
    };
    match words {
        Some(words) => {
            copy(words, cx);
            true
        }
        None => false,
    }
}

/// The keyboard is on these words: a press on them took it, and nothing
/// (a terminal, a field, a chord) has taken it since.
pub fn keyboard_on(select: &Selectable, window: &Window, cx: &App) -> bool {
    window
        .focused(cx)
        .is_some_and(|focused| select.focus.contains(&focused))
}

/// Words a person might copy, standing on their own: an error, an id, a
/// path, a status line. They take the mouse as prose does (a drag selects,
/// a double press a word, a triple press all), Ctrl+C copies them
/// ([`copy_loose`]), a right click opens [`copy_menu`], and a press
/// anywhere else lets them go. `id` keeps the selection from one frame to
/// the next: it is unique among the labels under the same nearest element
/// with an id, or two labels share one selection (a list's index, or the
/// words themselves, makes it so). The words take the colour
/// and size of what holds them; use it where a page drew the text as a
/// plain child, never on a control.
pub fn label(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Label {
    Label {
        id: id.into(),
        text: text.into(),
    }
}

/// A [`label`] keyed by its own words: for a value whose text is what it
/// is (a path, an id, a version, a state), where nothing else names it.
/// Two equal words under one element with an id share their selection.
pub fn words(text: impl Into<SharedString>) -> Label {
    let text: SharedString = text.into();
    label(text.clone(), text)
}

/// See [`label`].
#[derive(IntoElement)]
pub struct Label {
    id: ElementId,
    text: SharedString,
}

impl RenderOnce for Label {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, cx| {
            let mut select = Selectable::loose();
            select.focus.push(cx.focus_handle());
            Rc::new(RefCell::new(select))
        });
        let select = state.read(cx).clone();
        let focus = select.borrow().focus[0].clone();
        let owner = state.entity_id();
        let mark = crate::theme::theme(cx).selection;
        let words = {
            let mut s = select.borrow_mut();
            s.begin();
            s.text(self.text.to_string(), vec![], "", mark)
        };
        let (out, menu) = (select.clone(), select.clone());
        let named = format!("label-{}", self.id);
        let el = gpui::div()
            .id(self.id)
            .debug_selector(move || named)
            .cursor_text()
            .track_focus(&focus)
            .child(words)
            .on_mouse_down_out(move |_, _, cx| {
                if !out.borrow().selection.is_empty() {
                    out.borrow_mut().clear();
                    cx.notify(owner);
                }
            });
        track(el, &select, owner, |_, _| {})
            .on_mouse_down(MouseButton::Right, move |e, window, cx| {
                copy_menu(&menu, e.position, window, cx)
            })
    }
}

/// The right-click menu of selectable words, as Desk's prose has it:
/// Copy for what is selected, and Copy these words for the whole text
/// under the pointer. Opened on the window's frame; nothing when there is
/// nothing to copy.
pub fn copy_menu(select: &RefCell<Selectable>, at: Point<Pixels>, window: &Window, cx: &mut App) {
    let s = select.borrow();
    let mut rows = vec![];
    if let Some(words) = s.copied() {
        rows.push(MenuRow::new("Copy", move |_, cx| copy(words.clone(), cx)).chord("Ctrl C"));
    }
    if let Some(whole) = s.text_at(at) {
        rows.push(MenuRow::new("Copy these words", move |_, cx| {
            copy(whole.clone(), cx)
        }));
    }
    drop(s);
    let Some(frame) = crate::frame::of(window, cx) else {
        return;
    };
    if rows.is_empty() {
        return;
    }
    cx.stop_propagation();
    frame.update(cx, |f, cx| {
        f.menu_on("words", rows, crate::popup::Spot::point(at), false, cx)
    });
}

/// Puts text on the clipboard: Windows programs expect CRLF between lines
/// (Notepad, Outlook and Windows Terminal copy so); elsewhere LF stays.
pub fn copy(text: String, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(copied(text)));
}

fn copied(text: String) -> String {
    if cfg!(windows) {
        text.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        text
    }
}

/// The byte nearest `p` in a laid-out text: past a glyph's middle, the
/// boundary after it.
pub(super) fn index(layout: &TextLayout, text: &str, p: Point<Pixels>) -> usize {
    let at = match layout.index_for_position(p) {
        Ok(at) => at,
        Err(at) => return at,
    };
    let Some(c) = text.get(at..).and_then(|s| s.chars().next()) else {
        return at;
    };
    let next = at + c.len_utf8();
    match (
        layout.position_for_index(at),
        layout.position_for_index(next),
    ) {
        (Some(a), Some(b)) if a.y == b.y && p.x > a.x + (b.x - a.x) / 2. => next,
        _ => at,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, Modifiers, ParentElement, Render, Styled, VisualTestContext, Window, div};

    /// A column that builds three texts and draws only the first and last:
    /// the middle one is dropped, as a parent that leaves out a child does.
    struct Column {
        select: Rc<RefCell<Selectable>>,
    }

    impl Render for Column {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let mark = crate::theme::Theme::default().selection;
            let mut s = self.select.borrow_mut();
            s.begin();
            let first = s.text("drawn first".into(), vec![], "\n", mark);
            let _dropped = s.text("built and never drawn".into(), vec![], "\n", mark);
            let last = s.linked("drawn last https://example.org", vec![], "\n", mark, mark);
            drop(s);
            track(
                div().id("column").size_full().flex().flex_col(),
                &self.select,
                cx.entity_id(),
                |_, _| {},
            )
            .child(div().h(px(40.)).child(first))
            .child(div().h(px(40.)).child(last))
        }
    }

    /// A text that is built but not drawn is passed over: the pointer
    /// moving, pressing and dragging over the column finds the drawn ones
    /// and never reads where the other one is (ahjo-ised).
    #[gpui::test]
    fn a_text_built_and_not_drawn_is_passed_over(cx: &mut gpui::TestAppContext) {
        let select = Rc::new(RefCell::new(Selectable::default()));
        let view = select.clone();
        let (_, cx): (_, &mut VisualTestContext) =
            cx.add_window_view(move |_, _| Column { select: view });
        cx.run_until_parked();
        let none = Modifiers::none();
        for y in [5., 20., 45., 60., 200.] {
            cx.simulate_mouse_move(point(px(10.), px(y)), None, none);
        }
        let (first, _) = select.borrow().where_is("drawn first").expect("drawn");
        let (_, last) = select.borrow().where_is("drawn last").expect("drawn");
        assert!(
            select.borrow().where_is("never drawn").is_none(),
            "a text not drawn has no place"
        );
        cx.simulate_mouse_down(first, MouseButton::Left, none);
        cx.simulate_mouse_move(last, MouseButton::Left, none);
        cx.simulate_mouse_up(last, MouseButton::Left, none);
        cx.run_until_parked();
        let s = select.borrow();
        assert!(
            s.selection
                .within(0, "drawn first")
                .is_some_and(|r| !r.is_empty())
                && s.selection
                    .within(2, "drawn last")
                    .is_some_and(|r| !r.is_empty()),
            "the drag selected from the first text into the last"
        );
    }

    #[gpui::test]
    fn a_drag_back_to_its_start_is_not_a_click(cx: &mut gpui::TestAppContext) {
        let select = Rc::new(RefCell::new(Selectable::default()));
        let view = select.clone();
        let (_, cx): (_, &mut VisualTestContext) =
            cx.add_window_view(move |_, _| Column { select: view });
        cx.run_until_parked();
        let mut s = select.borrow_mut();
        let (start, end) = s.where_is("drawn first").unwrap();
        let (link, _) = s.where_is("example.org").unwrap();
        s.press(start, false, 1);
        s.drag(end);
        s.drag(start);
        assert_eq!(s.release(), None);
        assert!(s.claims(start));
        s.press(start, false, 1);
        s.release();
        assert!(!s.claims(start));
        s.press(link, false, 1);
        s.release();
        assert!(s.claims(link));
    }
}
