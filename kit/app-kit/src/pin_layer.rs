//! The pin layer (ADR 0008): a frozen picture of the screen in a window
//! of its own laid over it, where the user chooses what a report sends.
//! What goes is lit and the rest is dark ([`Sends`]): a drag lights an area
//! and darkens everything else, a click pins a spot on the whole screen,
//! which stays bright, and a note alone leaves all of it dark. A mark drags
//! to move and a right click takes it away; taking the last one away chooses
//! nothing, never the whole screen. Until something is marked, one line at
//! the top says so and offers the ways that need no mark. The owner's report
//! box stands beside the first mark, on the side where it covers none, and
//! keeps the keyboard. Escape leaves.
//!
//! The owner opens it with the picture taken before anything drew
//! ([`open`]), gives it the report box ([`PinLayer::set_report`]), reads
//! what goes as it changes ([`PinLayerEvent::Marked`], [`PinLayer::sends`],
//! [`PinLayer::marks`]) and closes it once the report is filed ([`close`]).

use crate::capture::Picture;
use crate::theme::{Theme, size, theme};
use ahjo_core::Error;
use gpui::{
    Animation, AnimationExt, AnyView, App, AppContext, Bounds, BoxShadow, Context, DisplayId,
    Entity, EventEmitter, FocusHandle, Focusable, Image, ImageFormat, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, Pixels, Point, Render,
    SharedString, Size, Window, WindowBounds, WindowHandle, WindowKind, WindowOptions, canvas, div,
    ease_in_out, ease_out_quint, img, point, prelude::*, px, size as sz,
};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// A pin's ring across, and the line it is drawn with.
const RING: f32 = 64.;
/// A pin's number: its badge's height.
const NUMBER: f32 = 20.;
/// The raven beside the first pin.
const RAVEN: f32 = 84.;
/// The same flying, wings open.
const FLYING: f32 = 110.;
/// How long he takes to land and to cool once landed, in milliseconds.
const LAND: u64 = 520;
const COOL: u64 = 20_000;
/// How far off he starts his landing, across and up.
const FLIGHT: (f32, f32) = (150., 110.);
/// While he lands, when the perched pictures come in and, once they are
/// whole, the flying one goes: he is never less than one solid bird.
const PERCHES: (f32, f32) = (250., 310.);
const FOLDS: (f32, f32) = (310., 390.);
/// Carrying the report: how long what goes takes to shrink into his beak,
/// as he reaches it, and he then to climb off the screen, in milliseconds.
const GRAB: f32 = 300.;
const AWAY: f32 = 520.;
/// The most a picture he carries is across and down, and how far each
/// further one shows from behind the one before.
const LOAD: (f32, f32) = (170., 110.);
const LOAD_STEP: f32 = 12.;
/// A note he carries: a sheet of paper.
const PAPER: (f32, f32) = (52., 66.);
/// How much larger than landing he flies with it.
const GROWN: f32 = 1.5;
/// Where he comes from when he had not landed, across and up from there.
const COMES: (f32, f32) = (330., 190.);
/// As he sets off, when the flying picture comes in and the perched one goes.
const OPENS: (f32, f32) = (0., 30.);
const LIFTS: (f32, f32) = (20., 50.);
/// How long he takes to point up, once he climbs.
const TURN: f32 = 130.;
/// Each climbing picture is the flying one turned this much further up, in
/// degrees, on a canvas this much larger, for his beak and tail.
const TURNED: f32 = 13.;
const CLIMBING: f32 = FLYING * 560. / 440.;
/// The tip of his beak from the flying picture's middle.
const BEAK: (f32, f32) = (51.7, 40.7);
/// How far across he goes for each step up.
const SLANT: f32 = 0.62;

/// Huginn, the raven of iron from the forge: perched with his beak and
/// wing tips still hot, the same cooled, flying, and climbing, each
/// picture turned further up than the last.
#[derive(Clone)]
struct Raven {
    hot: Arc<Image>,
    cold: Arc<Image>,
    flying: Arc<Image>,
    climbing: [Arc<Image>; 4],
}

impl Raven {
    fn new() -> Self {
        let png = |bytes: &[u8]| Arc::new(Image::from_bytes(ImageFormat::Png, bytes.to_vec()));
        Self {
            hot: png(include_bytes!("../assets/art/huginn-hot.png")),
            cold: png(include_bytes!("../assets/art/huginn-cold.png")),
            flying: png(include_bytes!("../assets/art/huginn-flying.png")),
            climbing: [
                png(include_bytes!("../assets/art/huginn-climbing-1.png")),
                png(include_bytes!("../assets/art/huginn-climbing-2.png")),
                png(include_bytes!("../assets/art/huginn-climbing-3.png")),
                png(include_bytes!("../assets/art/huginn-climbing-4.png")),
            ],
        }
    }

    /// Has every picture decoded before he needs it: one still decoding
    /// draws nothing, and he would blink.
    fn make_ready(&self, window: &mut Window, cx: &mut App) {
        for image in [&self.hot, &self.cold, &self.flying]
            .into_iter()
            .chain(&self.climbing)
        {
            let _ = image.clone().use_render_image(window, cx);
        }
    }
}

/// How far `at` is from `from` to `to`, between 0 and 1.
fn ramp(at: f32, (from, to): (f32, f32)) -> f32 {
    ((at - from) / (to - from)).clamp(0., 1.)
}

/// Where the raven is `at` milliseconds after he set off with the report:
/// his picture's middle, how many turns up he has made, how far what goes
/// has shrunk into his beak, and where that is. `perch` is where he starts
/// and `grip` where he takes it. None once he is off the screen.
fn carried(at: f32, perch: Point<Pixels>, grip: Point<Pixels>) -> Option<Carried> {
    let beak = point(px(BEAK.0 * GROWN), px(BEAK.1 * GROWN));
    let grab = grip - beak;
    if at < GRAB {
        let k = ease_in_out(at / GRAB);
        return Some(Carried {
            middle: point(
                perch.x + (grab.x - perch.x) * k,
                perch.y + (grab.y - perch.y) * k,
            ),
            grown: 1. + (GROWN - 1.) * k,
            turns: 0,
            closed: k,
            grip,
        });
    }
    let k = (at - GRAB) / AWAY;
    if k >= 1. {
        return None;
    }
    let turns = (ease_in_out(ramp(at - GRAB, (0., TURN))) * 4.).round();
    let off = CLIMBING * GROWN / 2. + LOAD.1 + LOAD_STEP * MOST_SHOWN as f32;
    let up = (grab.y + px(off)).max(px(0.)) * k.powf(1.7);
    let middle = point(grab.x + up * SLANT, grab.y - up);
    let (sin, cos) = (-turns * TURNED).to_radians().sin_cos();
    Some(Carried {
        middle,
        grown: GROWN,
        turns: turns as usize,
        closed: 1.,
        grip: middle + point(beak.x * cos - beak.y * sin, beak.x * sin + beak.y * cos),
    })
}

/// A moment of his flight with the report; see [`carried`].
#[derive(Clone, Copy, Debug, PartialEq)]
struct Carried {
    middle: Point<Pixels>,
    /// His size against landing's.
    grown: f32,
    turns: usize,
    closed: f32,
    /// What he carries hangs from here: where it gathers until he has it,
    /// then the tip of his beak.
    grip: Point<Pixels>,
}

/// What stood at `from`, of what he carries the `index`th, as it is `now`:
/// on its way from there to hang from his beak.
fn load(from: Bounds<Pixels>, index: usize, now: &Carried) -> Bounds<Pixels> {
    let (w, h) = (from.size.width, from.size.height);
    let small = (px(LOAD.0) / w).min(px(LOAD.1) / h).min(1.);
    let k = 1. + (small - 1.) * now.closed;
    let step = px(LOAD_STEP * index.min(MOST_SHOWN) as f32);
    let hung = now.grip + point(step - w * small / 2., step);
    Bounds::new(
        from.origin + (hung - from.origin) * now.closed,
        sz(w * k, h * k),
    )
}
/// The report box's room from its pin, and from an area.
const BOX_GAP_SPOT: f32 = 56.;
const BOX_GAP_AREA: f32 = 24.;
/// The least room kept from the screen's edges.
const EDGE: f32 = 10.;
/// How far a press moves before it marks an area rather than a spot.
const AREA_LEAST: f32 = 14.;
/// The least an area is across or down: a drag along a line of text marks
/// the line, and its box can be seen.
const AREA_THIN: f32 = 20.;
/// What does not go is this dark in every theme: plainly out, and still
/// clear enough to aim another area on.
const VEIL: f32 = 0.77;
/// How long the screen takes to go dark or light, in milliseconds.
const DIMS: u64 = 280;
/// The light at the edge of a screen that goes whole: its line and its glow.
const EDGE_LINE: f32 = 4.;
const EDGE_GLOW: f32 = 90.;
/// How many pictures he shows one behind another.
const MOST_SHOWN: usize = 4;
/// The report box's height before it has been measured.
const BOX_TALL_GUESS: f32 = 300.;

/// A window on the frozen screen, where it stood, in the layer's pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub bounds: Bounds<Pixels>,
    /// Its title, as its program gave it.
    pub title: SharedString,
    /// The program it belongs to, by its file's name; empty when unknown.
    pub program: SharedString,
    /// The project a report on it would go to, when one is known.
    pub project: Option<SharedString>,
}

/// What a pin marks, in the layer's pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
    Spot(Point<Pixels>),
    Area(Bounds<Pixels>),
}

impl Mark {
    /// Its middle: where a spot is, or an area's centre.
    pub fn centre(&self) -> Point<Pixels> {
        match self {
            Mark::Spot(at) => *at,
            Mark::Area(b) => b.center(),
        }
    }

    /// Its bounds; a spot's is its ring's.
    fn bounds(&self) -> Bounds<Pixels> {
        match self {
            Mark::Spot(at) => Bounds::new(
                point(at.x - px(RING / 2.), at.y - px(RING / 2.)),
                sz(px(RING), px(RING)),
            ),
            Mark::Area(b) => *b,
        }
    }

    /// Moved `by`, and kept whole on a layer of size `screen`: what is
    /// marked is always there to see, and to send.
    fn moved(self, by: Point<Pixels>, screen: Size<Pixels>) -> Mark {
        let on = |at: Point<Pixels>, size: Size<Pixels>| {
            let most = |long: Pixels, size: Pixels| (long - size).max(px(0.));
            point(
                at.x.clamp(px(0.), most(screen.width, size.width)),
                at.y.clamp(px(0.), most(screen.height, size.height)),
            )
        };
        match self {
            Mark::Spot(at) => Mark::Spot(on(at + by, sz(px(0.), px(0.)))),
            Mark::Area(b) => Mark::Area(Bounds::new(on(b.origin + by, b.size), b.size)),
        }
    }

    /// The mark in the picture's own pixels, for a picture `scale` times
    /// the layer's size across and down: `(x, y, width, height)`, a spot's
    /// size zero. An area is what lies between its edges, each at the
    /// nearest pixel's.
    pub fn in_picture(&self, scale: Point<f32>) -> (u32, u32, u32, u32) {
        let at = |v: Pixels, scale: f32| (f32::from(v) * scale).max(0.).round() as u32;
        let (x, y) = (|v| at(v, scale.x), |v| at(v, scale.y));
        match self {
            Mark::Spot(p) => (x(p.x), y(p.y), 0, 0),
            Mark::Area(b) => (
                x(b.left()),
                y(b.top()),
                x(b.right()) - x(b.left()),
                y(b.bottom()) - y(b.top()),
            ),
        }
    }
}

/// The area a press at `from` marks once dragged to `at` on a layer of size
/// `screen`: any drag long enough either way, however flat, at least
/// [`AREA_THIN`] each way. `None` while it is still a spot.
fn dragged(from: Point<Pixels>, at: Point<Pixels>, screen: Size<Pixels>) -> Option<Bounds<Pixels>> {
    let least = px(AREA_LEAST);
    if (at.x - from.x).abs() <= least && (at.y - from.y).abs() <= least {
        return None;
    }
    let thin = px(AREA_THIN);
    let side = |a: Pixels, b: Pixels, long: Pixels| {
        let (start, end) = (a.min(b), a.max(b));
        if end - start >= thin {
            return (start, end - start);
        }
        let start = (start + end - thin) / 2.;
        (start.clamp(px(0.), (long - thin).max(px(0.))), thin)
    };
    let (x, width) = side(from.x, at.x, screen.width);
    let (y, height) = side(from.y, at.y, screen.height);
    Some(Bounds::new(point(x, y), sz(width, height)))
}

/// What goes with the report, as the user chose it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sends {
    /// Only this many marked areas, each cut to its edges.
    Areas(usize),
    /// All of the picture.
    Whole,
    /// The user's words, and nothing of the screen.
    Note,
}

/// What the layer tells its owner.
#[derive(Clone, Debug, PartialEq)]
pub enum PinLayerEvent {
    /// What goes changed: a mark was made, moved or taken away, or the
    /// whole screen or a note was chosen.
    Marked,
    /// The user left with Escape; the layer has closed.
    Left,
}

/// What a press held down is doing.
#[derive(Clone, Copy)]
enum Press {
    /// Pressed on the picture at `from`: a spot when let go without having
    /// `drawn` an area. One drawn and taken back to where it began marks
    /// nothing.
    Pointing { from: Point<Pixels>, drawn: bool },
    /// Moving pin `index`, which stood at `was` when pressed at `from`.
    Moving {
        index: usize,
        from: Point<Pixels>,
        was: Mark,
    },
}

pub struct PinLayer {
    picture: Arc<Image>,
    /// What the picture is of, as its button names it: "screen".
    whole: &'static str,
    /// The picture's width and height, in its own pixels.
    picture_size: (u32, u32),
    /// The layer's size as last drawn, which the picture fills: a system may
    /// give its window another size than asked for.
    screen: Size<Pixels>,
    windows: Vec<Shown>,
    /// All spots or all areas, never both.
    marks: Vec<Mark>,
    /// The whole screen or a note, chosen without a mark.
    chosen: Option<Sends>,
    /// The screen has been dark since the layer opened, so it fades back.
    was_dark: bool,
    pointer: Option<Point<Pixels>>,
    press: Option<Press>,
    report: Option<AnyView>,
    report_focus: Option<FocusHandle>,
    /// The report box's size as last drawn.
    report_size: Rc<Cell<Option<Size<Pixels>>>>,
    focus: FocusHandle,
    raven: Raven,
    /// The report is being filed: the raven takes it, and the pins stay as
    /// they were sent.
    carrying: bool,
    /// Its own window, which [`close`] removes.
    window: Option<gpui::AnyWindowHandle>,
}

impl EventEmitter<PinLayerEvent> for PinLayer {}

impl Focusable for PinLayer {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Opens the layer over `bounds` (the screen's, or a window's) on
/// `display`, which Windows takes for the main one when unsaid, showing
/// `picture`, which was taken of what is there before anything drew.
/// `whole` names what the picture is of ("screen"), and `windows` are the
/// windows on it, the front one first.
pub fn open(
    bounds: Bounds<Pixels>,
    display: Option<DisplayId>,
    picture: &Picture,
    whole: &'static str,
    windows: Vec<Shown>,
    cx: &mut App,
) -> Result<Entity<PinLayer>, Error> {
    let png = picture.png()?;
    let scale = picture.width as f32 / f32::from(bounds.size.width).max(1.);
    let picture_size = (picture.width, picture.height);
    let raven = Raven::new();
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            display_id: display,
            titlebar: None,
            focus: true,
            show: true,
            kind: WindowKind::PopUp,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            app_id: Some("ahjo-report".into()),
            ..Default::default()
        },
        move |window, cx| {
            crate::own_window::hold_size(window, bounds.size);
            let layer = cx.new(|cx| PinLayer {
                picture: Arc::new(Image::from_bytes(ImageFormat::Png, png)),
                whole,
                picture_size,
                screen: bounds.size,
                windows,
                marks: Vec::new(),
                chosen: None,
                was_dark: false,
                pointer: None,
                press: None,
                report: None,
                report_focus: None,
                report_size: Rc::new(Cell::new(None)),
                focus: cx.focus_handle(),
                raven,
                carrying: false,
                window: Some(window.window_handle()),
            });
            let focus = layer.read(cx).focus.clone();
            // The global hotkey can arrive while a different application
            // owns the keyboard. GPUI focus alone only routes keys inside
            // this window, so Escape would not reach it before a click.
            #[cfg(windows)]
            if let Ok(handle) = raw_window_handle::HasWindowHandle::window_handle(window)
                && let raw_window_handle::RawWindowHandle::Win32(raw) = handle.as_raw()
            {
                use windows::Win32::{
                    Foundation::HWND, UI::WindowsAndMessaging::SetForegroundWindow,
                };
                // SAFETY: this live window owns the borrowed HWND.
                let _ = unsafe { SetForegroundWindow(HWND(raw.hwnd.get() as _)) };
            }
            if let Some(takes) = cx.try_global::<TakesKeyboard>() {
                takes.0(window, bounds.origin, scale);
            }
            window.focus(&focus, cx);
            layer
        },
    )
    .and_then(|handle: WindowHandle<PinLayer>| handle.entity(cx))
    .map_err(|e| Error::new("pin_layer_failed", e.to_string()))
}

/// How the app's binary gives the layer's window the keyboard, where the
/// system does not: its corner, and the screen's pixels for each of its own.
pub struct TakesKeyboard(pub fn(&Window, Point<Pixels>, f32));

impl gpui::Global for TakesKeyboard {}

/// Closes the layer, as filing does, once its window has finished what
/// it is doing (filing is heard while its report box handles a key). It
/// never waits for the raven. A layer already gone is left so.
pub fn close(layer: &Entity<PinLayer>, cx: &mut App) {
    if let Some(window) = layer.update(cx, |l, _| l.window.take()) {
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, _| window.remove_window());
        });
    }
}

impl PinLayer {
    /// The report box, shown beside the first pin, or in the middle when
    /// what goes has none; `focus` is its text,
    /// where the keyboard goes back after every pin.
    pub fn set_report(&mut self, view: AnyView, focus: FocusHandle, cx: &mut Context<Self>) {
        self.report = Some(view);
        self.report_focus = Some(focus);
        cx.notify();
    }

    /// Whether the report is being filed. The raven flies off
    /// with what goes while it is; when it stops with the layer still open,
    /// filing failed: the marks are back and he lands again.
    pub fn set_carrying(&mut self, carrying: bool, cx: &mut Context<Self>) {
        self.carrying = carrying;
        self.press = None;
        cx.notify();
    }

    /// What goes as it stands; `None` until the user has chosen.
    pub fn sends(&self) -> Option<Sends> {
        match self.marks.first() {
            Some(Mark::Area(_)) => Some(Sends::Areas(self.marks.len())),
            Some(Mark::Spot(_)) => Some(Sends::Whole),
            None => self.chosen,
        }
    }

    /// The whole screen or a note, chosen with its button.
    fn choose(&mut self, sends: Sends, window: &mut Window, cx: &mut Context<Self>) {
        self.chosen = Some(sends);
        self.marked(window, cx);
    }

    /// The marks, in the order they were made.
    pub fn marks(&self) -> &[Mark] {
        &self.marks
    }

    /// The picture's pixels for each of the layer's, across and down, as
    /// the user sees it: a mark's [`Mark::in_picture`] takes it.
    pub fn scale(&self) -> Point<f32> {
        let each = |pixels: u32, long: Pixels| pixels as f32 / f32::from(long).max(1.);
        point(
            each(self.picture_size.0, self.screen.width),
            each(self.picture_size.1, self.screen.height),
        )
    }

    /// The windows the pins stand on, the front one first, each once.
    pub fn windows_marked(&self) -> Vec<Shown> {
        let mut out: Vec<Shown> = Vec::new();
        for mark in &self.marks {
            if let Some(w) = self.window_at(mark.centre())
                && !out.contains(w)
            {
                out.push(w.clone());
            }
        }
        out
    }

    /// The window on the screen at `at`, the front one where they overlap.
    pub fn window_at(&self, at: Point<Pixels>) -> Option<&Shown> {
        self.windows.iter().find(|w| w.bounds.contains(&at))
    }

    /// An area takes the place of spots, as they stood on a screen that no
    /// longer goes. A click lights nothing once the screen is dark: only a
    /// drag or a button sends more of it.
    fn mark(&mut self, mark: Mark, window: &mut Window, cx: &mut Context<Self>) {
        match (mark, self.sends()) {
            (Mark::Spot(_), Some(Sends::Areas(_) | Sends::Note)) => {}
            (Mark::Spot(_), _) => self.marks.push(mark),
            (Mark::Area(_), _) => {
                self.marks.retain(|m| matches!(m, Mark::Area(_)));
                self.marks.push(mark);
                self.chosen = None;
            }
        }
        self.marked(window, cx);
    }

    /// After any change to the pins: the owner hears, and the keyboard
    /// goes back to the report's text, or stays here while the box is away.
    fn marked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(PinLayerEvent::Marked);
        let text = (self.report_focus.as_ref()).filter(|_| self.sends().is_some());
        window.focus(text.unwrap_or(&self.focus), cx);
        cx.notify();
    }

    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.window.take().is_some() {
            cx.emit(PinLayerEvent::Left);
            window.remove_window();
        }
    }

    fn pressed(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.carrying {
            // The keyboard stays with the report's text.
            window.prevent_default();
            return;
        }
        self.press = Some(Press::Pointing {
            from: e.position,
            drawn: false,
        });
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn moved_to(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.pointer = Some(at);
        match &mut self.press {
            Some(Press::Moving { index, from, was }) => {
                if let Some(mark) = self.marks.get_mut(*index) {
                    *mark = was.moved(at - *from, self.screen);
                }
            }
            Some(Press::Pointing { from, drawn }) => {
                *drawn |= dragged(*from, at, self.screen).is_some();
            }
            None => {}
        }
        cx.notify();
    }

    fn released(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        match self.press.take() {
            Some(Press::Pointing { from, drawn }) => {
                match dragged(from, at, window.viewport_size()) {
                    Some(area) => self.mark(Mark::Area(area), window, cx),
                    None if drawn => self.marked(window, cx),
                    None => self.mark(Mark::Spot(from), window, cx),
                }
            }
            Some(Press::Moving { .. }) => self.marked(window, cx),
            None => {}
        }
    }

    fn take_away(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index < self.marks.len() && !self.carrying {
            self.marks.remove(index);
            // A mark held at the same time is let go: its place in the list
            // may be another's now.
            self.press = None;
            if self.marks.is_empty() {
                // Nothing goes until the user chooses again, not even what
                // was chosen before the marks.
                self.chosen = None;
            }
            self.marked(window, cx);
        }
    }

    /// The area a held drag would mark, once it is long enough for one.
    fn dragging(&self, screen: Size<Pixels>) -> Option<Bounds<Pixels>> {
        match (self.press, self.pointer) {
            (Some(Press::Pointing { from, .. }), Some(at)) => dragged(from, at, screen),
            _ => None,
        }
    }

    /// Where the report box stands: beside the first mark, on the side
    /// where it covers the fewest marks and stays on the screen.
    fn report_at(&self, screen: Size<Pixels>) -> Option<Point<Pixels>> {
        let size = self
            .report_size
            .get()
            .unwrap_or(sz(px(crate::theme::size::MENU * 2.), px(BOX_TALL_GUESS)));
        let first = self.marks.first()?.bounds();
        let gap = px(match self.marks[0] {
            Mark::Spot(_) => BOX_GAP_SPOT - RING / 2.,
            Mark::Area(_) => BOX_GAP_AREA,
        });
        let edge = px(EDGE);
        let fit_x = |x: Pixels| x.clamp(edge, (screen.width - size.width - edge).max(edge));
        let fit_y = |y: Pixels| y.clamp(edge, (screen.height - size.height - edge).max(edge));
        let beside_y = fit_y(first.origin.y - px(BOX_GAP_SPOT));
        let under_x = fit_x(first.center().x - size.width / 2.);
        let spots = [
            point(first.right() + gap, beside_y),
            point(first.left() - gap - size.width, beside_y),
            point(under_x, first.bottom() + gap),
            point(under_x, first.top() - gap - size.height),
        ];
        let on_screen = |p: &Point<Pixels>| {
            p.x >= edge
                && p.y >= edge
                && p.x + size.width <= screen.width - edge
                && p.y + size.height <= screen.height - edge
        };
        let covers = |p: &Point<Pixels>| {
            let room = Bounds::new(*p, size).dilate(px(RING / 2.));
            self.marks
                .iter()
                .filter(|m| room.intersects(&m.bounds()))
                .count()
        };
        spots
            .iter()
            .filter(|p| on_screen(p))
            .min_by_key(|p| covers(p))
            .copied()
            .or(Some(point(fit_x(spots[0].x), beside_y)))
    }
}

/// A picture of the raven, `size` across, about `middle`.
fn bird(image: &Arc<Image>, size: f32, middle: Point<Pixels>, opacity: f32) -> gpui::Div {
    div()
        .absolute()
        .left(middle.x - px(size / 2.))
        .top(middle.y - px(size / 2.))
        .size(px(size))
        .opacity(opacity)
        .child(img(image.clone()).size_full())
}

/// The middle of the raven perched at a pin: up and to the left of it, or
/// under it near the top edge. On an area he stands on its edge.
fn perch(mark: Mark) -> Point<Pixels> {
    let b = mark.bounds();
    let (x, y) = if b.top() < px(RAVEN + EDGE) {
        (b.left(), b.bottom() + px(EDGE))
    } else if let Mark::Area(_) = mark {
        // On its top edge, at its right end.
        (
            (b.right() - px(RAVEN)).max(px(0.)),
            b.top() - px(RAVEN) + px(size::RADIUS),
        )
    } else if b.left() < px(RAVEN + EDGE) {
        (b.right(), b.top() - px(RAVEN))
    } else {
        (
            b.left() - px(RAVEN) + px(EDGE),
            b.top() - px(RAVEN) + px(EDGE),
        )
    };
    point(x + px(RAVEN / 2.), y + px(RAVEN / 2.))
}

/// The middle of a pin's number: on its ring's top right, or an area's top
/// left corner.
fn number_at(mark: Mark) -> Point<Pixels> {
    let b = mark.bounds();
    match mark {
        Mark::Spot(_) => point(b.right(), b.top()),
        Mark::Area(_) => b.origin,
    }
}

fn number(t: &Theme, index: usize, middle: Point<Pixels>) -> gpui::Div {
    div()
        .absolute()
        .left(middle.x - px(NUMBER / 2.))
        .top(middle.y - px(NUMBER / 2.))
        .h(px(NUMBER))
        .min_w(px(NUMBER))
        .px(px(6.))
        .rounded_full()
        .bg(t.accent)
        .text_color(t.bg)
        .text_size(px(size::SMALL))
        .font_weight(gpui::FontWeight::BOLD)
        .flex()
        .items_center()
        .justify_center()
        .child((index + 1).to_string())
}

/// The light round a pin's ring.
fn ring_light(t: &Theme) -> Vec<BoxShadow> {
    let light = |color, blur: f32, spread: f32| BoxShadow {
        color,
        offset: point(px(0.), px(0.)),
        blur_radius: px(blur),
        spread_radius: px(spread),
        inset: false,
    };
    vec![
        light(t.bg.opacity(0.6), 0., 2.),
        light(t.accent.opacity(0.55), 18., 0.),
    ]
}

/// The raven landing beside the first pin, hot from the forge, and cooling
/// there while the user writes.
fn landing(raven: &Raven, mark: Mark) -> impl IntoElement + use<> {
    let (raven, perch) = (raven.clone(), perch(mark));
    div().debug_selector(|| "pin-raven".into()).with_animation(
        "pin-raven-landing",
        Animation::new(Duration::from_millis(LAND + COOL)),
        move |d, k| {
            let at = k * (LAND + COOL) as f32;
            let land = LAND as f32;
            let perched = ramp(at, PERCHES);
            let heat = 1. - ramp(at, (land, land + COOL as f32));
            let off = 1. - ease_out_quint()((at / land).min(1.));
            let flying = perch - point(px(FLIGHT.0 * off), px(FLIGHT.1 * off));
            d.child(bird(&raven.cold, RAVEN, perch, perched))
                .child(bird(&raven.hot, RAVEN, perch, perched * heat))
                .when(at < FOLDS.1, |d| {
                    d.child(bird(&raven.flying, FLYING, flying, 1. - ramp(at, FOLDS)))
                })
        },
    )
}

/// The part of the picture that stands at `area` of a layer of size
/// `screen`, drawn at `shown`, lit and framed.
fn lit(
    t: &Theme,
    picture: &Arc<Image>,
    screen: Size<Pixels>,
    area: Bounds<Pixels>,
    shown: Bounds<Pixels>,
) -> gpui::Div {
    let k = shown.size.width / area.size.width;
    // A line that lies outside the picture covers none of what goes.
    let frame = shown.dilate(px(2.));
    let at = |b: Bounds<Pixels>| {
        div()
            .absolute()
            .left(b.origin.x)
            .top(b.origin.y)
            .w(b.size.width)
            .h(b.size.height)
    };
    div()
        .child(at(frame).rounded(px(size::RADIUS)).shadow(ring_light(t)))
        .child(
            at(shown).overflow_hidden().child(
                img(picture.clone())
                    .absolute()
                    .left(-area.origin.x * k)
                    .top(-area.origin.y * k)
                    .w(screen.width * k)
                    .h(screen.height * k)
                    .object_fit(ObjectFit::Fill),
            ),
        )
        .child(
            at(frame)
                .rounded(px(size::RADIUS))
                .border_2()
                .border_color(t.accent),
        )
}

/// A sheet with lines of writing on it: a note that goes alone.
fn paper(t: &Theme, at: Bounds<Pixels>) -> gpui::Div {
    let line = |share: f32| {
        div()
            .h(px(3.))
            .w(gpui::relative(share))
            .rounded_full()
            .bg(t.text2)
    };
    div()
        .absolute()
        .left(at.origin.x)
        .top(at.origin.y)
        .w(at.size.width)
        .h(at.size.height)
        .px(px(9.))
        .py(px(12.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .bg(t.surface)
        .border_1()
        .border_color(t.accent)
        .shadow(ring_light(t))
        .children([1., 1., 1., 0.6].map(line))
}

/// What the raven flies off with.
struct Load {
    picture: Arc<Image>,
    screen: Size<Pixels>,
    /// The parts of the picture that go, where they stood; none for a note.
    parts: Vec<Bounds<Pixels>>,
    /// Where he had landed, if he had.
    perch: Option<Point<Pixels>>,
}

impl Load {
    /// Where what goes gathers for him to take it: about its first part,
    /// with room round it for him.
    fn grip(&self) -> Point<Pixels> {
        let about = match self.parts.first() {
            Some(part) => part.center(),
            None => point(self.screen.width / 2., self.screen.height / 3.),
        };
        let within =
            |v: Pixels, room: f32, long: Pixels| v.clamp(px(room), (long - px(room)).max(px(room)));
        point(
            within(about.x, LOAD.0, self.screen.width),
            within(about.y - px(LOAD.1 / 2.), LOAD.1, self.screen.height),
        )
    }
}

/// The raven flying off the top of the screen with what goes: the pictures
/// themselves, shrinking into his beak from where they stood, or a sheet
/// of paper for a note.
fn carrying(t: &Theme, raven: &Raven, what: Load) -> impl IntoElement + use<> {
    let (t, raven) = (t.clone(), raven.clone());
    let grip = what.grip();
    let perch = what.perch;
    let from = perch.unwrap_or(grip - point(px(COMES.0), px(COMES.1)));
    div()
        .debug_selector(|| "pin-raven-carrying".into())
        .with_animation(
            "pin-raven-carrying",
            Animation::new(Duration::from_millis((GRAB + AWAY) as u64)),
            move |d, k| {
                let at = k * (GRAB + AWAY);
                let Some(now) = carried(at, from, grip) else {
                    return d;
                };
                let (image, size) = match now.turns {
                    0 => (&raven.flying, FLYING),
                    n => (&raven.climbing[n - 1], CLIMBING),
                };
                let sheet = sz(px(PAPER.0), px(PAPER.1));
                let note = Bounds::new(grip - point(sheet.width / 2., px(0.)), sheet);
                // The first in front.
                let parts = what.parts.iter().enumerate().rev();
                d.children(parts.map(|(i, part)| {
                    lit(&t, &what.picture, what.screen, *part, load(*part, i, &now))
                }))
                .when(what.parts.is_empty(), |d| {
                    d.child(paper(&t, load(note, 0, &now)).opacity(now.closed))
                })
                // He was perched, and the heat comes back as he sets off.
                .when_some(perch.filter(|_| at < LIFTS.1), |d, perch| {
                    d.child(bird(&raven.hot, RAVEN, perch, 1. - ramp(at, LIFTS)))
                })
                .child(bird(
                    image,
                    size * now.grown,
                    now.middle,
                    ramp(at, OPENS),
                ))
            },
        )
}

impl PinLayer {
    /// Mark `index` with its number, where there are several, and the raven
    /// beside the first: a spot's ring, or an area lit in the dark.
    fn pin(
        &self,
        t: &Theme,
        index: usize,
        mark: Mark,
        screen: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let b = mark.bounds();
        let held = div()
            .id(("pin", index))
            .debug_selector(move || format!("pin-{index}"))
            .absolute()
            .left(b.origin.x)
            .top(b.origin.y)
            .w(b.size.width)
            .h(b.size.height)
            .cursor_grab()
            .occlude()
            .when(matches!(mark, Mark::Spot(_)), |d| {
                d.border_2()
                    .border_color(t.accent)
                    .shadow(ring_light(t))
                    .rounded_full()
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |layer, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if layer.carrying {
                        return;
                    }
                    if let Some(was) = layer.marks.get(index).copied() {
                        layer.press = Some(Press::Moving {
                            index,
                            from: e.position,
                            was,
                        });
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |layer, _: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    layer.take_away(index, window, cx);
                }),
            );
        let area = matches!(mark, Mark::Area(_));
        div()
            .when(area, |d| d.child(lit(t, &self.picture, screen, b, b)))
            .child(held)
            .when(self.marks.len() > 1, |d| {
                d.child(number(t, index, number_at(mark)))
            })
            .when(index == 0, |d| d.child(landing(&self.raven, mark)))
            .into_any_element()
    }

    /// The line at the top until something is marked: what to do, and the
    /// ways that need no mark but the one that is chosen. It is gone while a
    /// press is held, so nothing lies over what the user points at
    /// (ahjo-upe9).
    fn hint(&self, t: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        use crate::widgets::kit;
        let way = |id: &'static str, words: String, sends: Sends| {
            (self.chosen != Some(sends)).then(|| {
                kit::button(t, id, words, kit::Kind::Plain)
                    .debug_selector(move || id.into())
                    .rounded_full()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |layer, _, window, cx| {
                        layer.choose(sends, window, cx);
                    }))
            })
        };
        div()
            .debug_selector(|| "pin-hint".into())
            .absolute()
            .top(px(22.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                kit::panel(t)
                    .rounded_full()
                    .pl(px(18.))
                    .pr(px(8.))
                    .py(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(size::HEAD_GAP))
                    .child("Drag over what to send")
                    .children(way(
                        "send-whole",
                        format!("Whole {}", self.whole),
                        Sends::Whole,
                    ))
                    .children(way("send-note", "Only a note".into(), Sends::Note))
                    // The box has one of its own once it is there.
                    .when(self.chosen.is_none(), |d| {
                        d.child(
                            kit::close(t, "pin-leave", Some("Esc"))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(
                                    cx.listener(|layer, _, window, cx| layer.leave(window, cx)),
                                ),
                        )
                    }),
            )
    }
}

impl Render for PinLayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let screen = window.viewport_size();
        self.screen = screen;
        let me = cx.entity();
        self.raven.make_ready(window, cx);
        let sends = self.sends();
        let dragging = self.dragging(screen);
        // Still, he stays on his perch and what goes where it is.
        let flies = self.carrying && !cx.reduce_motion();
        let dark =
            flies || dragging.is_some() || matches!(sends, Some(Sends::Areas(_) | Sends::Note));
        self.was_dark |= dark;
        let light = |color, blur: f32, spread: f32| BoxShadow {
            color,
            offset: point(px(0.), px(0.)),
            blur_radius: px(blur),
            spread_radius: px(spread),
            inset: true,
        };
        let edge = div().absolute().inset_0().shadow(vec![
            light(t.accent, 0., EDGE_LINE),
            light(t.accent.opacity(0.35), EDGE_GLOW, 0.),
        ]);
        let veil = div()
            .debug_selector(move || if dark { "pin-dark" } else { "pin-light" }.into())
            .absolute()
            .inset_0()
            .bg(gpui::black());
        // A whole screen he takes is gone from under him at once.
        let fades = Duration::from_millis(if flies { 1 } else { DIMS });
        // Its size is the layer's, or what lies in it would cover nothing.
        let over = || div().absolute().inset_0();
        let shade = match self.was_dark {
            false => over().child(edge).into_any_element(),
            true => over()
                .child(veil.with_animation(
                    ("pin-veil", usize::from(dark)),
                    Animation::new(fades),
                    move |d, k| d.opacity(VEIL * if dark { k } else { 1. - k }),
                ))
                .child(edge.with_animation(
                    ("pin-edge", usize::from(dark)),
                    Animation::new(fades),
                    move |d, k| d.opacity(if dark { 1. - k } else { k }),
                ))
                .into_any_element(),
        };
        let hint = (self.marks.is_empty() && !self.carrying && self.press.is_none())
            .then(|| self.hint(&t, cx));
        let area = dragging.map(|b| lit(&t, &self.picture, screen, b, b));
        // Spots go with the screen they stood on once an area is dragged.
        let marks = match (flies, dragging) {
            (true, _) => Vec::new(),
            (_, Some(_)) if sends == Some(Sends::Whole) => Vec::new(),
            _ => self.marks.clone(),
        };
        let pins: Vec<_> = (marks.into_iter().enumerate())
            .map(|(i, m)| self.pin(&t, i, m, screen, cx))
            .collect();
        let carried = flies.then(|| {
            let parts = match sends {
                Some(Sends::Areas(_)) => self.marks.iter().map(Mark::bounds).collect(),
                Some(Sends::Whole) => vec![Bounds::new(point(px(0.), px(0.)), screen)],
                Some(Sends::Note) | None => Vec::new(),
            };
            let what = Load {
                picture: self.picture.clone(),
                screen,
                parts,
                perch: self.marks.first().map(|m| perch(*m)),
            };
            carrying(&t, &self.raven, what)
        });
        // The box comes once something is chosen, and stands clear of a drag.
        let shown = sends.is_some() && dragging.is_none();
        let report = self.report.clone().filter(|_| shown).map(|view| {
            let layout = match self.report_at(screen) {
                Some(at) => div().absolute().left(at.x).top(at.y),
                None => div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center(),
            };
            let measured = self.report_size.clone();
            {
                layout.child(
                    crate::widgets::kit::panel(&t)
                        .debug_selector(|| "pin-report".into())
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .flex()
                        .items_start()
                        .child(div().min_w_0().child(view))
                        .child(
                            crate::widgets::kit::close(&t, "pin-close", Some("Esc"))
                                .m(px(size::POPUP_GAP))
                                .on_click(
                                    cx.listener(|layer, _, window, cx| layer.leave(window, cx)),
                                ),
                        )
                        .child(
                            canvas(
                                move |bounds, window, _| {
                                    if measured.get() != Some(bounds.size) {
                                        measured.set(Some(bounds.size));
                                        window.refresh();
                                    }
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .inset_0(),
                        ),
                )
            }
        });
        div()
            .id("pin-layer")
            .debug_selector(|| "pin-layer".into())
            .key_context("PinLayer")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .bg(t.bg)
            .cursor_crosshair()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::pressed))
            .font_family(crate::theme::FAMILY)
            .on_key_down(cx.listener(|layer, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" {
                    cx.stop_propagation();
                    layer.leave(window, cx);
                }
            }))
            .child(
                img(self.picture.clone())
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ObjectFit::Fill),
            )
            .child(shade)
            .children(hint)
            .children(area)
            .children(pins)
            .children(report)
            .children(carried)
            // The pointer and a held press are the window's, wherever
            // they go: over a pin, over the report box, off a pin's ring.
            .child(
                canvas(|_, _, _| (), {
                    let layer = me;
                    move |_, _, window, _| {
                        let moving = layer.clone();
                        window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                            if phase == gpui::DispatchPhase::Bubble {
                                moving.update(cx, |l, cx| l.moved_to(e.position, cx));
                            }
                        });
                        let releasing = layer.clone();
                        window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                            if phase == gpui::DispatchPhase::Bubble && e.button == MouseButton::Left
                            {
                                releasing.update(cx, |l, cx| l.released(e.position, window, cx));
                            }
                        });
                    }
                })
                .absolute()
                .inset_0(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_in_the_picture_is_scaled_to_its_pixels() {
        let spot = Mark::Spot(point(px(100.), px(50.)));
        assert_eq!(spot.in_picture(point(1.5, 1.5)), (150, 75, 0, 0));
        let area = Mark::Area(Bounds::new(point(px(10.), px(20.)), sz(px(30.), px(40.))));
        assert_eq!(area.in_picture(point(2., 2.)), (20, 40, 60, 80));
        assert_eq!(area.in_picture(point(2., 3.)), (20, 60, 60, 120));
        // Its far edges are the nearest pixels' too, and none is off the
        // picture's start.
        let area = Mark::Area(Bounds::new(point(px(-3.), px(0.3)), sz(px(10.), px(1.))));
        assert_eq!(area.in_picture(point(1.5, 1.5)), (0, 0, 11, 2));
    }

    #[test]
    fn a_moved_mark_stays_whole_on_the_screen() {
        let screen = sz(px(800.), px(600.));
        let at = |x: f32, y: f32| point(px(x), px(y));
        let area = |x, y| Mark::Area(Bounds::new(at(x, y), sz(px(100.), px(50.))));
        assert_eq!(area(10., 10.).moved(at(5., 5.), screen), area(15., 15.));
        assert_eq!(area(10., 10.).moved(at(-900., 0.), screen), area(0., 10.));
        assert_eq!(
            area(10., 10.).moved(at(2000., 2000.), screen),
            area(700., 550.)
        );
        assert_eq!(
            Mark::Spot(at(10., 10.)).moved(at(2000., -20.), screen),
            Mark::Spot(at(800., 0.))
        );
    }

    #[test]
    fn a_drag_long_enough_either_way_marks_an_area() {
        let at = |x: f32, y: f32| point(px(x), px(y));
        let marked = |from, to| dragged(from, to, sz(px(800.), px(600.)));
        let area = |x, y, w: f32, h: f32| Some(Bounds::new(at(x, y), sz(px(w), px(h))));
        // Along a line of text, down a column, and either backwards.
        assert_eq!(
            marked(at(100., 200.), at(700., 212.)),
            area(100., 196., 600., 20.)
        );
        assert_eq!(
            marked(at(700., 212.), at(100., 200.)),
            area(100., 196., 600., 20.)
        );
        assert_eq!(
            marked(at(50., 100.), at(50., 400.)),
            area(40., 100., 20., 300.)
        );
        // Thick enough, it is what was dragged; at an edge it stays inside.
        assert_eq!(marked(at(10., 20.), at(40., 60.)), area(10., 20., 30., 40.));
        assert_eq!(
            marked(at(100., 599.), at(300., 599.)),
            area(100., 580., 200., 20.)
        );
        assert_eq!(
            marked(at(100., 1.), at(300., 1.)),
            area(100., 0., 200., 20.)
        );
        assert_eq!(marked(at(100., 100.), at(114., 90.)), None);
    }

    /// What goes hangs from his beak from the moment he has it, he only ever
    /// climbs, and all of it is off the screen when he is done.
    #[test]
    fn he_takes_what_goes_off_the_top_of_the_screen() {
        let screen = sz(px(1600.), px(1000.));
        let whole = Bounds::new(point(px(0.), px(0.)), screen);
        let low = Bounds::new(point(px(500.), px(900.)), sz(px(300.), px(90.)));
        let high = Bounds::new(point(px(0.), px(0.)), sz(px(40.), px(20.)));
        for parts in [vec![whole], vec![low, high, low, low, low, low], vec![]] {
            let what = Load {
                picture: Arc::new(Image::from_bytes(ImageFormat::Png, Vec::new())),
                screen,
                parts,
                perch: None,
            };
            let grip = what.grip();
            let from = point(px(300.), px(300.));
            let moments: Vec<Carried> = (0..(GRAB + AWAY) as u32)
                .map(|at| carried(at as f32, from, grip).expect("still flying"))
                .collect();
            assert_eq!(moments[0].middle, from);
            for pair in moments[GRAB as usize..].windows(2) {
                assert!(pair[1].middle.y <= pair[0].middle.y);
            }
            let reach = |c: &Carried| {
                let by = c.grip - c.middle;
                f32::from(by.x).hypot(f32::from(by.y))
            };
            for held in &moments[GRAB as usize..] {
                assert!((reach(held) - GROWN * BEAK.0.hypot(BEAK.1)).abs() < 0.1);
            }
            let last = moments.last().unwrap();
            assert!(last.middle.y < px(-CLIMBING * GROWN / 2.), "{last:?}");
            for (i, part) in what.parts.iter().enumerate() {
                assert_eq!(load(*part, i, &moments[0]), *part, "from where it stood");
                let held = load(*part, i, last);
                assert!(held.size.width <= px(LOAD.0 + 0.1), "{held:?}");
                assert!(held.size.height <= px(LOAD.1 + 0.1), "{held:?}");
                assert!(held.bottom() < px(0.), "{held:?}");
            }
            assert_eq!(carried(GRAB + AWAY, from, grip), None);
        }
    }

    /// While he lands, the perched pictures are whole before the flying one
    /// starts to go.
    #[test]
    fn he_never_fades_out_while_he_lands() {
        for at in 0..=LAND {
            let at = at as f32;
            assert!(ramp(at, PERCHES).max(1. - ramp(at, FOLDS)) >= 1., "{at}");
        }
    }
}
