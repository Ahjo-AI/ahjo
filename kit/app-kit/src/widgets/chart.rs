//! Charts: measures drawn over time on scales that do not move, and the
//! words that tell what they show. The module owns the pointing (what is
//! under the pointer, said in the chart's own readout or a popup beside
//! it), the width (labels that would crowd are left out) and the tick
//! labels; a page gives the data and the words.
//!
//! - [`time_stack`]: kinds of one measure stacked over a span, on a fixed
//!   scale, each kind a [`Theme::series`] colour; the span pointed at is
//!   read in its readout line, and may open what the page shows for it
//!   and act when pressed, as an hour's square does.
//! - [`hour_grid`]: days as rows of 24 hours, each hour a square shaded by
//!   its [`Level`], marked for a problem or a restart, hatched when the
//!   machine was off, edged in dots when it was up with nothing recorded,
//!   and empty while still to come. Pointing at a
//!   square opens what the page shows for it; pressing it acts.
//! - [`legend`]: the kinds a chart shows, each a swatch and its name;
//!   pointing at one opens its split, which [`split`] draws.
//! - [`key`]: what the squares' shades and marks mean, which [`info`], a
//!   small (i), opens.

use crate::popup::{Opener, OpensPopupOnClick, Spot};
use crate::theme::{Theme, alpha, size, theme};
use gpui::{
    AnyElement, App, BorderStyle, Bounds, ContentMask, Corners, DispatchPhase, Edges, ElementId,
    Hitbox, HitboxBehavior, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, PathBuilder, Pixels,
    SharedString, Window, canvas, div, fill, point, prelude::*, px, quad, relative, size as sz,
};
use std::rc::Rc;
use std::time::Duration;

/// A time stack's height as drawn, its scale's labels' column and the room
/// under it for the time's labels.
pub const STACK_H: f32 = 132.;
const SCALE_W: f32 = 44.;
const AXIS_H: f32 = 18.;
/// The least room between two time labels.
const TICK_W: f32 = 48.;
/// The readout line over a time stack.
const READOUT_H: f32 = 18.;
const HAIRLINE: f32 = 1.;
/// The ground's line between two stacked kinds.
const SEAM: f32 = 1.;
/// An hour's square, the room between squares and a row's day label.
const CELL_H: f32 = 16.;
const CELL_GAP: f32 = 2.;
const DAY_W: f32 = 52.;
const HOURS_H: f32 = 16.;
/// A problem's outline and a restart's ring.
const MARK: f32 = 1.5;
/// The stripes of an hour nothing was recorded in: their spacing.
const STRIPE: f32 = 4.;
/// A dot of a not-recorded square's edge.
const DOT: f32 = 1.5;
/// A legend's swatch, and a split's bar at its longest.
const SWATCH: f32 = 10.;
/// The (i) that opens a key.
const INFO: f32 = 20.;
const SPLIT_BAR: f32 = 120.;
const SPLIT_NAME: f32 = 140.;
/// How long the pointer rests on a square before its popup opens.
const REST: Duration = Duration::from_millis(240);

/// How busy an hour was, from a percentage of what the machine has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Idle,
    Light,
    Working,
    Busy,
    Full,
}

impl Level {
    /// Idle under 8%, light to 25%, working to half, busy over half, full
    /// over 80%.
    pub fn of(percent: f32) -> Self {
        match percent {
            p if p > 80. => Self::Full,
            p if p > 50. => Self::Busy,
            p if p > 25. => Self::Working,
            p if p > 8. => Self::Light,
            _ => Self::Idle,
        }
    }

    /// Its square's shade: the theme's grey ramp, nearer the text the more
    /// there was. A level is an amount, not a state, so no level takes a
    /// state's colour; a problem is its own mark.
    pub fn ink(self, t: &Theme) -> Hsla {
        t.ramp[self as usize]
    }

    pub const ALL: [Level; 5] = [
        Self::Idle,
        Self::Light,
        Self::Working,
        Self::Busy,
        Self::Full,
    ];

    pub fn words(self) -> &'static str {
        match self {
            Self::Idle => "idle, under 8%",
            Self::Light => "light, 8–25%",
            Self::Working => "working, 25–50%",
            Self::Busy => "busy, over half",
            Self::Full => "full, over 80%",
        }
    }
}

/// What an hour's square shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Shade {
    /// Still to come: an empty square.
    #[default]
    Future,
    /// The machine was off: hatched.
    Off,
    /// Nothing was recorded, and the machine is not known to have been
    /// off: up with the meter not running, or before what the journal
    /// tells. Empty, with a dotted edge.
    NotRecorded,
    Level(Level),
}

/// An hour's square: its shade and its marks.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hour {
    pub shade: Shade,
    /// Something failed in it (a process killed for memory).
    pub problem: bool,
    /// The machine started in it.
    pub restart: bool,
}

/// One kind in a [`time_stack`]: its colour and its value in each span,
/// `None` where nothing was recorded.
pub struct Layer {
    pub ink: Hsla,
    pub values: Vec<Option<f32>>,
}

type Readout = Box<dyn Fn(Option<usize>, &Theme) -> AnyElement>;
type OnSpan = Rc<dyn Fn(usize, Spot, &mut Window, &mut App)>;
type PressSpan = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// Kinds of one measure stacked over `count` spans of `step` ms from
/// `start`, from 0 at the foot to `top` at the head, which no value moves.
pub fn time_stack(
    id: impl Into<ElementId>,
    start: u64,
    step: u64,
    count: usize,
    top: f32,
) -> TimeStack {
    TimeStack {
        id: id.into(),
        start,
        step: step.max(1),
        count,
        top: if top > 0. { top } else { 1. },
        layers: vec![],
        scale: vec![],
        ticks: vec![],
        readout: None,
        ground: None,
        point: None,
        press: None,
    }
}

/// See [`time_stack`].
#[derive(IntoElement)]
pub struct TimeStack {
    id: ElementId,
    start: u64,
    step: u64,
    count: usize,
    top: f32,
    layers: Vec<Layer>,
    scale: Vec<(f32, SharedString)>,
    ticks: Vec<(u64, SharedString)>,
    readout: Option<Readout>,
    ground: Option<Hsla>,
    point: Option<OnSpan>,
    press: Option<PressSpan>,
}

impl TimeStack {
    /// The next kind up, from the foot.
    pub fn layer(mut self, ink: Hsla, values: Vec<Option<f32>>) -> Self {
        self.layers.push(Layer { ink, values });
        self
    }

    /// A value on the scale, labelled at the left with a faint rule across.
    pub fn scale(mut self, value: f32, label: impl Into<SharedString>) -> Self {
        self.scale.push((value, label.into()));
        self
    }

    /// A moment labelled under the chart; labels that would crowd at the
    /// chart's width are left out.
    pub fn tick(mut self, at: u64, label: impl Into<SharedString>) -> Self {
        self.ticks.push((at, label.into()));
        self
    }

    /// The line over the chart: what it says with the span pointed at, or
    /// with none.
    pub fn readout(mut self, read: impl Fn(Option<usize>, &Theme) -> AnyElement + 'static) -> Self {
        self.readout = Some(Box::new(read));
        self
    }

    /// What the chart stands on, for the seams between its kinds (the
    /// page's ground if not said).
    pub fn ground(mut self, ground: Hsla) -> Self {
        self.ground = Some(ground);
        self
    }

    /// The pointer rested on a span: open what it shows against its spot,
    /// as [`HourGrid::on_point`].
    pub fn on_point(
        mut self,
        point: impl Fn(usize, Spot, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.point = Some(Rc::new(point));
        self
    }

    /// A span was pressed.
    pub fn on_press(mut self, press: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.press = Some(Rc::new(press));
        self
    }
}

/// What a chart keeps from one frame to the next.
#[derive(Default)]
struct Pointing {
    at: Option<usize>,
    width: Option<f32>,
    /// The wait before the span's popup.
    wait: Option<gpui::Task<()>>,
}

/// The stacked tops of each span: `tops[k][i]` is the top of kind `k` in
/// span `i`, `None` where nothing was recorded.
fn stacked(layers: &[Layer], count: usize) -> Vec<Vec<Option<f32>>> {
    let mut tops = vec![];
    let mut under = vec![0f32; count];
    for layer in layers {
        let mut row = vec![];
        for (i, base) in under.iter_mut().enumerate() {
            let recorded = layers
                .iter()
                .any(|l| l.values.get(i).copied().flatten().is_some());
            if recorded {
                *base += layer.values.get(i).copied().flatten().unwrap_or(0.).max(0.);
                row.push(Some(*base));
            } else {
                row.push(None);
            }
        }
        tops.push(row);
    }
    tops
}

/// The runs of spans with something recorded, as index ranges.
fn runs(recorded: &[bool]) -> Vec<std::ops::Range<usize>> {
    let mut out = vec![];
    let mut from = None;
    for (i, r) in recorded.iter().chain([&false]).enumerate() {
        match (from, *r) {
            (None, true) => from = Some(i),
            (Some(f), false) => {
                out.push(f..i);
                from = None;
            }
            _ => {}
        }
    }
    out
}

/// The labels that stand apart at `width`: each at least [`TICK_W`] from
/// the last kept and inside the chart.
fn spaced(at: &[f32], width: f32) -> Vec<usize> {
    let mut kept = vec![];
    let mut last = f32::NEG_INFINITY;
    for (i, x) in at.iter().enumerate() {
        let x = x * width;
        if x - last >= TICK_W && x >= TICK_W / 2. && x <= width - TICK_W / 2. {
            kept.push(i);
            last = x;
        }
    }
    kept
}

impl RenderOnce for TimeStack {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = theme(cx).clone();
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| Pointing::default());
        let (pointed, width) = {
            let s = state.read(cx);
            (s.at.filter(|i| *i < self.count), s.width)
        };
        let span = (self.count as u64 * self.step).max(1) as f32;
        let share = |at: u64| at.saturating_sub(self.start) as f32 / span;
        let tops = stacked(&self.layers, self.count);
        let inks: Vec<Hsla> = self.layers.iter().map(|l| l.ink).collect();
        let ground = self.ground.unwrap_or(t.bg);
        let (count, top) = (self.count, self.top);
        let (point_at, press) = (self.point.clone(), self.press.clone());
        let pressable = press.is_some();
        let rule = alpha(t.divider, 0.6);
        let hair = alpha(t.text2, 0.6);
        let scale_at: Vec<f32> = self.scale.iter().map(|(v, _)| *v).collect();
        let keep = state.clone();
        let plot = canvas(
            move |b, window, _| window.insert_hitbox(b, HitboxBehavior::Normal),
            move |b: Bounds<Pixels>, hitbox: Hitbox, window, cx| {
                let w = b.size.width;
                let h = b.size.height;
                let x_of = move |edge: f32| b.origin.x + w * (edge / count.max(1) as f32);
                let y_of = |v: f32| b.origin.y + h * (1. - (v / top).clamp(0., 1.));
                for v in &scale_at {
                    window.paint_quad(fill(
                        Bounds::new(point(b.origin.x, y_of(*v)), sz(w, px(HAIRLINE))),
                        rule,
                    ));
                }
                let recorded: Vec<bool> = (0..count)
                    .map(|i| tops.first().is_some_and(|row| row[i].is_some()))
                    .collect();
                for run in runs(&recorded) {
                    // Each kind's top through the spans' middles, flat to
                    // the run's ends.
                    let line = |k: Option<usize>| -> Vec<gpui::Point<Pixels>> {
                        let v = |i: usize| k.map_or(0., |k| tops[k][i].unwrap_or(0.));
                        let mut pts = vec![point(x_of(run.start as f32), y_of(v(run.start)))];
                        for i in run.clone() {
                            pts.push(point(x_of(i as f32 + 0.5), y_of(v(i))));
                        }
                        pts.push(point(x_of(run.end as f32), y_of(v(run.end - 1))));
                        pts
                    };
                    for (k, ink) in inks.iter().enumerate() {
                        let upper = line(Some(k));
                        let lower = line(k.checked_sub(1));
                        let mut area = PathBuilder::fill();
                        area.move_to(upper[0]);
                        for p in &upper[1..] {
                            area.line_to(*p);
                        }
                        for p in lower.iter().rev() {
                            area.line_to(*p);
                        }
                        area.close();
                        if let Ok(p) = area.build() {
                            window.paint_path(p, *ink);
                        }
                        let mut seam = PathBuilder::stroke(px(SEAM));
                        seam.move_to(upper[0]);
                        for p in &upper[1..] {
                            seam.line_to(*p);
                        }
                        if let Ok(p) = seam.build() {
                            window.paint_path(p, ground);
                        }
                    }
                }
                window.paint_quad(fill(
                    Bounds::new(
                        point(b.origin.x, b.origin.y + h - px(HAIRLINE)),
                        sz(w, px(HAIRLINE)),
                    ),
                    rule,
                ));
                if let Some(i) = pointed {
                    window.paint_quad(fill(
                        Bounds::new(point(x_of(i as f32 + 0.5), b.origin.y), sz(px(HAIRLINE), h)),
                        hair,
                    ));
                }
                let state = keep.clone();
                let width = f32::from(w);
                if state.read(cx).width != Some(width) {
                    state.update(cx, |s, cx| {
                        s.width = Some(width);
                        cx.notify();
                    });
                }
                let span_at = move |x: Pixels| {
                    let share = ((x - b.origin.x) / b.size.width).clamp(0., 0.9999);
                    (share * count as f32) as usize
                };
                if pressable {
                    window.set_cursor_style(gpui::CursorStyle::PointingHand, &hitbox);
                }
                let hovered = hitbox.clone();
                let (moved, point_at) = (state.clone(), point_at.clone());
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let at = hovered.is_hovered(window).then(|| span_at(e.position.x));
                    if moved.read(cx).at == at {
                        return;
                    }
                    let wait = at.zip(point_at.clone()).map(|(i, open)| {
                        let rested = moved.clone();
                        let left = x_of(i as f32);
                        let span =
                            Bounds::new(point(left, b.origin.y), sz(x_of(i as f32 + 1.) - left, h));
                        window.spawn(cx, async move |cx| {
                            cx.background_executor().timer(REST).await;
                            let _ = cx.update(|window, cx| {
                                if rested.read(cx).at == Some(i) {
                                    open(i, Spot::thing(span), window, cx);
                                }
                            });
                        })
                    });
                    moved.update(cx, |s, cx| {
                        s.at = at;
                        s.wait = wait;
                        cx.notify();
                    });
                });
                if let Some(press) = press.clone() {
                    window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                        if phase != DispatchPhase::Bubble
                            || e.button != MouseButton::Left
                            || !hitbox.is_hovered(window)
                        {
                            return;
                        }
                        state.update(cx, |s, _| s.wait = None);
                        press(span_at(e.position.x), window, cx);
                    });
                }
            },
        )
        .size_full();
        let mut scale = div().relative().w(px(SCALE_W)).h_full().flex_none();
        for (v, label) in self.scale {
            let from_top = relative(1. - (v / self.top).clamp(0., 1.));
            scale = scale.child(
                div()
                    .absolute()
                    .top(from_top)
                    .mt(px(-size::SMALL * 0.7))
                    .right(px(size::POPUP_GAP * 2.))
                    .text_size(px(size::SMALL))
                    .text_color(t.dim)
                    .whitespace_nowrap()
                    .child(label),
            );
        }
        let at: Vec<f32> = self.ticks.iter().map(|(at, _)| share(*at)).collect();
        let kept = width.map_or_else(|| (0..at.len()).collect(), |w| spaced(&at, w));
        let mut axis = div().relative().h(px(AXIS_H)).ml(px(SCALE_W));
        for i in kept {
            let (_, label) = &self.ticks[i];
            axis = axis.child(
                div()
                    .absolute()
                    .left(relative(at[i]))
                    .w(px(TICK_W))
                    .ml(px(-TICK_W / 2.))
                    .flex()
                    .justify_center()
                    .text_size(px(size::SMALL))
                    .text_color(t.dim)
                    .child(label.clone()),
            );
        }
        let readout = self.readout.map(|read| {
            div()
                .h(px(READOUT_H))
                .ml(px(SCALE_W))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(size::SMALL))
                .text_color(t.text2)
                .child(read(pointed, &t))
        });
        let named = format!("chart-{}", self.id);
        div()
            .id(self.id)
            .debug_selector(move || named)
            .w_full()
            .flex()
            .flex_col()
            .children(readout)
            .child(
                div()
                    .flex()
                    .h(px(STACK_H))
                    .child(scale)
                    .child(div().relative().flex_1().min_w_0().h_full().child(plot)),
            )
            .child(axis)
    }
}

type OnHour = Rc<dyn Fn(usize, usize, Spot, &mut Window, &mut App)>;
type PressHour = Rc<dyn Fn(usize, usize, &mut Window, &mut App)>;

/// Days as rows of 24 hours: `rows` gives each day's label and its hours,
/// from midnight.
pub fn hour_grid(id: impl Into<ElementId>, rows: Vec<(SharedString, [Hour; 24])>) -> HourGrid {
    HourGrid {
        id: id.into(),
        rows,
        point: None,
        press: None,
    }
}

/// See [`hour_grid`].
#[derive(IntoElement)]
pub struct HourGrid {
    id: ElementId,
    rows: Vec<(SharedString, [Hour; 24])>,
    point: Option<OnHour>,
    press: Option<PressHour>,
}

impl HourGrid {
    /// The pointer rested on the square of row `row`, hour `hour`: open
    /// what it shows against `spot` (a popup [`crate::popup::Popup::until_leave`],
    /// with [`crate::popup::Popup::on_origin_click`] for a press while it is open).
    pub fn on_point(
        mut self,
        point: impl Fn(usize, usize, Spot, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.point = Some(Rc::new(point));
        self
    }

    /// A square was pressed. An hour still to come takes no press.
    pub fn on_press(
        mut self,
        press: impl Fn(usize, usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.press = Some(Rc::new(press));
        self
    }
}

/// Where the pointer rests on a grid, and the wait before its popup.
#[derive(Default)]
struct Resting {
    at: Option<(usize, usize)>,
    wait: Option<gpui::Task<()>>,
}

/// The square of hour `col` in row `row` of a grid drawn in `b`.
fn cell(b: Bounds<Pixels>, row: usize, col: usize) -> Bounds<Pixels> {
    let w = (f32::from(b.size.width) - 23. * CELL_GAP) / 24.;
    Bounds::new(
        point(
            b.origin.x + px(col as f32 * (w + CELL_GAP)),
            b.origin.y + px(row as f32 * (CELL_H + CELL_GAP)),
        ),
        sz(px(w.max(1.)), px(CELL_H)),
    )
}

/// The square under `at`, if any.
fn cell_at(b: Bounds<Pixels>, rows: usize, at: gpui::Point<Pixels>) -> Option<(usize, usize)> {
    if !b.contains(&at) {
        return None;
    }
    let w = (f32::from(b.size.width) + CELL_GAP) / 24.;
    let col = (f32::from(at.x - b.origin.x) / w) as usize;
    let row = (f32::from(at.y - b.origin.y) / (CELL_H + CELL_GAP)) as usize;
    (row < rows && col < 24 && cell(b, row, col).contains(&at)).then_some((row, col))
}

/// An hour's square drawn in `b`, as a grid and a key draw it.
fn paint_hour(hour: Hour, b: Bounds<Pixels>, pointed: bool, t: &Theme, window: &mut Window) {
    let radius = px(size::RADIUS_TAG);
    match hour.shade {
        Shade::Future => window.paint_quad(quad(
            b,
            radius,
            gpui::transparent_black(),
            px(HAIRLINE),
            alpha(t.divider, 0.8),
            BorderStyle::Dashed,
        )),
        Shade::Off => {
            window.paint_quad(fill(b, alpha(t.divider, 0.25)).corner_radii(radius));
            let stripe = alpha(t.divider, 0.9);
            window.with_content_mask(Some(ContentMask { bounds: b }), |window| {
                let h = f32::from(b.size.height);
                let mut x = -h;
                while x < f32::from(b.size.width) {
                    let mut line = PathBuilder::stroke(px(HAIRLINE));
                    line.move_to(point(b.origin.x + px(x), b.origin.y + b.size.height));
                    line.line_to(point(b.origin.x + px(x + h), b.origin.y));
                    if let Ok(p) = line.build() {
                        window.paint_path(p, stripe);
                    }
                    x += STRIPE;
                }
            });
        }
        Shade::NotRecorded => {
            // Dots along the edge, a dot's width apart.
            let ink = alpha(t.text2, 0.7);
            let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
            let dot = |x: f32, y: f32, window: &mut Window| {
                window.paint_quad(fill(
                    Bounds::new(
                        point(b.origin.x + px(x), b.origin.y + px(y)),
                        sz(px(DOT), px(DOT)),
                    ),
                    ink,
                ));
            };
            let mut x = 0.;
            while x <= w - DOT {
                dot(x, 0., window);
                dot(x, h - DOT, window);
                x += DOT * 2.5;
            }
            let mut y = DOT * 2.5;
            while y <= h - DOT * 2. {
                dot(0., y, window);
                dot(w - DOT, y, window);
                y += DOT * 2.5;
            }
        }
        Shade::Level(level) => {
            window.paint_quad(fill(b, level.ink(t)).corner_radii(radius));
        }
    }
    if hour.problem {
        window.paint_quad(quad(
            b,
            radius,
            gpui::transparent_black(),
            px(MARK),
            t.error,
            BorderStyle::Solid,
        ));
        // An exclamation: a stroke and a dot in the failed colour, on the
        // ground so it reads on any shade.
        let c = b.center();
        let mark = Bounds::new(
            point(c.x - px(3.), b.origin.y + px(2.)),
            sz(px(6.), b.size.height - px(4.)),
        );
        window.paint_quad(fill(mark, t.surface).corner_radii(px(size::RADIUS_TAG)));
        let tall = f32::from(mark.size.height);
        window.paint_quad(fill(
            Bounds::new(
                point(c.x - px(1.), mark.origin.y + px(1.)),
                sz(px(2.), px(tall * 0.55)),
            ),
            t.error,
        ));
        window.paint_quad(fill(
            Bounds::new(
                point(c.x - px(1.), mark.origin.y + px(tall - 3.)),
                sz(px(2.), px(2.)),
            ),
            t.error,
        ));
    }
    if hour.restart {
        // A ring: the machine started here.
        let d = (f32::from(b.size.height) * 0.55)
            .min(f32::from(b.size.width) - 2.)
            .max(4.);
        let c = b.center();
        let ring = Bounds::new(point(c.x - px(d / 2.), c.y - px(d / 2.)), sz(px(d), px(d)));
        // On a plate of the ground, as the problem's mark is, so it reads
        // on any shade.
        let plate = ring.dilate(px(1.5));
        window.paint_quad(fill(plate, t.surface).corner_radii(Corners::all(px(d / 2. + 1.5))));
        window.paint_quad(quad(
            ring,
            Corners::all(px(d / 2.)),
            gpui::transparent_black(),
            Edges::all(px(MARK)),
            t.text,
            BorderStyle::Solid,
        ));
    }
    if pointed {
        window.paint_quad(quad(
            b,
            radius,
            gpui::transparent_black(),
            px(HAIRLINE),
            t.accent,
            BorderStyle::Solid,
        ));
    }
}

impl RenderOnce for HourGrid {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = theme(cx).clone();
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| Resting::default());
        let pointed = state.read(cx).at;
        let rows = self.rows.len();
        let hours: Vec<[Hour; 24]> = self.rows.iter().map(|(_, h)| *h).collect();
        let (point_at, press) = (self.point.clone(), self.press.clone());
        let theme_for_paint = t.clone();
        let height = rows as f32 * (CELL_H + CELL_GAP) - CELL_GAP;
        let plot = canvas(
            move |b, window, _| window.insert_hitbox(b, HitboxBehavior::Normal),
            move |b: Bounds<Pixels>, hitbox: Hitbox, window, _| {
                for (r, row) in hours.iter().enumerate() {
                    for (c, hour) in row.iter().enumerate() {
                        let on = pointed == Some((r, c)) && hour.shade != Shade::Future;
                        paint_hour(*hour, cell(b, r, c), on, &theme_for_paint, window);
                    }
                }
                let pressable = hours.clone();
                let live = move |r: usize, c: usize| pressable[r][c].shade != Shade::Future;
                let moved = state.clone();
                let hovered = hitbox.clone();
                let point_at = point_at.clone();
                let hours_moved = hours.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let at = hovered
                        .is_hovered(window)
                        .then(|| cell_at(b, rows, e.position))
                        .flatten()
                        .filter(|(r, c)| hours_moved[*r][*c].shade != Shade::Future);
                    if moved.read(cx).at == at {
                        return;
                    }
                    let wait = match (at, point_at.clone()) {
                        (Some((r, c)), Some(open)) => {
                            let rested = moved.clone();
                            Some(window.spawn(cx, async move |cx| {
                                cx.background_executor().timer(REST).await;
                                let _ = cx.update(|window, cx| {
                                    if rested.read(cx).at == Some((r, c)) {
                                        open(r, c, Spot::thing(cell(b, r, c)), window, cx);
                                    }
                                });
                            }))
                        }
                        _ => None,
                    };
                    moved.update(cx, |s, cx| {
                        s.at = at;
                        s.wait = wait;
                        cx.notify();
                    });
                });
                let pressed = state.clone();
                let press = press.clone();
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble
                        || e.button != MouseButton::Left
                        || !hitbox.is_hovered(window)
                    {
                        return;
                    }
                    let Some((r, c)) = cell_at(b, rows, e.position).filter(|(r, c)| live(*r, *c))
                    else {
                        return;
                    };
                    pressed.update(cx, |s, _| s.wait = None);
                    if let Some(press) = &press {
                        press(r, c, window, cx);
                    }
                });
            },
        )
        .w_full()
        .h(px(height));
        let mut labels = div()
            .w(px(DAY_W))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(CELL_GAP));
        for (label, _) in &self.rows {
            labels = labels.child(
                div()
                    .h(px(CELL_H))
                    .flex()
                    .items_center()
                    .text_size(px(size::SMALL))
                    .text_color(t.dim)
                    .whitespace_nowrap()
                    .child(label.clone()),
            );
        }
        let mut head = div().flex().h(px(HOURS_H)).ml(px(DAY_W));
        for h in 0..24 {
            head = head.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .whitespace_nowrap()
                    .text_size(px(size::SMALL))
                    .text_color(t.dim)
                    .when(h % 6 == 0, |d| d.child(format!("{h:02}"))),
            );
        }
        let named = format!("chart-{}", self.id);
        div()
            .id(self.id)
            .debug_selector(move || named)
            .w_full()
            .flex()
            .flex_col()
            .child(head)
            .child(
                div()
                    .flex()
                    .child(labels)
                    .child(div().flex_1().min_w_0().child(plot)),
            )
    }
}

/// One kind a chart shows: its name and colour, and whether pointing at
/// it opens its split.
pub struct Entry {
    pub name: SharedString,
    pub ink: Hsla,
    pub split: bool,
}

type OpenSplit = Rc<dyn Fn(usize, Spot, &mut Window, &mut App)>;

/// The kinds a chart shows, in a row. Pointing at an entry with a split
/// (or pressing it) runs `open` with its place in `entries` and its spot:
/// the page opens a popup [`crate::popup::Popup::until_leave`] there
/// showing [`split`].
pub fn legend(
    id: impl Into<ElementId>,
    entries: Vec<Entry>,
    open: impl Fn(usize, Spot, &mut Window, &mut App) + 'static,
) -> Legend {
    Legend {
        id: id.into(),
        entries,
        open: Rc::new(open),
    }
}

/// See [`legend`].
#[derive(IntoElement)]
pub struct Legend {
    id: ElementId,
    entries: Vec<Entry>,
    open: OpenSplit,
}

/// A kind's mark beside its name: a small square in its colour.
pub fn swatch(ink: Hsla) -> gpui::Div {
    div()
        .size(px(SWATCH))
        .flex_none()
        .rounded(px(size::RADIUS_TAG))
        .bg(ink)
}

impl RenderOnce for Legend {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = theme(cx).clone();
        let count = self.entries.len();
        let openers = window
            .use_keyed_state(self.id.clone(), cx, |_, _| Vec::<Opener>::new())
            .clone();
        if openers.read(cx).len() != count {
            openers.update(cx, |o, _| o.resize_with(count, Opener::default));
        }
        let openers = openers.read(cx).clone();
        let mut row = div()
            .id(self.id.clone())
            .flex()
            .flex_wrap()
            .gap_x(px(size::PAD / 2.))
            .gap_y(px(size::POPUP_GAP));
        for (i, (entry, opener)) in self.entries.into_iter().zip(openers).enumerate() {
            let named = format!("legend-{}", entry.name);
            let item = div()
                .id(ElementId::NamedInteger(
                    format!("{}-entry", self.id).into(),
                    i as u64,
                ))
                .debug_selector(move || named)
                .relative()
                .flex()
                .items_center()
                .gap(px(size::POPUP_GAP * 1.5))
                .px(px(size::POPUP_GAP))
                .rounded(px(size::RADIUS_SMALL))
                .text_size(px(size::NOTE))
                .text_color(t.text2)
                .child(swatch(entry.ink))
                .child(entry.name);
            let item = if entry.split {
                let open = self.open.clone();
                item.hover(|d| d.bg(t.accent_soft()))
                    .on_popup_hover(&opener, move |spot, window, cx| open(i, spot, window, cx))
            } else {
                item
            };
            row = row.child(item);
        }
        row
    }
}

type OpenInfo = Rc<dyn Fn(Spot, &mut Window, &mut App)>;

/// A small round (i): resting on it (or pressing it) runs `open` with its
/// spot, where the page opens what explains the thing beside it, such as
/// [`key`], in a popup [`crate::popup::Popup::until_leave`].
pub fn info(
    id: impl Into<ElementId>,
    open: impl Fn(Spot, &mut Window, &mut App) + 'static,
) -> Info {
    Info {
        id: id.into(),
        open: Rc::new(open),
    }
}

/// See [`info`].
#[derive(IntoElement)]
pub struct Info {
    id: ElementId,
    open: OpenInfo,
}

impl RenderOnce for Info {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = theme(cx).clone();
        let opener = window
            .use_keyed_state(self.id.clone(), cx, |_, _| Opener::default())
            .read(cx)
            .clone();
        let named = format!("info-{}", self.id);
        let open = self.open;
        div()
            .id(self.id)
            .debug_selector(move || named)
            .relative()
            .flex_none()
            .size(px(INFO))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .border_1()
            .border_color(t.divider)
            .text_size(px(size::SMALL))
            .text_color(t.text2)
            .cursor_pointer()
            .hover(|d| d.border_color(t.accent).text_color(t.text))
            .child("i")
            .on_popup_hover(&opener, move |spot, window, cx| open(spot, window, cx))
    }
}

/// A kind's split, as its legend entry opens it: a title, a line under it,
/// and each part's name, a bar in the kind's colour at its share of the
/// largest, and its value in words.
pub fn split(
    t: &Theme,
    title: impl Into<SharedString>,
    under: impl Into<SharedString>,
    ink: Hsla,
    parts: Vec<(SharedString, f32, SharedString)>,
) -> gpui::Div {
    let most = parts.iter().map(|(_, v, _)| *v).fold(0f32, f32::max);
    let mut list = div()
        .flex()
        .flex_col()
        .gap(px(size::POPUP_GAP))
        .mt(px(size::POPUP_GAP * 2.));
    for (name, v, words) in parts {
        let share = if most > 0. {
            (v / most).clamp(0., 1.)
        } else {
            0.
        };
        list = list.child(
            div()
                .flex()
                .items_center()
                .gap(px(size::POPUP_GAP * 2.))
                .text_size(px(size::NOTE))
                .child(
                    div()
                        .w(px(SPLIT_NAME))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_color(t.text2)
                        .child(name),
                )
                .child(
                    div().w(px(SPLIT_BAR)).flex_none().child(
                        div()
                            .h(px(SWATCH * 0.8))
                            .w(px((SPLIT_BAR * share).max(2.)))
                            .rounded(px(size::RADIUS_TAG))
                            .bg(ink),
                    ),
                )
                .child(div().text_color(t.text).whitespace_nowrap().child(words)),
        );
    }
    div()
        .p(px(size::PAD / 2.))
        .flex()
        .flex_col()
        .child(
            div()
                .text_size(px(size::TEXT))
                .text_color(t.text)
                .child(title.into()),
        )
        .child(
            div()
                .text_size(px(size::SMALL))
                .text_color(t.dim)
                .child(under.into()),
        )
        .child(list)
}

/// What an hour grid's squares mean: each level's shade, a problem, a
/// restart, an hour the machine was off and one it was up with nothing
/// recorded, each drawn as a grid draws it.
pub fn key(t: &Theme) -> gpui::Div {
    let mut list = div().flex().flex_col().gap(px(size::POPUP_GAP * 1.5));
    let mut rows: Vec<(Hour, &'static str)> = Level::ALL
        .iter()
        .map(|l| {
            (
                Hour {
                    shade: Shade::Level(*l),
                    ..Hour::default()
                },
                l.words(),
            )
        })
        .collect();
    let plain = Shade::Level(Level::Idle);
    rows.push((
        Hour {
            shade: plain,
            problem: true,
            restart: false,
        },
        "problem",
    ));
    rows.push((
        Hour {
            shade: plain,
            problem: false,
            restart: true,
        },
        "restart",
    ));
    rows.push((
        Hour {
            shade: Shade::Off,
            ..Hour::default()
        },
        "off",
    ));
    rows.push((
        Hour {
            shade: Shade::NotRecorded,
            ..Hour::default()
        },
        "nothing recorded",
    ));
    for (hour, words) in rows {
        let drawn = t.clone();
        list = list.child(
            div()
                .flex()
                .items_center()
                .gap(px(size::POPUP_GAP * 2.))
                .text_size(px(size::NOTE))
                .text_color(t.text2)
                .child(
                    div().w(px(CELL_H * 1.25)).h(px(CELL_H)).flex_none().child(
                        canvas(
                            |_, _, _| (),
                            move |b, _, window, _| paint_hour(hour, b, false, &drawn, window),
                        )
                        .size_full(),
                    ),
                )
                .child(words),
        );
    }
    list
}

/// The height of a grid of `rows` days, with its hours' labels.
pub fn grid_height(rows: usize) -> f32 {
    HOURS_H + rows as f32 * (CELL_H + CELL_GAP) - CELL_GAP
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_level_is_read_from_its_share() {
        assert_eq!(Level::of(0.), Level::Idle);
        assert_eq!(Level::of(8.), Level::Idle);
        assert_eq!(Level::of(20.), Level::Light);
        assert_eq!(Level::of(50.), Level::Working);
        assert_eq!(Level::of(51.), Level::Busy);
        assert_eq!(Level::of(80.5), Level::Full);
    }

    /// A kind stacks on the ones under it; a span where nothing was
    /// recorded is a gap in every kind, a kind missing where others were
    /// recorded counts as nothing.
    #[test]
    fn kinds_stack_and_a_silence_is_a_gap() {
        let layers = vec![
            Layer {
                ink: gpui::black(),
                values: vec![Some(1.), None, Some(2.)],
            },
            Layer {
                ink: gpui::black(),
                values: vec![Some(3.), None, None],
            },
        ];
        let tops = stacked(&layers, 3);
        assert_eq!(tops[0], [Some(1.), None, Some(2.)]);
        assert_eq!(tops[1], [Some(4.), None, Some(2.)]);
        assert_eq!(runs(&[true, false, true, true]), [0..1, 2..4]);
    }

    #[test]
    fn labels_that_would_crowd_are_left_out() {
        // None hangs over an edge, and each stands a label's width from
        // the last.
        let at: Vec<f32> = (0..=10).map(|i| i as f32 / 10.).collect();
        assert_eq!(spaced(&at, 100.), [3]);
        assert_eq!(spaced(&at, 1000.), [1, 2, 3, 4, 5, 6, 7, 8, 9]);
        assert_eq!(spaced(&at, 300.), [1, 3, 5, 7, 9]);
    }

    #[test]
    fn a_square_is_found_under_the_pointer_and_not_in_the_gaps() {
        let b = Bounds::new(
            point(px(0.), px(0.)),
            sz(px(24. * 10. + 23. * CELL_GAP), px(40.)),
        );
        assert_eq!(cell_at(b, 2, point(px(1.), px(1.))), Some((0, 0)));
        assert_eq!(cell_at(b, 2, point(px(12.5), px(19.))), Some((1, 1)));
        assert_eq!(cell_at(b, 2, point(px(10.5), px(1.))), None);
        assert_eq!(cell_at(b, 1, point(px(1.), px(19.))), None);
    }
}
