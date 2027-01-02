//! The app's frame: what every Ahjo window has whatever it shows, with no
//! node behind it. The one dismissal stack of popups (menus and confirms
//! among them) and layers, the status line and the toast. Swarm's hub holds
//! one for the shell and its pages ([`crate::Hub::frame`]); Ahjo Desk and
//! Ahjo Brain each hold their own. Either way the same functions here draw
//! it ([`over_page`], [`over_window`], [`notices`]), work its keys ([`key`], [`menu_key`],
//! [`dismiss_top`]) and give the keyboard back as it changes ([`settle`]),
//! so a gesture behaves the same in every app.

use crate::chords::{KeyLike, Run};
use crate::layers::{self, Stack};
use crate::menu::{self, Menu, MenuRow, Outcome};
use crate::popup::{self, Content, Open, Popup, PopupId, Spot, draw::CLOSE_INSET};
use crate::theme::{Theme, alpha, motion, size, theme};
use crate::widgets::kit;
use crate::widgets::select::{self, Selectable};
use crate::zoom::{self, Zoom};
use ahjo_core::{NodeId, unanswered::NotConfirmed};
use gpui::{
    Animation, AnimationExt, AnyElement, AnyView, App, Bounds, Context, Div, ElementId, Entity,
    EventEmitter, ExternalPaths, FocusHandle, Image, KeyDownEvent, MouseButton, MouseDownEvent,
    Pixels, Task, Window, anchored, canvas, deferred, div, ease_out_quint, img, prelude::*, px,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

/// How long words that are not a failure stay on the status line.
pub const NOTICE_SHOWN: Duration = Duration::from_secs(8);
/// The most a small picture on the status line is across and down, and the
/// pixels it has for that: enough for a screen at twice the size.
const PICTURE: (f32, f32) = (92., 56.);
pub const PICTURE_PIXELS: (u32, u32) = (184, 112);
/// The order of what draws over the page: the notices, then everything on
/// the stack (each over what opened before it). An app's own overlays that
/// must stand over both take a priority above `STACK` plus the stack's
/// depth.
pub const NOTICES: usize = 25;
pub const STACK: usize = 40;
/// After everything the stack draws: where the kit decides whether each web
/// view shows ([`crate::web_view::settle`]).
const WEB_VIEWS: usize = STACK + 10_000;

/// A line for the status line: what happened, whether it failed, and one or
/// two buttons that act on it. A failure stays until it is closed or replaced,
/// as do words that say what the app waits for; others go after
/// [`NOTICE_SHOWN`], or as their button is pressed.
#[derive(Clone)]
pub struct Status {
    pub at: SystemTime,
    pub text: String,
    pub failure: bool,
    /// It says what is under way: whoever said it withdraws it.
    pub lasts: bool,
    pub action: Option<(String, Run)>,
    /// The other way to go on, where there are two.
    pub other: Option<(String, Run)>,
    /// What closing it does besides. Words replaced by others or withdrawn
    /// are not closed.
    pub closed: Option<Run>,
    /// Small pictures of what it is about, at most [`PICTURE_PIXELS`].
    pub pictures: Vec<Arc<Image>>,
    /// It failed only because this node was not reached, so it goes when
    /// the node is back.
    pub until_back: Option<NodeId>,
}

impl Status {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            at: SystemTime::now(),
            text: text.into(),
            failure: false,
            lasts: false,
            action: None,
            other: None,
            closed: None,
            pictures: Vec::new(),
            until_back: None,
        }
    }

    /// Words true until they are withdrawn, however long that takes.
    pub fn lasting(text: impl Into<String>) -> Self {
        Self {
            lasts: true,
            ..Self::new(text)
        }
    }

    pub fn failure(text: impl Into<String>) -> Self {
        Self {
            failure: true,
            ..Self::new(text)
        }
    }

    /// Why a change asked of `node` is not known to be done, `failed` as
    /// [`NotConfirmed::said`] has it. One that only the link failed goes when
    /// the node is back; a doubt stays.
    pub fn not_confirmed(failed: &str, why: &NotConfirmed, node: &NodeId) -> Self {
        Self {
            until_back: why.is_unreached().then(|| node.clone()),
            ..Self::failure(why.said(failed))
        }
    }

    pub fn action(
        mut self,
        label: impl Into<String>,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.action = Some((label.into(), Rc::new(run)));
        self
    }

    /// Offers a second way beside [`Self::action`].
    pub fn other(
        mut self,
        label: impl Into<String>,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.other = Some((label.into(), Rc::new(run)));
        self
    }

    /// Does `run` too when the user closes it.
    pub fn on_close(mut self, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.closed = Some(Rc::new(run));
        self
    }

    /// Shows `pictures` beside the words.
    pub fn pictures(mut self, pictures: Vec<Arc<Image>>) -> Self {
        self.pictures = pictures;
        self
    }
}

/// A moment's word: it rises in and fades on its own.
#[derive(Clone)]
pub struct Toast {
    pub text: String,
    pub at: Instant,
    /// It says a zoom: what puts that size back ([`AppFrame::zoomed`]).
    pub reset: Option<Run>,
}

/// Where a layer draws: over the page (under a tab bar and above the
/// status line), or over the whole window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cover {
    Page,
    Window,
}

/// How a layer stands over its room, and so where the shell draws its
/// close control: every layer shows one unless it is an edit in place, and
/// one the page shows through draws its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// Its view fills the room and draws its own head along the room's
    /// top; the close control stands at the room's top right, on that head.
    Cover,
    /// A cover the page shows through, around a card its view draws, with
    /// the close control ([`crate::widgets::kit::close`]) in the card's own
    /// head: at the room's corner it would stand on the page's words. What
    /// is said moves none of it: the notices stand over its corner, as over
    /// the page's own.
    SeeThrough,
    /// The shell draws a card (as it draws a popup's frame) at the top of
    /// the room, or in its middle; the view draws only what is in it, and
    /// the close control stands at the card's top right. A press outside
    /// the card, anywhere in the window, closes the layer when
    /// `closes_outside`.
    Card { middle: bool, closes_outside: bool },
    /// An edit made in place, such as a rename in its own field: Enter and
    /// Escape settle it, and a close control there would be clutter.
    InPlace,
}

impl Shape {
    fn closes_outside(self) -> bool {
        matches!(
            self,
            Shape::Card {
                closes_outside: true,
                ..
            }
        )
    }
}

/// A layer on the dismissal stack: what it draws, what has the keyboard
/// while it is on top, and what closing it does.
#[derive(Clone)]
pub struct Layer {
    pub name: String,
    pub view: AnyView,
    pub cover: Cover,
    pub shape: Shape,
    pub focus: Option<FocusHandle>,
    pub dismiss: Option<Run>,
    /// Escape is its content's (a terminal's program), so it does not
    /// close it; it says on screen how it closes.
    pub keeps_escape: bool,
    /// It opened without the keyboard, which stays where the user types
    /// until a press in it moves it here.
    pub leaves_keyboard: bool,
    /// Files dropped anywhere in its room, the card and beside it.
    pub drops: Option<Drops>,
    /// What had the keyboard as it opened; set as the stack settles.
    pub back: Option<gpui::WeakFocusHandle>,
}

/// What a layer does with files dropped in its room.
pub type Drops = Rc<dyn Fn(&ExternalPaths, &mut Window, &mut App)>;

impl Layer {
    pub fn new(name: impl Into<String>, view: impl Into<AnyView>) -> Self {
        Self {
            name: name.into(),
            view: view.into(),
            cover: Cover::Page,
            shape: Shape::Cover,
            focus: None,
            dismiss: None,
            keeps_escape: false,
            leaves_keyboard: false,
            drops: None,
            back: None,
        }
    }

    /// The keyboard is in this layer's focus.
    pub fn has_keyboard(&self, window: &Window) -> bool {
        self.focus.as_ref().is_some_and(|f| f.is_focused(window))
    }

    pub fn keeps_escape(mut self) -> Self {
        self.keeps_escape = true;
        self
    }

    /// For what a command opened, not the user: opening it moves no
    /// keyboard. Its own press handler focuses it.
    pub fn leaves_keyboard(mut self) -> Self {
        self.leaves_keyboard = true;
        self
    }

    pub fn cover(mut self, cover: Cover) -> Self {
        self.cover = cover;
        self
    }

    /// Drawn in a card of the shell's at the top of its room
    /// ([`Shape::Card`]).
    pub fn card(mut self) -> Self {
        self.shape = Shape::Card {
            middle: false,
            closes_outside: false,
        };
        self
    }

    /// Its card stands in the middle of its room.
    pub fn middle(mut self) -> Self {
        if let Shape::Card { middle, .. } = &mut self.shape {
            *middle = true;
        }
        self
    }

    /// A press outside its card, anywhere in the window, closes it, and
    /// does nothing else, as one outside a popup does.
    pub fn closes_outside(mut self) -> Self {
        if let Shape::Card { closes_outside, .. } = &mut self.shape {
            *closes_outside = true;
        }
        self
    }

    /// Takes files dropped anywhere in its room, not only on its card.
    pub fn takes_drops(
        mut self,
        dropped: impl Fn(&ExternalPaths, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.drops = Some(Rc::new(dropped));
        self
    }

    /// The page shows through it, around its own card
    /// ([`Shape::SeeThrough`]).
    pub fn see_through(mut self) -> Self {
        self.shape = Shape::SeeThrough;
        self
    }

    /// An edit in place: no close control ([`Shape::InPlace`]).
    pub fn in_place(mut self) -> Self {
        self.shape = Shape::InPlace;
        self
    }

    pub fn focus(mut self, focus: FocusHandle) -> Self {
        self.focus = Some(focus);
        self
    }

    /// What closing it does, by Escape, a click outside or a close.
    pub fn on_dismiss(mut self, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.dismiss = Some(Rc::new(run));
        self
    }
}

/// What is on the dismissal stack: a popup (a menu among them), or a
/// layer over the page or the window.
#[derive(Clone)]
pub enum Surface {
    Popup(Open),
    Layer(Layer),
}

impl Surface {
    /// Escape closes it when it is on top; a layer that keeps Escape for
    /// its content does not close on it.
    pub fn escape_closes(&self) -> bool {
        match self {
            Surface::Popup(_) => true,
            Surface::Layer(l) => !l.keeps_escape,
        }
    }

    /// The keyboard is in it.
    pub fn has_keyboard(&self, window: &Window, cx: &App) -> bool {
        match self {
            Surface::Popup(p) => p.has_keyboard(window, cx),
            Surface::Layer(l) => l.has_keyboard(window),
        }
    }

    /// What had the keyboard as it opened.
    pub fn back(&self) -> Option<&gpui::WeakFocusHandle> {
        match self {
            Surface::Popup(p) => p.back.as_ref(),
            Surface::Layer(l) => l.back.as_ref(),
        }
    }

    /// What has the keyboard while it is on top: nothing for a layer that
    /// leaves it where it was.
    pub fn focus(&self) -> Option<&FocusHandle> {
        match self {
            Surface::Popup(p) => p.popup.focus.as_ref(),
            Surface::Layer(l) if l.leaves_keyboard => None,
            Surface::Layer(l) => l.focus.as_ref(),
        }
    }

    pub fn dismiss(&self) -> Option<&Run> {
        match self {
            Surface::Popup(p) => p.popup.dismiss.as_ref(),
            Surface::Layer(l) => l.dismiss.as_ref(),
        }
    }
}

impl layers::Layer for Surface {
    fn kind(&self) -> &str {
        match self {
            Surface::Popup(p) => p.name(),
            Surface::Layer(l) => &l.name,
        }
    }
    fn passing(&self) -> bool {
        matches!(self, Surface::Popup(p) if p.is_menu())
    }
}

/// What the frame's owner hears, after the update that caused it.
pub enum FrameEvent {
    /// The stack changed: the keyboard goes to the top surface that takes
    /// it, or back to where it was, and what closed runs its dismiss
    /// ([`settle`]).
    Layers { closed: Vec<Surface> },
}

/// Where a surface was drawn, and its place in the paint order.
type Drawn = (Bounds<Pixels>, u64);

/// The stack, the status line and the toast of one window.
pub struct AppFrame {
    pub stack: Stack<Surface>,
    /// The number the next popup opened is known by.
    next_popup: u64,
    pub status: Option<Status>,
    pub toast: Option<Toast>,
    toast_task: Option<Task<()>>,
    /// Draws again when words that are not a failure go stale.
    status_task: Option<Task<()>>,
    /// Where each surface on the stack was last drawn, by its name: what a
    /// web view under it must not cover.
    drawn: Rc<RefCell<HashMap<String, Drawn>>>,
    /// The popups of pages not shown, bottom first, by page: kept as they
    /// were, to stand again when the page is shown.
    parked: HashMap<String, Vec<Surface>>,
    /// The pages parked now: what they open waits with their parked popups.
    hidden: std::collections::HashSet<String>,
    /// The words selected on the notices: drawn, copied by Ctrl+C
    /// ([`copy_key`]) and by their right-click menu.
    pub notice_select: Rc<RefCell<Selectable>>,
}

impl EventEmitter<FrameEvent> for AppFrame {}

impl Default for AppFrame {
    fn default() -> Self {
        Self {
            stack: Stack::default(),
            next_popup: 1,
            status: None,
            toast: None,
            toast_task: None,
            status_task: None,
            drawn: Rc::default(),
            parked: HashMap::new(),
            hidden: Default::default(),
            notice_select: Rc::new(RefCell::new(Selectable::loose())),
        }
    }
}

impl AppFrame {
    /// Says something on the status line. A failure stays until it is
    /// closed or replaced; other words go after [`NOTICE_SHOWN`].
    pub fn report(&mut self, status: Status, cx: &mut Context<Self>) {
        self.status_task = (!status.failure && !status.lasts).then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(NOTICE_SHOWN).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
        });
        self.status = Some(status);
        cx.notify();
    }

    /// Takes back the status said `at`, if nothing has replaced it.
    pub fn withdraw(&mut self, at: SystemTime, cx: &mut Context<Self>) {
        if self.status.as_ref().is_some_and(|s| s.at == at) {
            self.status = None;
            cx.notify();
        }
    }

    /// The status line as it stands now: a failure, or words not yet stale.
    pub fn status_shown(&self) -> Option<&Status> {
        self.status
            .as_ref()
            .filter(|s| s.failure || s.lasts || s.at.elapsed().is_ok_and(|age| age < NOTICE_SHOWN))
    }

    /// A moment's word, which fades on its own. Never a failure: that is
    /// [`AppFrame::report`]ed, and stays.
    pub fn toast(&mut self, text: &str, cx: &mut Context<Self>) {
        let at = Instant::now();
        self.toast = Some(Toast {
            text: text.to_string(),
            at,
            reset: None,
        });
        self.toast_task = Some(cx.spawn(async move |this, cx| {
            // Two wakes: one to start fading, one to go.
            cx.background_executor()
                .timer(Duration::from_millis(
                    motion::TOAST_IN + motion::TOAST_SHOWN,
                ))
                .await;
            let _ = this.update(cx, |_, cx| cx.notify());
            cx.background_executor()
                .timer(Duration::from_millis(motion::TOAST_OUT))
                .await;
            let _ = this.update(cx, |f, cx| {
                if f.toast.as_ref().is_some_and(|t| t.at == at) {
                    f.toast = None;
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Says a surface's new size. While the words show, the reset key they
    /// name runs `reset` (none: the size is its usual one), wherever the
    /// keyboard is: the wheel zooms what the pointer is over, which may not
    /// have the keyboard.
    pub fn zoomed(&mut self, text: &str, reset: Option<Run>, cx: &mut Context<Self>) {
        self.toast(text, cx);
        if let Some(toast) = &mut self.toast {
            toast.reset = reset;
        }
    }

    /// What the reset key does while the note of a zoom shows.
    pub fn zoom_reset(&self) -> Option<Run> {
        self.toast.as_ref()?.reset.clone()
    }

    /// Opens a surface over the others.
    pub fn open(&mut self, s: Surface, cx: &mut Context<Self>) {
        let closed: Vec<Surface> = self
            .stack
            .iter()
            .filter(|x| layers::Layer::passing(*x))
            .cloned()
            .collect();
        self.stack.open(s);
        cx.emit(FrameEvent::Layers { closed });
        cx.notify();
    }

    /// Closes the surface of this kind and whatever opened above it.
    pub fn close(&mut self, kind: &str, cx: &mut Context<Self>) {
        let closed = self.stack.close(kind);
        if !closed.is_empty() {
            cx.emit(FrameEvent::Layers { closed });
            cx.notify();
        }
    }

    /// Page `owner` is no longer shown: its menus close, and its other
    /// popups (a form, an editor with a draft) leave the window without
    /// being dismissed, until [`AppFrame::unpark`].
    pub fn park(&mut self, owner: &str, cx: &mut Context<Self>) {
        self.hidden.insert(owner.to_string());
        let mine = format!("{owner}/popup/");
        let theirs = |s: &Surface| matches!(s, Surface::Popup(p) if p.name().starts_with(&mine));
        let menus = self.stack.take(|s| theirs(s) && layers::Layer::passing(s));
        let kept = self.stack.take(theirs);
        if menus.is_empty() && kept.is_empty() {
            return;
        }
        if !kept.is_empty() {
            self.parked
                .entry(owner.to_string())
                .or_default()
                .extend(kept);
        }
        cx.emit(FrameEvent::Layers {
            closed: menus.into_iter().rev().collect(),
        });
        cx.notify();
    }

    /// Page `owner` is shown again: its parked popups stand where they
    /// were, over whatever opened since.
    pub fn unpark(&mut self, owner: &str, cx: &mut Context<Self>) {
        self.hidden.remove(owner);
        let Some(kept) = self.parked.remove(owner) else {
            return;
        };
        for s in kept {
            self.stack.open(s);
        }
        cx.emit(FrameEvent::Layers { closed: vec![] });
        cx.notify();
    }

    /// Whether page `owner` is parked: not shown, its popups waiting.
    pub fn is_parked(&self, owner: &str) -> bool {
        self.hidden.contains(owner)
    }

    /// Opens `popup` over the others, named `<owner>/popup/<n>`.
    pub fn open_popup(&mut self, owner: &str, popup: Popup, cx: &mut Context<Self>) -> PopupId {
        let id = PopupId(self.next_popup);
        self.next_popup += 1;
        self.open(Surface::Popup(Open::new(popup, id, owner)), cx);
        id
    }

    /// Opens `popup` for page `owner` while it is parked: it waits with
    /// the page's other popups and stands when the page is shown. A menu
    /// is a moment's, and never stands.
    pub fn open_parked(&mut self, owner: &str, popup: Popup) -> PopupId {
        let id = PopupId(self.next_popup);
        self.next_popup += 1;
        let open = Surface::Popup(Open::new(popup, id, owner));
        if !layers::Layer::passing(&open) {
            self.parked.entry(owner.to_string()).or_default().push(open);
        }
        id
    }

    /// Closes popup `id` and whatever opened above it, if it is open,
    /// standing or parked.
    pub fn close_popup(&mut self, id: PopupId, cx: &mut Context<Self>) {
        let standing = self.stack.iter().find_map(|s| match s {
            Surface::Popup(p) if p.id() == id => Some(p.name().to_string()),
            _ => None,
        });
        if let Some(name) = standing {
            self.close(&name, cx);
            return;
        }
        for kept in self.parked.values_mut() {
            let at = kept
                .iter()
                .position(|s| matches!(s, Surface::Popup(p) if p.id() == id));
            if let Some(i) = at {
                let closed = kept.drain(i..).rev().collect();
                cx.emit(FrameEvent::Layers { closed });
                cx.notify();
                break;
            }
        }
        self.parked.retain(|_, kept| !kept.is_empty());
    }

    /// Popup `id`, while it is open, standing or parked.
    pub fn popup(&self, id: PopupId) -> Option<&Open> {
        self.stack
            .iter()
            .chain(self.parked.values().flatten())
            .find_map(|s| match s {
                Surface::Popup(p) if p.id() == id => Some(p),
                _ => None,
            })
    }

    /// A menu on what it came from: that thing outlined, the menu flush
    /// against it.
    pub fn menu_on(
        &mut self,
        owner: &str,
        rows: Vec<MenuRow>,
        spot: Spot,
        keyed: bool,
        cx: &mut Context<Self>,
    ) -> PopupId {
        let menu = if keyed {
            Menu::new(rows).keyed()
        } else {
            Menu::new(rows)
        };
        self.open_popup(owner, Popup::menu(spot, menu), cx)
    }

    /// Closes the open menu, if one is.
    pub fn close_menu(&mut self, cx: &mut Context<Self>) {
        let menu = self.stack.iter().find_map(|s| match s {
            Surface::Popup(p) if p.is_menu() => Some(p.name().to_string()),
            _ => None,
        });
        if let Some(name) = menu {
            self.close(&name, cx);
        }
    }

    /// Escape: the top surface closes. False when nothing was open.
    pub fn dismiss(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(top) = self.stack.dismiss() else {
            return false;
        };
        cx.emit(FrameEvent::Layers { closed: vec![top] });
        cx.notify();
        true
    }

    /// What has the keyboard while the stack stands as it does: the top
    /// surface that takes it.
    pub fn top_focus(&self) -> Option<FocusHandle> {
        self.stack.iter().rev().find_map(|s| s.focus().cloned())
    }

    /// Something whose name starts with `prefix`, other than a menu, is
    /// on the stack.
    pub fn has_open(&self, prefix: &str) -> bool {
        self.stack
            .iter()
            .chain(self.parked.values().flatten())
            .any(|s| !layers::Layer::passing(s) && layers::Layer::kind(s).starts_with(prefix))
    }
}

/// The stack changed (a [`FrameEvent::Layers`]): a popup just opened
/// remembers what had the keyboard, to give it back when it closes; what
/// closed runs its dismiss; then the keyboard goes to the top surface that
/// takes it. With none to take it, a closed popup that had the keyboard
/// gives it back to where it was as it opened; a dismiss that moved the
/// keyboard itself keeps it there; a surface closing with the keyboard
/// elsewhere leaves it there; else it goes to `page`. `window_focus` is
/// the window's own focus, never a place to give the keyboard back to.
pub fn settle(
    frame: &Entity<AppFrame>,
    closed: &[Surface],
    window_focus: &FocusHandle,
    page: impl FnOnce(&App) -> FocusHandle,
    window: &mut Window,
    cx: &mut App,
) {
    let before = window.focused(cx);
    // The keyboard was in a surface that closed, or nowhere.
    let lost = before.is_none() || closed.iter().any(|s| s.has_keyboard(window, cx));
    // Where it was before the first of the closed surfaces opened.
    let earlier = closed.iter().rev().find_map(Surface::back).cloned();
    // What opened now goes back where the keyboard was: where a surface
    // that closed as it opened (a finder that opened it) took it from.
    let origin = match (&before, lost) {
        (Some(_), true) => earlier.clone(),
        (Some(f), false) => Some(f.downgrade()),
        (None, _) => None,
    }
    .unwrap_or_else(|| window_focus.downgrade());
    frame.update(cx, |f, _| {
        for s in f.stack.iter_mut() {
            // One that took the keyboard before it opened hides where it
            // was: it goes to the page, as a window-level press does.
            let took = before.is_some() && s.focus() == before.as_ref();
            let back = match s {
                Surface::Popup(p) => &mut p.back,
                Surface::Layer(l) => &mut l.back,
            };
            if back.is_none() {
                *back = Some(match took {
                    true => window_focus.downgrade(),
                    false => origin.clone(),
                });
            }
        }
    });
    // The window itself (a press on a bar leaves it there) is no place to
    // go back to: the page takes it.
    let back = earlier
        .and_then(|b| b.upgrade())
        .filter(|f| f != window_focus);
    for s in closed {
        if let Some(run) = s.dismiss() {
            run(window, cx);
        }
    }
    let moved = window.focused(cx) != before;
    let to = match frame.read(cx).top_focus() {
        Some(f) => f,
        None if moved || !lost => return,
        None => back.unwrap_or_else(|| page(cx)),
    };
    window.focus(&to, cx);
}

/// The keyboard goes to the closest element still drawn around what had it,
/// at the last to `root`, the element the window's keys are heard
/// on, whenever what had it is no longer drawn: a send of a week the page
/// left (the page still hears its own keys), a popup whose content
/// went away while it stayed on the stack, a field a page stopped drawing.
/// Without it the keys reach no element at all, so Escape could not close
/// the top surface (ahjo-ynug). Fires on the frame that lost it, not on a
/// timer. Keep the subscription for the window's life.
pub fn keep_keyboard<T: 'static>(
    root: FocusHandle,
    window: &mut Window,
    cx: &mut Context<T>,
) -> gpui::Subscription {
    cx.on_focus_lost(window, move |_, window, cx| {
        let around = window.focus_lost_restore_target(cx);
        window.focus(&around.unwrap_or_else(|| root.clone()), cx);
    })
}

/// A key for the frame, from an app that has no chords of its own to
/// weigh it against (Desk, Brain): the open menu's keys, and Escape
/// closing the top surface. True when it was the frame's; the app stops
/// it there.
pub fn key(frame: &Entity<AppFrame>, e: &KeyDownEvent, window: &mut Window, cx: &mut App) -> bool {
    let k = KeyLike::of(e);
    if menu_key(frame, &k, window, cx) || copy_key(frame, &k, window, cx) {
        return true;
    }
    if k.key != "escape" || k.alt || k.ctrl || k.platform {
        return false;
    }
    // A layer that keeps Escape for its content closes on Shift+Escape.
    let closes = match frame.read(cx).stack.top() {
        Some(top) => top.escape_closes() != k.shift,
        None => false,
    };
    closes && dismiss_top(frame, window, cx)
}

/// Tab and Shift+Tab that nothing with the keyboard took (a terminal and a
/// code editor take theirs): the keyboard goes to the window's next control,
/// or the one before. Not while something is open over the page, which the
/// keyboard would leave. True when it was this key.
pub fn tab_key(
    frame: &Entity<AppFrame>,
    e: &KeyDownEvent,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let held = e.keystroke.modifiers;
    if e.keystroke.key != "tab" || held.control || held.alt || held.platform {
        return false;
    }
    tab_on(Some(frame), held.shift, window, cx)
}

/// The keyboard goes to the window's next control, or `back` to the one
/// before, unless something is open over the page of `frame`. True when it
/// went.
pub(crate) fn tab_on(
    frame: Option<&Entity<AppFrame>>,
    back: bool,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    if frame.is_some_and(|f| !f.read(cx).stack.is_empty()) {
        return false;
    }
    match back {
        true => window.focus_prev(cx),
        false => window.focus_next(cx),
    }
    true
}

/// The note of a zoom says the reset key puts it back: while it shows, the
/// key does, wherever the keyboard and the pointer are. One press resets one
/// thing: held, it does not go on to what else has a zoom. True when the key
/// was the note's.
pub fn reset_key(
    frame: &Entity<AppFrame>,
    e: &KeyDownEvent,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    if zoom::from_key(&e.keystroke, window, cx) != Some(Zoom::Reset) {
        return false;
    }
    if e.is_held {
        return true;
    }
    let Some(reset) = frame.read(cx).zoom_reset() else {
        return false;
    };
    window.defer(cx, move |window, cx| reset(window, cx));
    true
}

/// Ctrl+C while words on the notices or on a label (`select::label`) are
/// selected: they are copied. True when it was theirs; with nothing
/// selected there the key goes on to what has the keyboard. Every app calls it with its keys (Desk and
/// Brain through [`key`], Swarm's shell before its chords).
pub fn copy_key(frame: &Entity<AppFrame>, k: &KeyLike, window: &Window, cx: &mut App) -> bool {
    if k.key != "c" || !k.ctrl || k.shift || k.alt || k.platform {
        return false;
    }
    let f = frame.read(cx);
    // Only words that show: a notice gone since it was last drawn has
    // nothing left to copy.
    let shows = f.status_shown().is_some() || f.toast.is_some();
    let noticed = {
        let sel = f.notice_select.borrow();
        sel.copied()
            .filter(|_| shows && select::keyboard_on(&sel, window, cx))
    };
    if let Some(words) = noticed {
        select::copy(words, cx);
        return true;
    }
    select::copy_loose(window, cx)
}

/// Escape: the top surface closes, unless it is a popup that keeps itself
/// open now ([`Popup::may_close`]). False when nothing was open.
pub fn dismiss_top(frame: &Entity<AppFrame>, window: &mut Window, cx: &mut App) -> bool {
    let top = frame.read(cx).stack.top().cloned();
    match &top {
        None => return false,
        Some(Surface::Popup(p)) if !p.lets_close(window, cx) => return true,
        Some(Surface::Popup(p)) => {
            if let Some(run) = &p.popup.escape {
                run(window, cx);
            }
        }
        Some(_) => {}
    }
    frame.update(cx, |f, cx| f.dismiss(cx))
}

/// A press outside popup `id`, or on its close control: it closes, as
/// Escape does, unless it keeps itself open now ([`Popup::may_close`]).
pub fn ask_close(frame: &Entity<AppFrame>, id: PopupId, window: &mut Window, cx: &mut App) {
    let popup = frame.read(cx).popup(id).cloned();
    if popup.is_some_and(|p| p.lets_close(window, cx)) {
        frame.update(cx, |f, cx| f.close_popup(id, cx));
    }
}

/// The menu on top of the stack, if a menu is.
fn top_menu(f: &mut AppFrame) -> Option<&mut Menu> {
    match f.stack.top_mut() {
        Some(Surface::Popup(Open {
            popup:
                Popup {
                    content: Content::Menu(m),
                    ..
                },
            ..
        })) => Some(m),
        _ => None,
    }
}

/// The keys of a menu on top, in the menu the keyboard is in: Up and Down
/// move its keyboard row, Enter, Space or Right picks it, and Left or
/// Escape closes a sub-menu the keyboard went into ([`Menu::input`]).
/// True if the key was the menu's.
pub fn menu_key(frame: &Entity<AppFrame>, k: &KeyLike, window: &mut Window, cx: &mut App) -> bool {
    if k.alt || k.ctrl || k.shift || k.platform {
        return false;
    }
    let Some(key) = menu::Key::named(&k.key) else {
        return false;
    };
    // A held key moves the lit row but never picks: holding a row's key
    // must not arm a destructive row and then run it.
    if k.repeat && !matches!(key, menu::Key::Up | menu::Key::Down) {
        return top_menu_open(frame, cx);
    }
    menu_input(frame, menu::Input::Key(key), window, cx)
}

/// Whether a menu is on top, so a key held over it is the menu's.
fn top_menu_open(frame: &Entity<AppFrame>, cx: &mut App) -> bool {
    frame.update(cx, |f, _| top_menu(f).is_some())
}

/// A click on row `i` of the menu at `path` in the menu on top (the
/// top menu itself for none).
pub fn menu_pick(
    frame: &Entity<AppFrame>,
    path: &[usize],
    i: usize,
    window: &mut Window,
    cx: &mut App,
) {
    menu_input(frame, menu::Input::Pick(path, i), window, cx);
}

/// `input` to the menu on top, and what it comes to: a row that runs
/// closes the menu first and runs after, so what it opens stands on a
/// stack without it. True if the input was the menu's.
fn menu_input(
    frame: &Entity<AppFrame>,
    input: menu::Input,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let outcome = frame.update(cx, |f, cx| {
        let outcome = match top_menu(f) {
            Some(m) => m.input(input),
            None => Outcome::Ignored,
        };
        match &outcome {
            Outcome::Run(_) => f.close_menu(cx),
            Outcome::Changed => cx.notify(),
            Outcome::Ignored => {}
        }
        outcome
    });
    match outcome {
        Outcome::Ignored => false,
        Outcome::Changed => true,
        Outcome::Run(run) => {
            window.defer(cx, move |window, cx| run(window, cx));
            true
        }
    }
}

/// What the app has to say, at the bottom right of what holds it, over the
/// page: the status line (a failure stays until it is closed or replaced,
/// other words go after a while) and a toast. Nothing when all is well.
pub fn notices(frame: &Entity<AppFrame>, cx: &mut App) -> Option<AnyElement> {
    if over_window_holds(frame, cx) {
        return None;
    }
    let column = notice_column(frame, size::NOTICE, cx)?
        .absolute()
        .right(px(size::HEAD_PAD))
        .bottom(px(size::HEAD_PAD))
        .items_end()
        // What lies under a notice is not pressed through it; the wheel
        // still scrolls it.
        .block_mouse_except_scroll();
    Some(deferred(column).with_priority(NOTICES).into_any_element())
}

/// What stands over a page, in its box (relative): the layers covering it
/// and the notices. While a layer is open what the status line says stands
/// under the layer's room, which gives way to it: in sight, and on none of
/// the layer's buttons. The page itself keeps its size, so no terminal in
/// it is resized. A layer the page shows through gives no way: the notices
/// stand over its corner, and hide no other row of the terminals in it and
/// behind it. A toast alone moves nothing.
pub fn over_page(frame: &Entity<AppFrame>, window: &Window, cx: &mut App) -> Vec<AnyElement> {
    let layers = stack(frame, Cover::Page, window, cx).layers;
    match said_over(frame, Cover::Page, cx) {
        Some(depth) if !over_window_holds(frame, cx) => {
            vec![above_notices(frame, depth, layers, cx)]
        }
        _ => {
            let mut out: Vec<_> = layers.into_iter().map(|(_, l)| l).collect();
            out.extend(notices(frame, cx));
            out
        }
    }
}

/// What stands over the whole window, at the end of its root element
/// (relative): the layers covering it and the popups. A layer there gives
/// way to what the status line says as one over the page does
/// ([`over_page`]), and nothing else shows it meanwhile.
pub fn over_window(frame: &Entity<AppFrame>, window: &Window, cx: &mut App) -> Vec<AnyElement> {
    let over = stack(frame, Cover::Window, window, cx);
    let mut out = match said_over(frame, Cover::Window, cx) {
        Some(depth) => vec![above_notices(frame, depth, over.layers, cx)],
        None => over.layers.into_iter().map(|(_, l)| l).collect(),
    };
    out.extend(over.beside);
    out
}

/// The notices stand under a layer over the whole window.
fn over_window_holds(frame: &Entity<AppFrame>, cx: &App) -> bool {
    said_over(frame, Cover::Window, cx).is_some()
}

/// The depth on the stack of the last layer over `cover` that has a room,
/// while the status line says something: that stands over the layer.
fn said_over(frame: &Entity<AppFrame>, cover: Cover, cx: &App) -> Option<usize> {
    let f = frame.read(cx);
    f.status_shown()?;
    let last = f.stack.iter().enumerate().filter(
        |(_, s)| matches!(s, Surface::Layer(l) if l.cover == cover && l.shape != Shape::InPlace),
    );
    last.map(|(depth, _)| depth).last()
}

/// `layers` in a room that ends above the notices, but for those the page
/// shows through, which keep the whole of it.
fn above_notices(
    frame: &Entity<AppFrame>,
    depth: usize,
    layers: Vec<(Shape, AnyElement)>,
    cx: &mut App,
) -> AnyElement {
    let covered = layers.iter().any(|(shape, _)| *shape == Shape::Cover);
    let (whole, above): (Vec<_>, Vec<_>) = layers
        .into_iter()
        .partition(|(shape, _)| *shape == Shape::SeeThrough);
    let drawn = |layers: Vec<(Shape, AnyElement)>| layers.into_iter().map(|(_, l)| l);
    let bg = theme(cx).bg;
    let column = notice_column(frame, size::NOTICE, cx).map(|column| {
        let strip = div()
            .flex_none()
            .w_full()
            .flex()
            .justify_end()
            .p(px(size::HEAD_PAD))
            // Under a cover the page stays hidden here too.
            .when(covered, |d| d.bg(bg).occlude())
            .child(column.min_w_0().items_end().block_mouse_except_scroll());
        // Over all that is drawn under the layer and what takes a press
        // outside its card, and under what opened over it.
        deferred(strip).with_priority(STACK + depth)
    });
    let room = div().relative().flex_1().min_h_0();
    div()
        .absolute()
        .inset_0()
        .flex()
        .flex_col()
        .children(drawn(whole))
        .child(room.children(drawn(above)))
        .children(column)
        .into_any_element()
}

/// The same notices in the flow of what holds them, as wide as it: for
/// an app that gives them a place of their own, pushing what is under them
/// down rather than covering it (Desk's, at the top of the answer, where
/// nothing drawn outside the window can cover them).
pub fn notices_in(frame: &Entity<AppFrame>, cx: &mut App) -> Option<AnyElement> {
    if over_window_holds(frame, cx) {
        return None;
    }
    let column = notice_column(frame, f32::INFINITY, cx)?;
    Some(column.w_full().into_any_element())
}

/// The notices, each at most `most` wide.
fn notice_column(
    frame: &Entity<AppFrame>,
    most: f32,
    cx: &mut App,
) -> Option<gpui::Stateful<gpui::Div>> {
    let t = theme(cx).clone();
    let f = frame.read(cx);
    let status = f.status_shown().cloned();
    let toast = f.toast.clone();
    if status.is_none() && toast.is_none() {
        // Nothing shows: what was selected on a notice now gone goes
        // with it, so Ctrl+C reaches what has the keyboard again.
        let mut sel = f.notice_select.borrow_mut();
        sel.begin();
        sel.clear();
        return None;
    }
    let sel = f.notice_select.clone();
    sel.borrow_mut().begin();
    // The status line's words and the toast's each take the keyboard when
    // pressed (not the notice's buttons, which leave it where it was).
    if sel.borrow().focus.is_empty() {
        let (status, toast) = (cx.focus_handle(), cx.focus_handle());
        sel.borrow_mut().focus = vec![status, toast];
    }
    let focus = sel.borrow().focus.clone();
    let mut column = div().flex().flex_col().gap(px(size::HEAD_GAP));
    if let Some(Status {
        at,
        text,
        failure,
        lasts,
        action,
        other,
        closed,
        pictures,
        until_back: _,
    }) = status
    {
        let mut notice = kit::panel(&t)
            .max_w(px(most))
            .id("status")
            .debug_selector(|| "status".into())
            .px(px(size::HEAD_PAD))
            .py(px(size::HEAD_GAP))
            .flex()
            .items_center()
            .gap(px(size::HEAD_GAP));
        // The words take the width; what they offer goes under them, so a
        // long action never squeezes them into a column of their own.
        let mut said = div()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(size::HEAD_GAP))
            .flex_grow(1.)
            .min_w_0()
            .child(
                div()
                    .id("status-text")
                    .debug_selector(|| "status-text".into())
                    .track_focus(&focus[0])
                    .w_full()
                    .text_color(if failure { t.error } else { t.text })
                    .child(
                        sel.borrow_mut()
                            .text(text.clone(), vec![], "\n", t.selection),
                    ),
            );
        let frame = frame.downgrade();
        let offers = [("status-action", action), ("status-other", other)];
        let offers: Vec<_> = (offers.into_iter())
            .filter_map(|(id, offer)| Some((id, offer?)))
            .map(|(id, (label, run))| {
                let frame = frame.clone();
                kit::button(&t, id, label, kit::Kind::Plain)
                    .debug_selector(move || id.into())
                    .on_click(move |_, window, cx| {
                        // Taken up, an offer has no more to say. A failure is
                        // still one, and who said what is under way takes
                        // that back. Before it runs: it may say something.
                        if !failure && !lasts {
                            let _ = frame.update(cx, |f, cx| f.withdraw(at, cx));
                        }
                        let run = run.clone();
                        window.defer(cx, move |window, cx| run(window, cx));
                    })
            })
            .collect();
        if !offers.is_empty() {
            said = said.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(size::HEAD_GAP))
                    .children(offers),
            );
        }
        if !pictures.is_empty() {
            let framed = pictures.into_iter().map(|picture| {
                div()
                    .border_1()
                    .border_color(t.divider)
                    .child(img(picture).max_w(px(PICTURE.0)).max_h(px(PICTURE.1)))
            });
            notice = notice.child(
                div()
                    .debug_selector(|| "status-pictures".into())
                    .flex()
                    .flex_none()
                    .gap(px(size::HEAD_GAP))
                    .children(framed),
            );
        }
        notice = notice.child(said);
        // Every word on it closes, a failure and words not yet stale alike.
        notice = notice.child(kit::close(&t, "status-close", None).on_click(
            move |_, window, cx| {
                let _ = frame.update(cx, |f, cx| f.withdraw(at, cx));
                if let Some(run) = closed.clone() {
                    window.defer(cx, move |window, cx| run(window, cx));
                }
            },
        ));
        column = column.child(notice);
    }
    // The toast's words after the status line's, as they stand.
    let toast = toast.map(|toast| {
        let words = sel
            .borrow_mut()
            .text(toast.text.clone(), vec![], "\n", t.selection);
        render_toast(&t, &toast, most, words, &focus[1])
    });
    Some(selecting(column.children(toast), frame, sel))
}

/// The notices' words take the mouse as prose does (`select::track`): a
/// drag selects, a double press a word, a triple press a whole notice. A
/// press anywhere else lets the selection go, so Ctrl+C there is not
/// taken from what it lands on. A right click opens `select::copy_menu`.
fn selecting(
    column: gpui::Div,
    frame: &Entity<AppFrame>,
    sel: Rc<RefCell<Selectable>>,
) -> gpui::Stateful<gpui::Div> {
    let owner = frame.entity_id();
    let (out, menu) = (sel.clone(), sel.clone());
    let column = column.id("notices").on_mouse_down_out(move |_, _, cx| {
        if !out.borrow().selection.is_empty() {
            out.borrow_mut().clear();
            cx.notify(owner);
        }
    });
    select::track(column, &sel, owner, |_, _| {})
        .on_mouse_down(MouseButton::Right, move |e, window, cx| {
            select::copy_menu(&menu, e.position, window, cx)
        })
}

/// A toast: a word that something happened, fading on its own.
fn render_toast(
    t: &Theme,
    toast: &Toast,
    most: f32,
    words: gpui::StyledText,
    focus: &FocusHandle,
) -> AnyElement {
    let fade_at = Duration::from_millis(motion::TOAST_IN + motion::TOAST_SHOWN);
    let leaving = toast.at.elapsed() >= fade_at;
    let panel = kit::panel(t)
        .max_w(px(most))
        .id("toast")
        .debug_selector(|| "toast".into())
        .px(px(size::HEAD_PAD))
        .py(px(size::HEAD_GAP))
        .child({
            let said = format!("toast-{}", toast.text);
            div()
                .debug_selector(move || said)
                .track_focus(focus)
                .child(words)
        });
    // Each toast rises in, and fades as it goes.
    let id = ElementId::Name(format!("toast-{:?}-{leaving}", toast.at).into());
    if leaving {
        panel
            .with_animation(
                id,
                Animation::new(Duration::from_millis(motion::TOAST_OUT)),
                |d, x| d.opacity(1. - x),
            )
            .into_any_element()
    } else {
        panel
            .with_animation(
                id,
                Animation::new(Duration::from_millis(motion::TOAST_IN))
                    .with_easing(ease_out_quint()),
                |d, x| d.opacity(x).mt(px(motion::PANEL_DROP * (1. - x))),
            )
            .into_any_element()
    }
}

/// Each window's frame, as its stack was last drawn: what a kit element
/// that opens a menu of its own (a text field's right click) opens it on.
#[derive(Default)]
struct Frames(HashMap<gpui::WindowId, gpui::WeakEntity<AppFrame>>);

impl gpui::Global for Frames {}

/// The frame of `window`, once its stack has been drawn.
pub fn of(window: &Window, cx: &App) -> Option<Entity<AppFrame>> {
    let id = window.window_handle().window_id();
    cx.try_global::<Frames>()?.0.get(&id)?.upgrade()
}

/// What [`stack`] drew.
struct Over {
    /// The layers, each with its shape, for the room they are over.
    layers: Vec<(Shape, AnyElement)>,
    /// What is placed in the window itself, whatever room the layers have.
    /// It goes after them: at one priority the later is on top.
    beside: Vec<AnyElement>,
}

/// What is on the stack over `cover`, bottom first, each over what opened
/// before it: the layers covering it, and with the window the popups.
fn stack(frame: &Entity<AppFrame>, cover: Cover, window: &Window, cx: &mut App) -> Over {
    if cover == Cover::Window {
        let id = window.window_handle().window_id();
        let frames = &mut cx.default_global::<Frames>().0;
        if frames
            .get(&id)
            .is_none_or(|f| f.upgrade().as_ref() != Some(frame))
        {
            frames.insert(id, frame.downgrade());
        }
    }
    let surfaces: Vec<Surface> = frame.read(cx).stack.iter().cloned().collect();
    if cover == Cover::Window {
        popup::follow::keep(surfaces.iter().filter_map(|s| match s {
            Surface::Popup(p) => Some(p.popup.spot),
            Surface::Layer(_) => None,
        }));
    }
    let (mut layers, mut beside) = (vec![], vec![]);
    for (depth, s) in surfaces.into_iter().enumerate() {
        if cover == Cover::Window
            && let Surface::Layer(l) = &s
            && l.shape.closes_outside()
        {
            beside.push(outside(frame, l.name.clone(), depth));
        }
        match s {
            Surface::Layer(l) if l.cover == cover => {
                let id = l.view.entity_id().as_u64() as usize;
                let shape = l.shape;
                let layer = render_layer(frame, l, cx);
                layers.push((
                    shape,
                    deferred(
                        div().absolute().inset_0().child(layer).with_animation(
                            ("layer-in", id),
                            Animation::new(Duration::from_millis(motion::PANEL_IN))
                                .with_easing(ease_out_quint()),
                            |d, x| d.opacity(x),
                        ),
                    )
                    .with_priority(STACK + depth)
                    .into_any_element(),
                ))
            }
            Surface::Popup(p) if cover == Cover::Window => {
                beside.push(render_popup(frame, depth, p, window, cx))
            }
            _ => {}
        }
    }
    if cover == Cover::Window {
        let things = frame
            .read(cx)
            .stack
            .iter()
            .filter_map(|s| match s {
                Surface::Popup(p) => popup::follow::now(p.popup.spot).outlined(),
                Surface::Layer(_) => None,
            })
            .collect();
        crate::pointer::opened_from(window, things, cx);
        beside.push(web_views(frame));
    }
    Over { layers, beside }
}

/// What takes a press outside the card of layer `name`, `depth` on the
/// stack: the whole window under it, the bars and columns a page's own room
/// leaves out too, and over all that opened before it.
fn outside(frame: &Entity<AppFrame>, name: String, depth: usize) -> AnyElement {
    let mut cover = div()
        .absolute()
        .inset_0()
        .debug_selector(|| "layer-outside".into())
        .occlude();
    for button in [MouseButton::Left, MouseButton::Right] {
        let (frame, name) = (frame.clone(), name.clone());
        cover = cover.on_mouse_down(button, move |_, _, cx| {
            cx.stop_propagation();
            frame.update(cx, |f, cx| f.close(&name, cx))
        });
    }
    // Just under its own layer. Drawn after what is under it, it lies over
    // that at the same priority.
    deferred(cover)
        .with_priority(STACK + depth - 1)
        .into_any_element()
}

/// Drawn after the whole stack, every frame: each web view shows where it
/// was painted unless something on the stack overlaps it, and a press on
/// the app takes the keyboard back from a page.
fn web_views(frame: &Entity<AppFrame>) -> AnyElement {
    let frame = frame.clone();
    deferred(
        canvas(
            |_, _, _| {},
            move |_, _, window, cx| {
                let f = frame.read(cx);
                let names: Vec<&str> = f.stack.iter().map(layers::Layer::kind).collect();
                let mut drawn = f.drawn.borrow_mut();
                drawn.retain(|name, _| names.contains(&name.as_str()));
                let covers: Vec<_> = drawn.values().copied().collect();
                drop(drawn);
                crate::web_view::settle(&covers, window);
                window.on_mouse_event(|_: &MouseDownEvent, phase, window, _| {
                    if phase == gpui::DispatchPhase::Capture {
                        crate::web_view::pressed(window);
                    }
                });
            },
        )
        .absolute()
        .size_0(),
    )
    .with_priority(WEB_VIEWS)
    .into_any_element()
}

/// Keeps where the surface `name` is drawn, filling what holds it.
fn record(frame: &Entity<AppFrame>, name: String, cx: &App) -> impl IntoElement {
    let drawn = frame.read(cx).drawn.clone();
    canvas(
        |_, _, _| {},
        move |bounds, _, _, _| {
            drawn
                .borrow_mut()
                .insert(name, (bounds, crate::web_view::paint_order()));
        },
    )
    .absolute()
    .inset_0()
}

/// A layer as its [`Shape`] says, with the close control the shell draws
/// on it. The control closes it through the stack, as Escape does, so its
/// dismiss runs and the keyboard settles the same way.
fn render_layer(frame: &Entity<AppFrame>, layer: Layer, cx: &mut App) -> AnyElement {
    let t = theme(cx).clone();
    // Named as its page names it: `peek-close` for `terminals/peek`.
    let short = layer
        .name
        .rsplit('/')
        .next()
        .unwrap_or(&layer.name)
        .to_string();
    let close = {
        let frame = frame.clone();
        let name = layer.name.clone();
        kit::close(&t, format!("{short}-close"), None)
            .on_click(move |_, _, cx| frame.update(cx, |f, cx| f.close(&name, cx)))
    };
    let drops = |d: Div| match layer.drops.clone() {
        Some(dropped) => {
            d.on_drop(move |paths: &ExternalPaths, window, cx| dropped(paths, window, cx))
        }
        None => d,
    };
    match layer.shape {
        Shape::InPlace => layer.view.into_any_element(),
        // A cover hides the room, so it takes every press in it: what is
        // under it never hears one.
        Shape::Cover | Shape::SeeThrough => drops(div().absolute().inset_0())
            .occlude()
            // Recorded before its view: a web view the layer carries is
            // painted after the record, so the layer does not hide it.
            .child(record(frame, layer.name.clone(), cx))
            .child(layer.view)
            .when(layer.shape == Shape::Cover, |d| {
                let inset = px(COVER_CLOSE_INSET);
                d.child(close.absolute().top(inset).right(inset))
            })
            .into_any_element(),
        Shape::Card { middle, .. } => {
            let room = drops(div())
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .when(middle, |d| d.items_center())
                .when(!middle, |d| d.items_start().pt(px(card_top(layer.cover))));
            // The card occludes the room under it, so it takes drops too.
            let drawn = record(frame, layer.name.clone(), cx);
            room.child(
                drops(kit::panel(&t))
                    .relative()
                    .child(drawn)
                    .id(ElementId::Name(format!("{short}-card").into()))
                    .debug_selector(move || format!("{short}-card"))
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .flex()
                    .items_start()
                    .child(div().min_w_0().child(layer.view))
                    .child(close.m(px(CLOSE_INSET))),
            )
            .into_any_element()
        }
    }
}

/// How far below its room's top a card not in the middle stands: clear of
/// a window's own bar when it covers the window.
fn card_top(cover: Cover) -> f32 {
    match cover {
        Cover::Page => size::CARD_TOP,
        Cover::Window => size::TAB_BAR + size::CARD_TOP,
    }
}

/// The tallest a card at the top of a room `room` high may grow: what the
/// room leaves under the card's top, with as much clear at its foot.
pub fn card_tallest(cover: Cover, room: Pixels) -> Pixels {
    room - px(2. * card_top(cover))
}

/// A popup, drawn by [`popup::draw`]: a menu's rows drawn here, a press
/// outside or on its close control asking the stack.
fn render_popup(
    frame: &Entity<AppFrame>,
    depth: usize,
    mut open: Open,
    window: &Window,
    cx: &mut App,
) -> AnyElement {
    // Where its thing stands now, the page under it laid out again.
    open.popup.spot = popup::follow::now(open.popup.spot);
    let id = open.id();
    let content = match &open.popup.content {
        Content::Menu(menu) => render_menu(frame, depth, menu, &[], cx),
        Content::View(view) => view.clone().into_any_element(),
    };
    let ask: popup::draw::AskClose = {
        let frame = frame.clone();
        Rc::new(move |window, cx| ask_close(&frame, id, window, cx))
    };
    let record = record(frame, open.name().to_string(), cx);
    popup::draw::draw(&open, content, record, ask, STACK + depth, window, cx)
}

/// A covering layer's close control, centred in a bar as tall as a tab bar
/// along the room's top, where its head is.
const COVER_CLOSE_INSET: f32 = (size::TAB_BAR - size::CLOSE) / 2.;

/// A menu's rows, the one at `path` in the menu on top; an open
/// sub-menu stands beside its row, in a frame of its own, over the page.
fn render_menu(
    frame: &Entity<AppFrame>,
    depth: usize,
    menu: &Menu,
    path: &[usize],
    cx: &mut App,
) -> AnyElement {
    let t = theme(cx).clone();
    let mut list = div().min_w(px(size::MENU)).py(px(4.)).flex().flex_col();
    // The row's place: the menu's depth on the stack, the rows that
    // opened its sub-menus, then its own.
    let at: String = path.iter().map(|p| format!("{p}-")).collect();
    // One lit row, moved by the pointer's motion and the keys alike; the
    // row whose sub-menu stands open stays lit beside it.
    let lit = menu.lit();
    // The head of each row: its key, in a column only a menu with keys
    // has; a ✓ column only a menu with a checked row has.
    let keyed = menu.rows().iter().any(|r| r.row_key().is_some());
    let checks = menu.rows().iter().any(|r| r.checked);
    // A hint starts under its label.
    let indent = if checks { 22. } else { 0. } + if keyed { 38. } else { 0. };
    let rows = {
        let (frame, path) = (frame.clone(), path.to_vec());
        crate::widgets::pick::Rows::new(
            format!("menu-{depth}-{at}"),
            lit,
            cx,
            move |pick, window, cx| match pick {
                crate::widgets::pick::Pick::Point(i) => {
                    menu_input(&frame, menu::Input::Point(&path, *i), window, cx);
                }
                // A danger row's second click runs it, however soon it
                // follows the first.
                crate::widgets::pick::Pick::Take(i) | crate::widgets::pick::Pick::Act(i) => {
                    menu_pick(&frame, &path, *i, window, cx)
                }
            },
        )
    };
    for (i, row) in menu.rows().iter().enumerate() {
        if row.is_rule() {
            list = list.child(div().my(px(4.)).child(kit::rule(&t)));
            continue;
        }
        let armed = menu.is_armed(i);
        let beside = menu
            .open_child()
            .filter(|(at, _)| *at == i)
            .map(|(_, child)| {
                let mut at = path.to_vec();
                at.push(i);
                sub_menu(frame, depth, child, &at, cx)
            });
        let label = if armed {
            "You sure?".to_string()
        } else {
            row.label.clone()
        };
        let inert = row.inert();
        let colour = if inert {
            t.dim
        } else if row.danger {
            t.error
        } else {
            t.text
        };
        let line = div()
            .h(px(size::ROW))
            .flex()
            .items_center()
            .gap(px(10.))
            .when(checks, |d| {
                d.child(div().w(px(12.)).text_color(t.accent).child(if row.checked {
                    "✓"
                } else {
                    ""
                }))
            })
            .when(keyed, |d| {
                d.child(div().w(px(28.)).flex().children(row.row_key().map(|k| {
                    let name = format!("menu-key-{}", row.label);
                    kit::letter(&t, k.shown()).debug_selector(move || name)
                })))
            })
            .child({
                let name = format!("menu-label-{}", row.label);
                div().flex_1().debug_selector(move || name).child(label)
            })
            .children(
                row.keys_shown(cx)
                    .map(|c| div().text_size(px(size::SMALL)).text_color(t.dim).child(c)),
            )
            .when(row.waits, |d| d.child(kit::waiting_dot(&t)))
            .children(row.info.clone().map(|i| div().text_color(t.text2).child(i)));
        let selector = format!("menu-row-{at}{i}");
        list = list.child(
            rows.row(i)
                .debug_selector(move || selector)
                .px(px(12.))
                .flex()
                .flex_col()
                .text_color(colour)
                .when(inert, |d| d.cursor_default())
                .when(armed, |d| {
                    d.bg(alpha(t.error, 0.15))
                        .child(div().debug_selector(|| "menu-armed".into()))
                })
                .child(line)
                .children(row.hint.clone().map(|h| {
                    let name = format!("menu-hint-{}", row.label);
                    div()
                        .debug_selector(move || name)
                        .max_w(px(280.))
                        .pl(px(indent))
                        .pb(px(6.))
                        .text_size(px(size::SMALL))
                        .text_color(t.dim)
                        .child(h)
                }))
                .children(beside),
        );
    }
    list.into_any_element()
}

/// A sub-menu, beside the right edge of its row and kept in the window:
/// drawn after the menu it opens from, which clips its own rows.
fn sub_menu(
    frame: &Entity<AppFrame>,
    depth: usize,
    menu: &Menu,
    path: &[usize],
    cx: &mut App,
) -> AnyElement {
    let t = theme(cx).clone();
    let rows = render_menu(frame, depth, menu, path, cx);
    div()
        .absolute()
        .top(px(-4.))
        .right_0()
        .child(
            deferred(
                anchored()
                    .snap_to_window_with_margin(px(size::POPUP_EDGE))
                    .child(
                        kit::panel(&t)
                            .id(ElementId::Name(format!("sub-menu-{path:?}").into()))
                            .debug_selector(|| "sub-menu".into())
                            .occlude()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                            .child(rows),
                    ),
            )
            .with_priority(STACK + depth + path.len()),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext;

    #[gpui::test]
    fn a_failure_stays_and_other_words_go_stale(cx: &mut gpui::TestAppContext) {
        let frame = cx.new(|_| AppFrame::default());
        frame.update(cx, |f, cx| f.report(Status::new("Saved"), cx));
        assert!(frame.read_with(cx, |f, _| f.status_shown().is_some()));
        frame.update(cx, |f, _| {
            let s = f.status.as_mut().unwrap();
            s.at -= NOTICE_SHOWN;
        });
        assert!(
            frame.read_with(cx, |f, _| f.status_shown().is_none()),
            "words go once stale"
        );
        frame.update(cx, |f, cx| f.report(Status::failure("Not saved"), cx));
        frame.update(cx, |f, _| {
            let s = f.status.as_mut().unwrap();
            s.at -= NOTICE_SHOWN * 10;
        });
        assert!(
            frame.read_with(cx, |f, _| f.status_shown().is_some()),
            "a failure stays until closed or replaced"
        );
        let at = frame.read_with(cx, |f, _| f.status.as_ref().unwrap().at);
        frame.update(cx, |f, cx| f.withdraw(at, cx));
        assert!(frame.read_with(cx, |f, _| f.status.is_none()));
    }

    /// An app's window showing the notices above some page, its keys
    /// going through [`key`] as Desk's and Brain's do.
    struct Shown {
        frame: Entity<AppFrame>,
        focus: FocusHandle,
        /// The keys the frame let through, as a terminal under it gets them.
        passed: Rc<RefCell<Vec<String>>>,
    }

    impl Render for Shown {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let (frame, passed) = (self.frame.clone(), self.passed.clone());
            // As an app draws its stack: the window's frame is then known.
            let over = over_window(&self.frame, window, cx);
            div()
                .id("window")
                .size_full()
                .flex()
                .flex_col()
                .track_focus(&self.focus)
                .on_key_down(move |e, window, cx| {
                    if !key(&frame, e, window, cx) {
                        passed.borrow_mut().push(e.keystroke.key.clone());
                    }
                })
                .children(notices_in(&self.frame, cx))
                .child(div().id("page").h(px(300.)).w_full())
                .children(over)
        }
    }

    /// The error Perttu could not copy (ahjo-psb9): its words are selected
    /// with the mouse and Ctrl+C copies them; a press elsewhere lets them
    /// go, and a right click offers Copy these words for the whole notice.
    #[gpui::test]
    fn a_failures_words_are_selected_and_copied(cx: &mut gpui::TestAppContext) {
        use gpui::{Modifiers, VisualTestContext, point};
        cx.update(|cx| cx.set_global(Theme::default()));
        let said = r#"Sent, but brain-quality was not told: {"code":"session_failed"}"#;
        let frame = cx.new(|_| AppFrame::default());
        frame.update(cx, |f, cx| f.report(Status::failure(said), cx));
        let shown = frame.clone();
        let passed = Rc::new(RefCell::new(Vec::<String>::new()));
        let seen = passed.clone();
        let (_, cx): (_, &mut VisualTestContext) = cx.add_window_view(move |window, cx| {
            cx.observe(&shown, |_, _, cx| cx.notify()).detach();
            let focus = cx.focus_handle();
            // As every app does: a keyboard whose element went comes back.
            keep_keyboard(focus.clone(), window, cx).detach();
            window.focus(&focus, cx);
            Shown {
                frame: shown,
                focus,
                passed: seen,
            }
        });
        cx.run_until_parked();
        let sel = frame.read_with(cx, |f, _| f.notice_select.clone());
        let (from, to) = sel.borrow().where_is(said).expect("the failure is drawn");
        let none = Modifiers::none();
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-c");
        let copied = cx.read_from_clipboard().and_then(|c| c.text());
        assert_eq!(
            copied.as_deref(),
            Some(said),
            "Ctrl+C copies the selected words"
        );

        cx.simulate_click(point(px(10.), px(250.)), none);
        assert!(
            sel.borrow().selection.is_empty(),
            "a press elsewhere lets the selection go"
        );
        cx.simulate_mouse_down(from, MouseButton::Right, none);
        cx.run_until_parked();
        let menu = frame.read_with(cx, |f, _| match f.stack.top() {
            Some(Surface::Popup(p)) => p.name().to_string(),
            _ => String::new(),
        });
        assert!(
            menu.starts_with("words"),
            "a right click opens the notice's Copy menu: {menu}"
        );
    }

    /// A page that is one button, the notices over its corner.
    struct Under {
        frame: Entity<AppFrame>,
        pressed: Rc<RefCell<usize>>,
    }

    impl Render for Under {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let pressed = self.pressed.clone();
            div()
                .relative()
                .size_full()
                .child(
                    div()
                        .id("under")
                        .size_full()
                        .on_click(move |_, _, _| *pressed.borrow_mut() += 1),
                )
                .children(notices(&self.frame, cx))
        }
    }

    /// A press beside a notice's close button sent a message: the Send
    /// button under the notice took it (ahjo-hbgi).
    #[gpui::test]
    fn a_press_on_a_notice_reaches_nothing_under_it(cx: &mut gpui::TestAppContext) {
        use gpui::{Modifiers, VisualTestContext, point};
        cx.update(|cx| cx.set_global(Theme::default()));
        let frame = cx.new(|_| AppFrame::default());
        let closed = Rc::new(RefCell::new(0));
        let closes = closed.clone();
        frame.update(cx, |f, cx| {
            let closes = closes.clone();
            let failure = Status::failure("Could not rename");
            let failure = failure.on_close(move |_, _| *closes.borrow_mut() += 1);
            f.report(failure, cx);
            f.toast("Copied", cx);
        });
        let pressed = Rc::new(RefCell::new(0));
        let (shown, seen) = (frame.clone(), pressed.clone());
        let (_, cx): (_, &mut VisualTestContext) = cx.add_window_view(move |_, cx| {
            cx.observe(&shown, |_, _, cx| cx.notify()).detach();
            Under {
                frame: shown,
                pressed: seen,
            }
        });
        cx.run_until_parked();
        let none = Modifiers::none();
        cx.simulate_click(point(px(10.), px(10.)), none);
        assert_eq!(*pressed.borrow(), 1, "the page takes a press beside them");
        for notice in ["status", "toast"] {
            let b = cx.debug_bounds(notice).expect("drawn");
            // Its margin, its words, and its last pixels.
            for at in [
                b.origin + point(px(3.), px(3.)),
                b.center(),
                b.bottom_right() - point(px(3.), px(3.)),
            ] {
                cx.simulate_click(at, none);
                assert_eq!(*pressed.borrow(), 1, "a press on {notice} went through");
            }
        }
        let close = cx.debug_bounds("status-close").expect("drawn").center();
        assert_eq!(*closed.borrow(), 0);
        cx.simulate_click(close, none);
        assert!(frame.read_with(cx, |f, _| f.status_shown().is_none()));
        assert_eq!(*closed.borrow(), 1, "and what closing it does is done");
        assert_eq!(*pressed.borrow(), 1);
    }

    /// Ctrl+C is the terminal's unless words that show are selected
    /// (ahjo-psb9 review): with nothing selected, after a selected notice
    /// is closed, and after it is replaced by other words, it passes on.
    #[gpui::test]
    fn ctrl_c_passes_on_unless_shown_words_are_selected(cx: &mut gpui::TestAppContext) {
        use gpui::{Modifiers, VisualTestContext};
        cx.update(|cx| cx.set_global(Theme::default()));
        let frame = cx.new(|_| AppFrame::default());
        let shown = frame.clone();
        let passed = Rc::new(RefCell::new(Vec::<String>::new()));
        let seen = passed.clone();
        let (_, cx): (_, &mut VisualTestContext) = cx.add_window_view(move |window, cx| {
            cx.observe(&shown, |_, _, cx| cx.notify()).detach();
            let focus = cx.focus_handle();
            // As every app does: a keyboard whose element went comes back.
            keep_keyboard(focus.clone(), window, cx).detach();
            window.focus(&focus, cx);
            Shown {
                frame: shown,
                focus,
                passed: seen,
            }
        });
        let none = Modifiers::none();
        let sel = frame.read_with(cx, |f, _| f.notice_select.clone());
        let select_all = |said: &str, cx: &mut VisualTestContext| {
            frame.update(cx, |f, cx| f.report(Status::failure(said), cx));
            cx.run_until_parked();
            let (from, to) = sel.borrow().where_is(said).expect("drawn");
            cx.simulate_mouse_down(from, MouseButton::Left, none);
            cx.simulate_mouse_move(to, MouseButton::Left, none);
            cx.simulate_mouse_up(to, MouseButton::Left, none);
            cx.run_until_parked();
        };
        let passes = |cx: &mut VisualTestContext| {
            let before = passed.borrow().len();
            cx.simulate_keystrokes("ctrl-c");
            passed.borrow().len() > before
        };

        assert!(passes(cx), "nothing selected: Ctrl+C is the terminal's");
        select_all("Not sent: the desk refused", cx);
        assert!(!passes(cx), "selected words that show are copied");

        let at = frame.read_with(cx, |f, _| f.status.as_ref().unwrap().at);
        frame.update(cx, |f, cx| f.withdraw(at, cx));
        cx.run_until_parked();
        assert!(passes(cx), "the selected notice closed: Ctrl+C passes on");

        select_all("Not sent: the desk refused", cx);
        frame.update(cx, |f, cx| f.report(Status::failure("Saved elsewhere"), cx));
        cx.run_until_parked();
        assert!(passes(cx), "the selected notice replaced: Ctrl+C passes on");
    }

    /// Two labels in a window whose keys go through [`key`].
    struct Labels {
        frame: Entity<AppFrame>,
        focus: FocusHandle,
        passed: Rc<RefCell<Vec<String>>>,
        second: &'static str,
    }

    impl Render for Labels {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let (frame, passed) = (self.frame.clone(), self.passed.clone());
            let over = over_window(&self.frame, window, cx);
            div()
                .id("window")
                .size_full()
                .flex()
                .flex_col()
                .track_focus(&self.focus)
                .on_key_down(move |e, window, cx| {
                    if !key(&frame, e, window, cx) {
                        passed.borrow_mut().push(e.keystroke.key.clone());
                    }
                })
                .child(
                    div()
                        .w(px(600.))
                        .child(select::label("one", "run-7f3a failed: exit 2")),
                )
                .child(div().w(px(600.)).child(select::label("two", self.second)))
                .child(div().id("page").h(px(300.)).w_full())
                .children(over)
        }
    }

    /// A label's words are selected and copied as the notices' are; one
    /// selection shows at a time; changed words let it go (ahjo-psb9).
    #[gpui::test]
    fn a_labels_words_are_selected_and_copied(cx: &mut gpui::TestAppContext) {
        use gpui::{Bounds, Modifiers, Pixels, VisualTestContext, point};
        cx.update(|cx| cx.set_global(Theme::default()));
        let frame = cx.new(|_| AppFrame::default());
        let passed = Rc::new(RefCell::new(Vec::<String>::new()));
        let (shown, seen) = (frame.clone(), passed.clone());
        let (view, cx): (_, &mut VisualTestContext) = cx.add_window_view(move |window, cx| {
            let focus = cx.focus_handle();
            // As every app does: a keyboard whose element went comes back.
            keep_keyboard(focus.clone(), window, cx).detach();
            window.focus(&focus, cx);
            Labels {
                frame: shown,
                focus,
                passed: seen,
                second: "/srv/ahjo/README.md",
            }
        });
        cx.run_until_parked();
        let none = Modifiers::none();
        let bounds = |cx: &mut VisualTestContext, name: &str| -> Bounds<Pixels> {
            cx.debug_bounds(Box::leak(format!("label-{name}").into_boxed_str()))
                .expect("drawn")
        };
        let triple = |cx: &mut VisualTestContext, b: Bounds<Pixels>| {
            let at = point(b.left() + px(4.), b.center().y);
            for n in 1..=3 {
                cx.simulate_event(gpui::MouseDownEvent {
                    position: at,
                    button: MouseButton::Left,
                    modifiers: none,
                    click_count: n,
                    first_mouse: false,
                });
                cx.simulate_event(gpui::MouseUpEvent {
                    position: at,
                    button: MouseButton::Left,
                    modifiers: none,
                    click_count: n,
                });
            }
            cx.run_until_parked();
        };
        let copy = |cx: &mut VisualTestContext| -> Option<String> {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string("before".into()));
            let before = passed.borrow().len();
            cx.simulate_keystrokes("ctrl-c");
            (passed.borrow().len() == before)
                .then(|| cx.read_from_clipboard().and_then(|c| c.text()))
                .flatten()
        };

        assert_eq!(copy(cx), None, "nothing selected: Ctrl+C passes on");
        let one = bounds(cx, "one");
        triple(cx, one);
        assert_eq!(copy(cx).as_deref(), Some("run-7f3a failed: exit 2"));

        let two = bounds(cx, "two");
        triple(cx, two);
        assert_eq!(
            copy(cx).as_deref(),
            Some("/srv/ahjo/README.md"),
            "the later selection is the one copied; the first let go"
        );

        view.update(cx, |v, cx| {
            v.second = "/srv/ahjo/VISION.md";
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(copy(cx), None, "changed words let the selection go");

        cx.simulate_mouse_down(
            point(one.left() + px(4.), one.center().y),
            MouseButton::Right,
            none,
        );
        cx.run_until_parked();
        let menu = frame.read_with(cx, |f, _| match f.stack.top() {
            Some(Surface::Popup(p)) => p.name().to_string(),
            _ => String::new(),
        });
        assert!(
            menu.starts_with("words"),
            "a right click opens the words menu: {menu}"
        );
    }

    /// A window as Swarm's: a terminal that takes the keyboard, a label,
    /// a label a page can take away, and the notices, its keys through
    /// [`key`].
    struct Keyboard {
        frame: Entity<AppFrame>,
        focus: FocusHandle,
        terminal: FocusHandle,
        passed: Rc<RefCell<Vec<String>>>,
        second: bool,
    }

    impl Render for Keyboard {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let (frame, passed) = (self.frame.clone(), self.passed.clone());
            let over = over_window(&self.frame, window, cx);
            div()
                .id("window")
                .size_full()
                .flex()
                .flex_col()
                .track_focus(&self.focus)
                .on_key_down(move |e, window, cx| {
                    if !key(&frame, e, window, cx) {
                        passed.borrow_mut().push(e.keystroke.key.clone());
                    }
                })
                .children(notices_in(&self.frame, cx))
                .child(
                    div()
                        .w(px(600.))
                        .child(select::label("path", "/srv/ahjo/README.md")),
                )
                .when(self.second, |d| {
                    d.child(div().w(px(600.)).child(select::label("gone", "run-7f3a")))
                })
                .child(
                    div()
                        .id("terminal")
                        .track_focus(&self.terminal)
                        .h(px(200.))
                        .w_full(),
                )
                .children(over)
        }
    }

    /// While the keyboard is in a terminal (or a field, an editor), Ctrl+C
    /// is its own, whatever words are selected; a label taken away copies
    /// nothing (ahjo-psb9 review).
    #[gpui::test]
    fn ctrl_c_is_the_terminals_while_it_has_the_keyboard(cx: &mut gpui::TestAppContext) {
        use gpui::{Bounds, Modifiers, Pixels, Point, VisualTestContext, point};
        cx.update(|cx| cx.set_global(Theme::default()));
        let frame = cx.new(|_| AppFrame::default());
        let passed = Rc::new(RefCell::new(Vec::<String>::new()));
        let (shown, seen) = (frame.clone(), passed.clone());
        let (view, cx): (_, &mut VisualTestContext) = cx.add_window_view(move |window, cx| {
            cx.observe(&shown, |_, _, cx| cx.notify()).detach();
            let focus = cx.focus_handle();
            // As every app does: a keyboard whose element went comes back.
            keep_keyboard(focus.clone(), window, cx).detach();
            let terminal = cx.focus_handle();
            window.focus(&terminal, cx);
            Keyboard {
                frame: shown,
                focus,
                terminal,
                passed: seen,
                second: true,
            }
        });
        cx.run_until_parked();
        let none = Modifiers::none();
        let drag = |cx: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>| {
            cx.simulate_mouse_down(from, MouseButton::Left, none);
            cx.simulate_mouse_move(to, MouseButton::Left, none);
            cx.simulate_mouse_up(to, MouseButton::Left, none);
            cx.run_until_parked();
        };
        let label = |cx: &mut VisualTestContext, name: &str| {
            let b: Bounds<Pixels> = cx
                .debug_bounds(Box::leak(format!("label-{name}").into_boxed_str()))
                .expect("drawn");
            (
                point(b.left() + px(1.), b.center().y),
                point(b.right() - px(1.), b.center().y),
            )
        };
        let to_terminal = |cx: &mut VisualTestContext| {
            view.update_in(cx, |v, window, cx| window.focus(&v.terminal, cx));
            cx.run_until_parked();
        };
        let copied = |cx: &mut VisualTestContext| -> Option<String> {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string("before".into()));
            let before = passed.borrow().len();
            cx.simulate_keystrokes("ctrl-c");
            (passed.borrow().len() == before)
                .then(|| cx.read_from_clipboard().and_then(|c| c.text()))
                .flatten()
        };

        let (from, to) = label(cx, "path");
        drag(cx, from, to);
        assert_eq!(copied(cx).as_deref(), Some("/srv/ahjo/README.md"));
        to_terminal(cx);
        assert_eq!(
            copied(cx),
            None,
            "the keyboard went to a terminal: Ctrl+C is its"
        );

        let sel = frame.read_with(cx, |f, _| f.notice_select.clone());
        frame.update(cx, |f, cx| {
            f.report(Status::failure("Not sent: the desk refused"), cx)
        });
        cx.run_until_parked();
        let (from, to) = sel.borrow().where_is("Not sent").expect("drawn");
        drag(cx, from, to);
        assert_eq!(copied(cx).as_deref(), Some("Not sent"));
        to_terminal(cx);
        assert_eq!(
            copied(cx),
            None,
            "a notice's words, then a terminal: Ctrl+C is its"
        );

        let (from, to) = label(cx, "gone");
        drag(cx, from, to);
        assert_eq!(copied(cx).as_deref(), Some("run-7f3a"));
        view.update(cx, |v, cx| {
            v.second = false;
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(
            copied(cx),
            None,
            "the selected label was taken away: Ctrl+C passes on"
        );
    }
}
