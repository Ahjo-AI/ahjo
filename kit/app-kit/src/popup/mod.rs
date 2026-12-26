//! A popup: a menu, a confirm or a small form opened from a thing, on the
//! one dismissal stack ([`crate::layers`]). The shell owns all it does
//! besides its content: it stands beside what was clicked ([`beside`]),
//! kept on screen; Escape closes the top one; a press outside closes it or
//! not, as it declares ([`Outside`]); and when it closes with the keyboard
//! in it, the keyboard goes back to where it was when it opened. A page
//! opens one with [`crate::Host::popup`] and is told it closed through
//! [`Popup::on_dismiss`].
//!
//! Where each part lives:
//! - here: what a page asks for ([`Popup`]), what the stack holds once it
//!   is open ([`Open`]: its id, name and where the keyboard goes back to),
//!   and where it stands ([`beside`]);
//! - [`draw`]: how an open popup is drawn: its cover, frame, fit to the
//!   window and close control;
//! - [`crate::menu`]: a menu's rows and what a pick means;
//! - [`crate::frame::AppFrame`]: the one stack of popups and layers, its
//!   order, closing with what opened above, and the keyboard settling
//!   after (`settle`).

pub(crate) mod draw;
pub(crate) mod follow;

use crate::chords::Run;
use crate::menu::Menu;
use crate::theme::{Theme, size};
use crate::widgets::{kit, pane};
use gpui::{
    Anchor, Anchored, AnyElement, AnyView, App, AppContext, Bounds, ClickEvent, Context, Div,
    ElementId, Entity, FocusHandle, IntoElement, KeyDownEvent, MouseButton, Pixels, Point, Render,
    SharedString, Size, Stateful, Subscription, WeakEntity, WeakFocusHandle, Window, anchored,
    canvas, div, point, prelude::*, px, size,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// What a popup came from (AH84 Q1): a thing on the page (a row, a block,
/// a button), outlined while the popup stands flush against it, or a bare
/// point (a right click on empty ground), where the popup's corner stands
/// and nothing is outlined.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spot {
    /// The thing's bounds as drawn, in the window.
    thing: Option<Bounds<Pixels>>,
    /// Where along the thing it was pressed, or the bare point.
    at: Point<Pixels>,
    /// The thing as the kit knows it from one frame to the next, when it
    /// opened from one ([`OpensPopup`], [`Opener`]): the popup moves with
    /// it as the page lays it out again ([`follow`]).
    follows: Option<u64>,
    /// Beside the thing on its left rather than under it, for a popup
    /// this wide ([`Spot::to_left`]).
    left: Option<Pixels>,
    /// Enter or Space on the thing opened it: a menu starts on its first
    /// row ([`Popup::menu`]).
    keyed: bool,
}

impl Spot {
    /// `thing`, as drawn, pressed at `at`: the popup hangs under it from
    /// where it was pressed, as a menu on a long row does.
    pub fn on(thing: Bounds<Pixels>, at: Point<Pixels>) -> Self {
        Spot {
            thing: Some(thing),
            at,
            follows: None,
            left: None,
            keyed: false,
        }
    }

    /// `thing`, as drawn, opened by a click or a key: the popup hangs from
    /// its edge.
    pub fn thing(thing: Bounds<Pixels>) -> Self {
        Spot {
            thing: Some(thing),
            at: thing.origin,
            follows: None,
            left: None,
            keyed: false,
        }
    }

    /// The point itself, with nothing to outline.
    pub fn point(at: Point<Pixels>) -> Self {
        Spot {
            thing: None,
            at,
            follows: None,
            left: None,
            keyed: false,
        }
    }

    /// The same thing, a popup `width` wide beside it on its left: its
    /// right edge at the thing's left edge and its top at the thing's top,
    /// as a card from an entry in a page's right-hand column. Where the
    /// window leaves less than `width` on the thing's left (a narrow
    /// window, the column wrapped above the page), it hangs under the
    /// thing as any popup does.
    pub fn to_left(self, width: Pixels) -> Self {
        Spot {
            left: Some(width),
            ..self
        }
    }

    /// The thing to outline, if the popup came from one.
    pub fn outlined(&self) -> Option<Bounds<Pixels>> {
        self.thing
    }

    /// The same spot, moving with the thing [`follow::key`] names.
    pub(crate) fn following(self, key: u64) -> Self {
        Spot {
            follows: Some(key),
            ..self
        }
    }

    /// Where it was pressed (a thing opened by a key: its corner), for
    /// rows about what lies under the press, such as a link.
    pub fn pressed(&self) -> Point<Pixels> {
        self.at
    }
}

/// Something a popup opens from by a key or an agent rather than a press
/// on it (N for a new prompt beside New, a revealed setting beside its
/// control, a focused window's menu under its head): the thing gets
/// [`Opener::track`] as a child, and the popup opens against it as it is
/// next drawn ([`Opener::when_drawn`]). One not drawn by then is missed,
/// never opened later unasked.
#[derive(Clone, Default)]
pub struct Opener(Rc<RefCell<Option<Waiting>>>, Rc<Cell<u64>>);

/// How long a key's popup waits for its thing to be drawn.
const DRAWN_WITHIN: std::time::Duration = std::time::Duration::from_secs(1);

/// What a key's popup does once its thing is drawn.
type OpenWhenDrawn = Box<dyn FnOnce(Spot, &mut Window, &mut App)>;
/// What it does when the thing is not.
type Missed = Box<dyn FnOnce(&mut App)>;

struct Waiting {
    /// Which ask it is, so only its own wait can call it missed.
    ask: u64,
    open: OpenWhenDrawn,
    missed: Missed,
}

impl Opener {
    /// Goes as a child of the thing: each time it is drawn, a popup
    /// waiting for it opens against it.
    pub fn track(&self) -> impl IntoElement {
        let waiting = self.0.clone();
        canvas(
            move |bounds, window, cx| {
                let key = follow::drawn(bounds, window, cx);
                if let Some(w) = waiting.borrow_mut().take() {
                    window.defer(cx, move |window, cx| {
                        (w.open)(Spot::thing(bounds).following(key), window, cx)
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    /// Runs `open` against the thing as the window next draws it, so a
    /// thing the key just brought into view is where it stands then. If
    /// it is not drawn within a second (its page went, the window is
    /// minimised), or [`Opener::cancel`] comes first, `missed` runs
    /// instead, to say so.
    /// Only the last asked waits: an earlier one still waiting is
    /// superseded and dropped, neither opened nor missed.
    pub fn when_drawn(
        &self,
        cx: &mut App,
        open: impl FnOnce(Spot, &mut Window, &mut App) + 'static,
        missed: impl FnOnce(&mut App) + 'static,
    ) {
        let ask = self.1.get() + 1;
        self.1.set(ask);
        let superseded = self.0.borrow_mut().replace(Waiting {
            ask,
            open: Box::new(open),
            missed: Box::new(missed),
        });
        drop(superseded);
        // A thing shown at all is drawn within a frame or two; one not
        // drawn by then (its page went, the window is minimised) is missed.
        let waiting = Rc::downgrade(&self.0);
        cx.spawn(async move |cx| {
            cx.background_executor().timer(DRAWN_WITHIN).await;
            cx.update(|cx| {
                let Some(waiting) = waiting.upgrade() else {
                    return;
                };
                // Only this ask, if it still waits: a later one has its own.
                let mine = waiting.borrow().as_ref().is_some_and(|w| w.ask == ask);
                let left = mine.then(|| waiting.borrow_mut().take()).flatten();
                if let Some(w) = left {
                    (w.missed)(cx);
                }
            });
        })
        .detach();
        cx.refresh_windows();
    }

    /// Lets a waiting popup go, saying so (its `missed`): the thing will
    /// not be drawn for it, as when its page is hidden.
    pub fn cancel(&self, cx: &mut App) {
        self.1.set(self.1.get() + 1);
        let left = self.0.borrow_mut().take();
        if let Some(w) = left {
            (w.missed)(cx);
        }
    }
}

/// Where a popup opened by a click stands: on `drawn`, the thing's bounds
/// and key as last drawn. One opened from the keyboard hangs from the
/// thing's edge.
fn clicked(drawn: Option<(Bounds<Pixels>, u64)>, e: &ClickEvent) -> Spot {
    let keyed = matches!(e, ClickEvent::Keyboard(_));
    let spot = match drawn {
        Some((thing, key)) if keyed => Spot::thing(thing).following(key),
        Some((thing, key)) => Spot::on(thing, e.position()).following(key),
        None => Spot::point(e.position()),
    };
    Spot { keyed, ..spot }
}

/// Something a popup opens from, giving its own bounds as drawn: a press of
/// `button` on it runs `open` with a [`Spot`] on it, so the popup stands
/// flush against what was pressed and outlines it. What the left button
/// opens, Enter and Space open too while the thing has the keyboard.
pub trait OpensPopup: InteractiveElement + ParentElement + Sized {
    fn on_popup(
        self,
        button: MouseButton,
        open: impl Fn(Spot, &mut Window, &mut App) + 'static,
    ) -> Self {
        let drawn = Rc::new(Cell::new(None::<(Bounds<Pixels>, u64)>));
        let keep = drawn.clone();
        let open = Rc::new(open);
        let mut thing = self.child(
            canvas(
                move |bounds, window, cx| {
                    keep.set(Some((bounds, follow::drawn(bounds, window, cx))))
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        );
        if button == MouseButton::Left {
            let (drawn, open) = (drawn.clone(), open.clone());
            thing.interactivity().on_click(move |e, window, cx| {
                // The mouse opened it as it went down.
                if matches!(e, ClickEvent::Keyboard(_)) {
                    open(clicked(drawn.get(), e), window, cx)
                }
            });
        }
        thing.on_mouse_down(button, move |e, window, cx| {
            let spot = match drawn.get() {
                Some((thing, key)) => Spot::on(thing, e.position).following(key),
                None => Spot::point(e.position),
            };
            open(spot, window, cx)
        })
    }
}

impl<E: InteractiveElement + ParentElement> OpensPopup for E {}

/// Something a popup opens from on a click rather than a press, so a
/// drag that starts on it opens nothing: a block on a week, a row that
/// moves. As [`OpensPopup::on_popup`], the popup stands flush against it.
pub trait OpensPopupOnClick: StatefulInteractiveElement + ParentElement + Sized {
    /// Also open after a short hover. Keep `opener` across draws, and use
    /// [`Popup::until_leave`] for the popup it opens.
    fn on_popup_hover(
        self,
        opener: &Opener,
        open: impl Fn(Spot, &mut Window, &mut App) + 'static,
    ) -> Self {
        let open = Rc::new(open);
        let click = open.clone();
        self.on_popup_hover_or_click(
            opener,
            move |spot, window, cx| open(spot, window, cx),
            move |spot, window, cx| click(spot, window, cx),
        )
    }

    /// [`OpensPopupOnClick::on_popup_hover`] where a press opens something
    /// else than a hover does: the same popup kept until it is put away.
    fn on_popup_hover_or_click(
        self,
        opener: &Opener,
        open: impl Fn(Spot, &mut Window, &mut App) + 'static,
        click: impl Fn(Spot, &mut Window, &mut App) + 'static,
    ) -> Self {
        let open = Rc::new(open);
        let opener = opener.clone();
        let pressed = opener.clone();
        self.child(opener.track())
            .on_popup_click(move |spot, window, cx| {
                pressed.cancel(cx);
                click(spot, window, cx);
            })
            .on_hover(move |over, window, cx| {
                opener.cancel(cx);
                if !over {
                    return;
                }
                let generation = opener.1.get();
                let pending = opener.clone();
                let open = open.clone();
                window
                    .spawn(cx, async move |cx| {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(240))
                            .await;
                        let _ = cx.update(|_, cx| {
                            if pending.1.get() == generation {
                                pending.when_drawn(
                                    cx,
                                    move |spot, window, cx| {
                                        if spot
                                            .outlined()
                                            .is_some_and(|b| b.contains(&window.mouse_position()))
                                        {
                                            open(spot, window, cx);
                                        }
                                    },
                                    |_| {},
                                );
                            }
                        });
                    })
                    .detach();
            })
    }

    fn on_popup_click(self, open: impl Fn(Spot, &mut Window, &mut App) + 'static) -> Self {
        let drawn = Rc::new(Cell::new(None::<(Bounds<Pixels>, u64)>));
        let keep = drawn.clone();
        self.child(
            canvas(
                move |bounds, window, cx| {
                    keep.set(Some((bounds, follow::drawn(bounds, window, cx))))
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .on_click(move |e, window, cx| open(clicked(drawn.get(), e), window, cx))
    }
}

impl<E: StatefulInteractiveElement + ParentElement> OpensPopupOnClick for E {}

/// What a page does when a popup is asked of it from a thing
/// ([`OpensPopup::on_popup`], [`OpensPopupOnClick::on_popup_click`]):
/// `open` runs on the page with where it was asked, while the page lives.
pub fn to_page<T: 'static>(
    page: WeakEntity<T>,
    open: impl Fn(&mut T, Spot, &mut Window, &mut Context<T>) + 'static,
) -> impl Fn(Spot, &mut Window, &mut App) + 'static {
    move |spot, window, cx| {
        let _ = page.update(cx, |p, cx| open(p, spot, window, cx));
    }
}

/// What a press outside an open popup does. Either way it reaches nothing
/// under the popup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outside {
    /// Closes it, as Escape does: a menu, a confirm, a form with nothing
    /// typed that matters.
    Close,
    /// Leaves it open, for a form holding what was typed; Escape or its
    /// own Cancel closes it.
    Keep,
}

/// An open popup's handle, for its page to close it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PopupId(pub(crate) u64);

impl PopupId {
    /// The same popup's id for one of its elements, as `name`.
    pub fn element(self, name: &'static str) -> gpui::ElementId {
        gpui::ElementId::NamedInteger(name.into(), self.0)
    }
}

/// What a popup shows.
#[derive(Clone)]
pub enum Content {
    /// A page's view.
    View(AnyView),
    /// Rows the shell draws and steps through with the keys.
    Menu(Menu),
}

/// What a page asks for when it opens a popup: where it stands, what it
/// shows, what has the keyboard while it is open and what closing it
/// does. Once open, the stack holds it as an [`Open`].
#[derive(Clone)]
pub struct Popup {
    pub spot: Spot,
    pub content: Content,
    pub focus: Option<FocusHandle>,
    pub outside: Outside,
    pub dismiss: Option<Run>,
    /// What Escape does first, before it closes the popup.
    pub escape: Option<Run>,
    may_close: Option<MayClose>,
    leave: Option<Rc<RefCell<Option<gpui::Task<()>>>>>,
    origin_click: Option<Run>,
    keys: Option<TakesKeys>,
}

/// What hears every key of a popup that takes them all.
pub type TakesKeys = Rc<dyn Fn(&crate::chords::KeyLike, &mut Window, &mut App)>;

impl Popup {
    /// `view` beside `spot`, closed by a press outside it.
    pub fn beside(spot: Spot, view: impl Into<AnyView>) -> Self {
        Self::new(spot, Content::View(view.into()))
    }

    /// `menu`'s rows beside `spot`. A menu passes: anything else opening
    /// closes it. Opened from the keyboard, its first row is lit, unless
    /// `menu` has a lit row already.
    pub fn menu(spot: Spot, menu: Menu) -> Self {
        let menu = match spot.keyed && menu.lit().is_none() {
            true => menu.keyed(),
            false => menu,
        };
        Self::new(spot, Content::Menu(menu))
    }

    fn new(spot: Spot, content: Content) -> Self {
        Self {
            spot,
            content,
            focus: None,
            outside: Outside::Close,
            dismiss: None,
            escape: None,
            may_close: None,
            leave: None,
            origin_click: None,
            keys: None,
        }
    }

    /// Also dismiss when the pointer leaves both the popup and its opener.
    pub fn until_leave(mut self) -> Self {
        self.leave = Some(Rc::default());
        self
    }

    /// For a popup the pointer opened ([`Popup::until_leave`]): a press on
    /// the thing it came from closes it and runs `run`, so the thing's own
    /// press still acts while its popup covers it (a square that shows its
    /// hour when pointed at opens it minute by minute when pressed).
    pub fn on_origin_click(mut self, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.origin_click = Some(Rc::new(run));
        self
    }

    /// The keyboard is in `focus` while the popup is open.
    pub fn focus(mut self, focus: FocusHandle) -> Self {
        self.focus = Some(focus);
        self
    }

    /// While it is on top, `run` hears every key but Escape alone, before
    /// any shortcut: for a popup that asks which keys to use.
    pub fn takes_keys(
        mut self,
        run: impl Fn(&crate::chords::KeyLike, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.keys = Some(Rc::new(run));
        self
    }

    pub fn keys(&self) -> Option<TakesKeys> {
        self.keys.clone()
    }

    pub fn outside(mut self, outside: Outside) -> Self {
        self.outside = outside;
        self
    }

    /// What closing it does, by Escape, a press outside or
    /// [`crate::Host::close_popup`].
    pub fn on_dismiss(mut self, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.dismiss = Some(Rc::new(run));
        self
    }

    /// Also run when Escape closes it, before [`Popup::on_dismiss`]: what
    /// the keyboard put away may hand the keyboard on, where a press
    /// outside leaves it where it was.
    pub fn on_escape(mut self, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.escape = Some(Rc::new(run));
        self
    }

    /// Asked before Escape or a press outside closes it: false keeps it
    /// open, as a form does while what it sent has not answered (the
    /// form says why). Its page's own [`crate::Host::close_popup`] is not
    /// asked.
    pub fn may_close(mut self, ask: impl Fn(&mut Window, &mut App) -> bool + 'static) -> Self {
        self.may_close = Some(Rc::new(ask));
        self
    }

    /// Whether Escape or a press outside may close it now.
    pub fn lets_close(&self, window: &mut Window, cx: &mut App) -> bool {
        self.may_close.as_ref().is_none_or(|ask| ask(window, cx))
    }

    pub fn is_menu(&self) -> bool {
        matches!(self.content, Content::Menu(_))
    }

    /// The keyboard is in it.
    pub fn has_keyboard(&self, window: &Window, cx: &App) -> bool {
        self.focus
            .as_ref()
            .is_some_and(|f| f.contains_focused(window, cx))
    }
}

/// A popup on the stack: what was asked for, and what the shell gave it
/// as it opened.
#[derive(Clone)]
pub struct Open {
    pub popup: Popup,
    id: PopupId,
    /// Its name on the stack, `<page>/popup/<n>`.
    name: String,
    /// What had the keyboard as it opened; set by the shell as the stack
    /// settles.
    pub(crate) back: Option<WeakFocusHandle>,
}

impl Open {
    pub(crate) fn new(popup: Popup, id: PopupId, owner: &str) -> Self {
        Self {
            popup,
            id,
            name: format!("{owner}/popup/{}", id.0),
            back: None,
        }
    }

    pub fn id(&self) -> PopupId {
        self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn is_menu(&self) -> bool {
        self.popup.is_menu()
    }

    pub fn lets_close(&self, window: &mut Window, cx: &mut App) -> bool {
        self.popup.lets_close(window, cx)
    }

    pub fn has_keyboard(&self, window: &Window, cx: &App) -> bool {
        self.popup.has_keyboard(window, cx)
    }
}

/// The one placement of every popup and menu (AH84 Q1): flush under the
/// thing it came from, from where it was pressed along it, or from its
/// left edge in the window's left half and its right edge in the right
/// half, so it grows into the window; beside it on its left when the spot
/// asks ([`Spot::to_left`]); at a bare point, its corner there.
/// Kept inside the window by [`size::POPUP_EDGE`].
pub fn beside(spot: Spot, viewport: Size<Pixels>) -> Anchored {
    let place = anchored().snap_to_window_with_margin(px(size::POPUP_EDGE));
    // In the window's right half it hangs leftwards, so it and a sub-menu
    // beside it have room.
    let leftwards = |x: Pixels| x > viewport.width / 2.;
    let hang = |x: Pixels| {
        if leftwards(x) {
            Anchor::TopRight
        } else {
            Anchor::TopLeft
        }
    };
    let Some(thing) = spot.thing else {
        return place.position(spot.at).anchor(hang(spot.at.x));
    };
    if spot
        .left
        .is_some_and(|width| thing.left() >= width + px(size::POPUP_EDGE))
    {
        return place
            .position(point(thing.left(), thing.top()))
            .anchor(Anchor::TopRight);
    }
    let pressed_along =
        spot.at != thing.origin && spot.at.x > thing.left() && spot.at.x < thing.right();
    if pressed_along {
        // Attached to the thing's height at the press, so with no room
        // below it turns above the thing rather than over it.
        let strip = Bounds::new(
            point(spot.at.x, thing.top()),
            size(px(0.), thing.size.height),
        );
        return place
            .attach(strip, Anchor::BottomLeft)
            .anchor(hang(spot.at.x));
    }
    let corner = if leftwards(thing.center().x) {
        Anchor::BottomRight
    } else {
        Anchor::BottomLeft
    };
    place.attach(thing, corner).anchor(hang(thing.center().x))
}

/// A small form in a popup: its `fields` scroll when the window is too
/// short for them, and its `actions` (Cancel and the form's verb) stand
/// under them, always in view. Both come styled by the page (padding,
/// gaps); `id` names the fields' scroll. The popup's frame and its close
/// control are the shell's.
pub fn form(id: impl Into<ElementId>, fields: impl IntoElement, actions: impl IntoElement) -> Div {
    form_with_scroll(pane::scroll(id), fields, actions)
}

/// What an act is told as the pointer comes onto it and leaves.
type Hover = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// One of a details card's acts: its words, the letter that runs it
/// while the card has the keyboard, and what it does. The card's verb
/// (Edit) stands at the right, the others at the left after "⋯".
pub struct CardAct {
    id: SharedString,
    label: SharedString,
    key: Option<char>,
    verb: bool,
    waiting: bool,
    pointed: bool,
    in_body: bool,
    hover: Option<Hover>,
    run: Run,
}

impl CardAct {
    /// `id` names the act's button, for its element and tests.
    pub fn new(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        CardAct {
            id: id.into(),
            label: label.into(),
            key: None,
            verb: false,
            waiting: false,
            pointed: false,
            in_body: false,
            hover: None,
            run: Rc::new(run),
        }
    }

    /// The letter that runs it, shown at its head.
    pub fn key(mut self, letter: char) -> Self {
        self.key = Some(letter.to_ascii_lowercase());
        self
    }

    /// The card's verb: the primary button, at the right.
    pub fn verb(mut self) -> Self {
        self.verb = true;
        self
    }

    /// Drawn as the act the keyboard points at, which Enter runs (the
    /// page keeps which one it is).
    pub fn pointed(mut self, pointed: bool) -> Self {
        self.pointed = pointed;
        self
    }

    /// Told when the pointer comes onto the act (`true`) and leaves it,
    /// for a page that shows what the act would do before it is chosen.
    pub fn on_hover(mut self, hover: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.hover = Some(Rc::new(hover));
        self
    }

    /// Shown dim and doing nothing, while an earlier act is answered.
    pub fn waiting(mut self, waiting: bool) -> Self {
        self.waiting = waiting;
        self
    }

    /// An act on one thing the card's body names, drawn beside it by the
    /// page ([`CardAct::button`]) and not at the foot. Given to [`card`]
    /// all the same, its letter runs it as any act's.
    pub fn in_body(mut self) -> Self {
        self.in_body = true;
        self
    }

    /// The act as drawn: at the card's foot, or by the page in its body.
    pub fn button(&self, t: &Theme) -> Stateful<Div> {
        let id = self.id.clone();
        let cap = self
            .key
            .map(|k| kit::letter(t, k.to_ascii_uppercase().to_string()));
        let b = if self.verb {
            // On the verb's colour, the cap in the verb's ink.
            let ink = t.on_accent();
            kit::button(t, id.clone(), self.label.clone(), kit::Kind::Primary)
                .gap(px(size::HEAD_GAP))
                .children(cap.map(|c| c.text_color(ink).border_color(ink.opacity(0.5))))
        } else {
            kit::button(t, id.clone(), "", kit::Kind::Quiet).child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(size::HEAD_GAP))
                    .children(cap)
                    .child(self.label.clone()),
            )
        };
        let (run, waiting) = (self.run.clone(), self.waiting);
        let (pointed, hover, accent) = (self.pointed, self.hover.clone(), t.accent);
        // Waiting is said to tests too, as `<id>-waiting`.
        let marked = format!("{id}-waiting");
        b.debug_selector(move || id.to_string())
            .when(waiting, |b| {
                b.opacity(0.5).child(div().debug_selector(move || marked))
            })
            .when(pointed, |b| b.border_color(accent))
            .when_some(hover, |b, hover| {
                b.on_hover(move |on, window, cx| hover(*on, window, cx))
            })
            .on_click(move |_, window, cx| {
                if !waiting {
                    run(window, cx)
                }
            })
    }
}

/// A thing's details in a popup beside it (AH84 Q6): its `head` (what it
/// is), its `body`, which scrolls when the window is too short for it,
/// and its acts under a rule, always in view: `more` (the "⋯" with the
/// rarer ones) and `acts`. While the card has the keyboard (`focus`, the
/// popup's), an act's letter runs it, with no modifier held. Only the
/// content is the page's; the frame and its close control are the
/// shell's, so a card has none of its own.
pub fn card(
    t: &Theme,
    id: impl Into<ElementId>,
    focus: &FocusHandle,
    head: impl IntoElement,
    body: impl IntoElement,
    more: Option<AnyElement>,
    acts: Vec<CardAct>,
) -> Div {
    let fields = div()
        .p(px(size::PAD))
        .flex()
        .flex_col()
        .gap(px(size::HEAD_PAD))
        .child(head)
        .child(body);
    let keyed: Vec<(char, Run)> = acts
        .iter()
        .filter(|a| !a.waiting)
        .filter_map(|a| a.key.map(|k| (k, a.run.clone())))
        .collect();
    let foot: Vec<&CardAct> = acts.iter().filter(|a| !a.in_body).collect();
    let footer = (more.is_some() || !foot.is_empty()).then(|| {
        let (verbs, others): (Vec<&CardAct>, Vec<&CardAct>) = foot.iter().partition(|a| a.verb);
        div()
            .mx(px(size::PAD))
            .py(px(size::PAD))
            .border_t_1()
            .border_color(t.divider)
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(size::HEAD_GAP))
            .children(more)
            .children(others.into_iter().map(|a| a.button(t)))
            // Acts too long for one line wrap inside the card; the verb
            // keeps to the right of whichever line it lands on.
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .gap(px(size::HEAD_GAP))
                    .children(verbs.into_iter().map(|a| a.button(t))),
            )
    });
    form(id, fields, div().children(footer))
        .track_focus(focus)
        .on_key_down(move |e: &KeyDownEvent, window, cx| {
            if e.keystroke.modifiers.modified() {
                return;
            }
            let mut letters = e.keystroke.key.chars();
            let (Some(letter), None) = (letters.next(), letters.next()) else {
                return;
            };
            if let Some((_, run)) = keyed.iter().find(|(k, _)| *k == letter) {
                cx.stop_propagation();
                run(window, cx);
            }
        })
}

/// A form that can reveal a named field on validation failure.
#[derive(Default)]
pub struct FormScroll {
    handle: gpui::ScrollHandle,
    fields: std::collections::BTreeMap<String, gpui::ScrollAnchor>,
}

impl FormScroll {
    /// Marks the start of a field, including its label and validation message.
    pub fn field(&mut self, name: &str, label: Div) -> gpui::Stateful<Div> {
        let anchor = self
            .fields
            .entry(name.to_owned())
            .or_insert_with(|| gpui::ScrollAnchor::for_handle(self.handle.clone()));
        label
            .id(gpui::SharedString::from(name.to_owned()))
            .anchor_scroll(Some(anchor.clone()))
    }

    pub fn reveal(&self, name: &str, window: &mut Window, cx: &mut App) {
        if let Some(anchor) = self.fields.get(name) {
            anchor.scroll_to(window, cx);
        }
    }

    pub fn form(
        &self,
        id: impl Into<ElementId>,
        fields: impl IntoElement,
        actions: impl IntoElement,
    ) -> Div {
        form_with_scroll(pane::scroll(id).track_scroll(&self.handle), fields, actions)
    }
}

fn form_with_scroll(
    scroll: pane::Scroll,
    fields: impl IntoElement,
    actions: impl IntoElement,
) -> Div {
    // A width the page gives it is its widest: in a narrower window it
    // gives way to the room the frame has.
    div()
        .max_w_full()
        .min_h_0()
        .flex()
        .flex_col()
        .child(scroll.child(fields))
        .child(div().flex_none().child(actions))
}

type MayClose = Rc<dyn Fn(&mut Window, &mut App) -> bool>;

type Draw<V> = Rc<dyn Fn(&mut V, &mut Window, &mut Context<V>) -> Option<AnyElement>>;

/// A popup's view drawn by its page: `draw` on the page, again whenever
/// the page changes, so a page keeps a form's state and draws it as it
/// drew it in place.
pub struct Drawn<V: 'static> {
    page: WeakEntity<V>,
    draw: Draw<V>,
    _page: Subscription,
}

/// A view drawing `draw` on `page`, for [`Popup::beside`].
pub fn drawn<V: 'static>(
    page: &Entity<V>,
    draw: impl Fn(&mut V, &mut Window, &mut Context<V>) -> Option<AnyElement> + 'static,
    cx: &mut App,
) -> Entity<Drawn<V>> {
    cx.new(|cx| Drawn {
        page: page.downgrade(),
        draw: Rc::new(draw),
        _page: cx.observe(page, |_, _, cx| cx.notify()),
    })
}

impl<V: 'static> Render for Drawn<V> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let draw = self.draw.clone();
        // It gives way to the window the popup is kept inside: a
        // [`form`] keeps its actions in view, and anything else that is
        // taller scrolls.
        pane::scroll("popup-drawn").children(
            self.page
                .update(cx, |page, cx| draw(page, window, cx))
                .ok()
                .flatten(),
        )
    }
}
