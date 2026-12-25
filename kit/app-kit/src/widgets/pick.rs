//! The one list the pointer and the keys share (AH63): a launcher's
//! folders, a menu, a finder, search results. One row is lit. The
//! pointer moving over a row lights it, the arrows move it on from there,
//! and Enter takes it; a click takes the row clicked. What is lit is what
//! Enter takes, whichever hand moved last.
//!
//! The page keeps a [`Highlight`] beside its rows and draws them through
//! [`Highlight::rows`], which wires every row the same way:
//!
//! - A row is known by its key, not its place, so a click lands on the row
//!   pressed even when the list changes between the press and the release
//!   (results streaming in, a list that shrinks when its field loses the
//!   keyboard); a row gone by the release takes nothing.
//! - A press in the list leaves the keyboard where it is: in the field that
//!   owns the list ([`Rows::keeps`]), so typing, the arrows, Tab and Enter
//!   go on after a click.
//! - Only the pointer's own doing lights a row: its motion, or the wheel
//!   it turns, which lights the row the list brings under it. A list the
//!   keys scrolled under a still pointer keeps the row they lit.
//! - A row the keys light is brought into view; one the pointer lights is
//!   already under it, so the list does not move.
//! - The lit row has the one fill a list lights with; rows have no hover
//!   tint of their own, so two rows never look lit.
//!
//! A double click on a row comes as [`Pick::Act`] after its first click's
//! [`Pick::Take`], on the second release, so what the first click did is
//! done before the second asks more.

use crate::theme::{Theme, theme};
use crate::widgets::cursor::{self, Step};
use crate::widgets::field::FieldEvent;
use crate::widgets::pane::{self, Scroll};
use gpui::{
    App, ClickEvent, Div, ElementId, FocusHandle, Global, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, Point, ScrollEvent, ScrollHandle, SharedString, Stateful, Window,
    canvas, div, prelude::*,
};
use std::cell::Cell;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

/// What the user did to a list's row.
#[derive(Clone, Debug, PartialEq)]
pub enum Pick<K> {
    /// The pointer moved onto this row: it is lit now.
    Point(K),
    /// A click on it.
    Take(K),
    /// The second click of a double click on it, after its first's `Take`.
    Act(K),
}

/// What a key did to a list ([`Highlight::key`], [`Highlight::field`]).
#[derive(Clone, Debug, PartialEq)]
pub enum Keyed<K> {
    /// The lit row may have moved: draw the list again.
    Lit,
    /// Enter on this row.
    Took(K),
}

/// A list's lit row, by key, and its scroll, which brings a row the keys
/// lit into view. The page keeps it with its rows.
pub struct Highlight<K> {
    lit: Option<K>,
    /// A key lit a row the list has yet to bring into view.
    reveal: Rc<Cell<bool>>,
    scroll: ScrollHandle,
}

impl<K> Default for Highlight<K> {
    fn default() -> Self {
        Self {
            lit: None,
            reveal: Rc::default(),
            scroll: ScrollHandle::new(),
        }
    }
}

impl<K: Clone + PartialEq + Hash + 'static> Highlight<K> {
    pub fn new() -> Self {
        Self::default()
    }

    /// The lit row's key, whether or not it is still in the list.
    pub fn lit(&self) -> Option<&K> {
        self.lit.as_ref()
    }

    /// The lit row's key while it is one of `order`.
    pub fn lit_in(&self, order: &[K]) -> Option<&K> {
        self.lit.as_ref().filter(|k| order.contains(k))
    }

    /// Lights `key`, or nothing, as the keys or the page do: the list
    /// brings it into view.
    pub fn set(&mut self, key: Option<K>) {
        self.reveal.set(key.is_some());
        self.lit = key;
    }

    /// Moves the lit row by a key among `order`, stopping at the ends
    /// ([`cursor::step`]), and brings it into view.
    pub fn step(&mut self, order: &[K], step: Step) {
        if let Some(to) = cursor::step(order, self.lit_in(order), step) {
            self.set(Some(to));
        }
    }

    /// What an unmodified `key` (GPUI's name) does to a list of `order`
    /// that has the keyboard itself: the arrows, Home and End light a row,
    /// Enter takes the lit one. None for a key that is not the list's.
    pub fn key(&mut self, order: &[K], key: &str) -> Option<Keyed<K>> {
        match key {
            "enter" => self.lit_in(order).cloned().map(Keyed::Took),
            "up" | "down" | "home" | "end" => {
                self.step(order, Step::of_key(key, 1)?);
                Some(Keyed::Lit)
            }
            _ => None,
        }
    }

    /// What the field a list narrows by does to it: typing lights the best
    /// match, Up and Down move on from there, and Enter takes the lit row,
    /// or the best match while none is. None for an event not the list's.
    pub fn field(&mut self, order: &[K], event: &FieldEvent) -> Option<Keyed<K>> {
        match event {
            FieldEvent::Changed => self.set(order.first().cloned()),
            FieldEvent::Down => self.step(order, Step::By(1)),
            FieldEvent::Up => self.step(order, Step::By(-1)),
            FieldEvent::Submit => {
                let took = self.lit_in(order).or(order.first()).cloned();
                return took.map(Keyed::Took);
            }
            _ => return None,
        }
        Some(Keyed::Lit)
    }

    /// Moves the lit row `by` rows among `order`, round the ends, as a
    /// menu does; from none, Down lights the first and Up the last.
    pub fn step_round(&mut self, order: &[K], by: isize) {
        let n = order.len() as isize;
        if n == 0 {
            return;
        }
        let at = match self
            .lit_in(order)
            .and_then(|k| order.iter().position(|o| o == k))
        {
            Some(at) => (at as isize + by).rem_euclid(n),
            None if by < 0 => n - 1,
            None => 0,
        };
        self.set(Some(order[at as usize].clone()));
    }

    /// The pointer moved onto `key`: lit, where it is. False when it was
    /// lit already.
    pub fn point(&mut self, key: K) -> bool {
        if self.lit.as_ref() == Some(&key) {
            return false;
        }
        self.reveal.set(false);
        self.lit = Some(key);
        true
    }

    /// The list's scroll, for a page that scrolls it itself (back to the
    /// top when it starts afresh).
    pub fn scroll(&self) -> &ScrollHandle {
        &self.scroll
    }

    /// Draws this list's rows: `list` names it among the window's lists
    /// (the rows' ids grow from it), and `on` hears what the user did to a
    /// row, usually through `cx.listener`.
    pub fn rows(
        &self,
        list: impl Into<SharedString>,
        cx: &App,
        on: impl Fn(&Pick<K>, &mut Window, &mut App) + 'static,
    ) -> Rows<K> {
        let mut rows = Rows::new(list, self.lit.clone(), cx, on);
        rows.reveal = Some((self.reveal.clone(), self.scroll.clone()));
        rows
    }
}

/// A list's rows as one frame draws them ([`Highlight::rows`]).
pub struct Rows<K> {
    list: SharedString,
    fill: gpui::Hsla,
    lit: Option<K>,
    /// The highlight's pending reveal and the scroll it reveals in.
    reveal: Option<(Rc<Cell<bool>>, ScrollHandle)>,
    keeps: Option<FocusHandle>,
    on: OnPick<K>,
}

/// What hears a list's picks.
type OnPick<K> = Rc<dyn Fn(&Pick<K>, &mut Window, &mut App)>;

impl<K: Clone + PartialEq + Hash + 'static> Rows<K> {
    /// Rows whose lit row the owner keeps in a shape of its own (a menu's
    /// keyboard row with its sub-menus): `lit` is drawn lit, and nothing
    /// is brought into view.
    pub fn new(
        list: impl Into<SharedString>,
        lit: Option<K>,
        cx: &App,
        on: impl Fn(&Pick<K>, &mut Window, &mut App) + 'static,
    ) -> Self {
        Rows {
            list: list.into(),
            fill: lit_fill(theme(cx)),
            lit,
            reveal: None,
            keeps: None,
            on: Rc::new(on),
        }
    }

    /// Draws `key` lit instead: the row Enter takes where the owner works
    /// it out (a fragment's best match while nothing was moved).
    pub fn lit(mut self, key: Option<K>) -> Self {
        self.lit = key;
        self
    }

    /// A press in the list gives the keyboard to `focus` (the field the
    /// list belongs to), or leaves it there; without this, a press leaves
    /// the keyboard wherever it is.
    pub fn keeps(mut self, focus: &FocusHandle) -> Self {
        self.keeps = Some(focus.clone());
        self
    }

    pub fn is_lit(&self, key: &K) -> bool {
        self.lit.as_ref() == Some(key)
    }

    /// The scroll area the rows stand in, as [`pane::scroll`] with the
    /// list's own scroll: a press on it, between rows or on its thumb,
    /// keeps the keyboard as a press on a row does, and the wheel turned
    /// over it never moves what its field stands in ([`Scroll::contain`]).
    pub fn scroll(&self) -> Scroll {
        let area = pane::scroll(ElementId::Name(self.list.clone())).contain();
        match &self.reveal {
            Some((_, scroll)) => area.track_scroll(scroll),
            None => area,
        }
        .on_mouse_down(MouseButton::Left, keep(self.keeps.clone()))
    }

    /// The row for `key`, in the lit fill when it is lit; the page lays it
    /// out and fills it. In a menu, where the list is the window's own,
    /// the same; in a long list, give it the long list's rows.
    pub fn row(&self, key: K) -> Stateful<Div> {
        let lit = self.is_lit(&key);
        let fill = self.fill;
        let id = ElementId::NamedInteger(self.list.clone(), hash(&key));
        let (pointed, clicked) = (self.on.clone(), self.on.clone());
        let (point_key, click_key) = (key.clone(), key);
        let wheeled = {
            let (on, key) = (self.on.clone(), click_key.clone());
            canvas(
                move |bounds, window, cx| {
                    let under = cx
                        .try_global::<LastMove>()
                        .and_then(|m| m.wheeled)
                        .is_some_and(|at| bounds.contains(&at));
                    if under {
                        cx.global_mut::<LastMove>().wheeled = None;
                        if !lit {
                            on(&Pick::Point(key.clone()), window, cx);
                        }
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full()
        };
        let pending = self.reveal.as_ref().filter(|(r, _)| lit && r.get());
        let reveal = pending.map(|(reveal, scroll)| {
            let (reveal, scroll) = (reveal.clone(), scroll.clone());
            canvas(
                move |bounds, window, cx| {
                    if reveal.replace(false) {
                        pane::reveal(&scroll, bounds, cx);
                        // Asked while a frame is drawn, it would not count.
                        window.defer(cx, |window, _| window.refresh());
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full()
        });
        div()
            .id(id)
            .relative()
            .cursor_pointer()
            .when(lit, |d| d.bg(fill))
            .on_mouse_down(MouseButton::Left, keep(self.keeps.clone()))
            // The wheel turned over the list: once it has moved, the row
            // that comes under the pointer is lit, as motion would.
            .on_scroll(|e: &ScrollEvent, _, cx| {
                cx.default_global::<LastMove>().wheeled = Some(e.position);
            })
            .on_mouse_move(move |e: &MouseMoveEvent, window, cx| {
                if moved(e.position, cx) && !lit {
                    pointed(&Pick::Point(point_key.clone()), window, cx);
                }
            })
            .on_click(move |e: &ClickEvent, window, cx| {
                let pick = if e.click_count() >= 2 {
                    Pick::Act(click_key.clone())
                } else {
                    Pick::Take(click_key.clone())
                };
                clicked(&pick, window, cx);
            })
            .child(wheeled)
            .children(reveal)
    }
}

/// The fill of the lit row, in every list.
pub fn lit_fill(t: &Theme) -> gpui::Hsla {
    t.accent_light()
}

/// A press leaves the keyboard where it is, or gives it to `keeps`: no
/// element around it that takes the keyboard on a press takes it.
fn keep(keeps: Option<FocusHandle>) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
    move |_, window, cx| {
        window.prevent_default();
        if let Some(focus) = &keeps
            && !focus.is_focused(window)
        {
            window.focus(focus, cx);
        }
    }
}

/// Where the pointer last moved over a list's row, and where it stood
/// when the wheel last turned there, until a row under it is lit.
#[derive(Default)]
struct LastMove {
    at: Option<Point<Pixels>>,
    wheeled: Option<Point<Pixels>>,
}

impl Global for LastMove {}

/// Whether the pointer really moved to `at`: a platform's move event
/// with the pointer still, or one standing over a list that scrolled
/// under it, is no motion. For a list that lights its rows itself (the
/// Sessions panel's, while its search holds words).
pub fn moved(at: Point<Pixels>, cx: &mut App) -> bool {
    let last = cx.default_global::<LastMove>();
    let moved = last.at != Some(at);
    last.at = Some(at);
    if moved {
        last.wheeled = None;
    }
    moved
}

fn hash<K: Hash>(key: &K) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut h);
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_a_field_light_and_take_rows() {
        let order = ["a", "b", "c"];
        let mut h = Highlight::<&str>::new();
        assert_eq!(h.key(&order, "enter"), None, "nothing lit, nothing taken");
        assert_eq!(h.key(&order, "end"), Some(Keyed::Lit));
        assert_eq!(h.key(&order, "up"), Some(Keyed::Lit));
        assert_eq!(h.key(&order, "enter"), Some(Keyed::Took("b")));
        assert_eq!(h.key(&order, "x"), None, "not the list's key");
        assert_eq!(h.field(&["c"], &FieldEvent::Changed), Some(Keyed::Lit));
        assert_eq!(h.field(&order, &FieldEvent::Submit), Some(Keyed::Took("c")));
        h.set(None);
        assert_eq!(
            h.field(&order, &FieldEvent::Submit),
            Some(Keyed::Took("a")),
            "Enter in a find takes the best match"
        );
    }

    #[test]
    fn keys_and_pointer_move_one_lit_row() {
        let order = ["a", "b", "c"];
        let mut h = Highlight::<&str>::new();
        h.step(&order, Step::By(1));
        assert_eq!(h.lit(), Some(&"a"), "from none, Down lights the first");
        assert!(h.point("c"));
        assert!(
            !h.point("c"),
            "the pointer moving on its row changes nothing"
        );
        h.step(&order, Step::By(-1));
        assert_eq!(
            h.lit(),
            Some(&"b"),
            "the keys go on from where the pointer lit"
        );
        h.step_round(&order, 2);
        assert_eq!(h.lit(), Some(&"a"), "a menu goes round the end");
        assert_eq!(h.lit_in(&["x"]), None, "a key no longer listed is not lit");
    }
}
