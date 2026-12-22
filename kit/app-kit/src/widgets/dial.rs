//! Dials: how much of a whole is used, as an arc round its figure.
//!
//! - [`dial`]: a stone lit from inside, brighter the more is used, its
//!   figure in the middle, as wide as its place up to [`WIDEST`].
//! - [`ring`]: the same at a row's height, a closed ring and no figure.

use crate::theme::{Theme, alpha, size};
use crate::widgets::boundary::paint;
use gpui::{
    Bounds, Corners, Div, Hsla, PathBuilder, Pixels, SharedString, Window, canvas, div, fill,
    point, prelude::*, px, size as sz,
};
use std::f32::consts::{PI, TAU};

/// A dial grows with its place up to this.
pub const WIDEST: f32 = 88.;
/// Its arc runs from the lower left round the top to the lower right.
const FROM: f32 = 0.75 * PI;
const SWEEP: f32 = 1.5 * PI;
/// Its arc's width, its ticks, and where they stand, as shares of its own.
const ARC: f32 = 0.06;
const RADIUS: f32 = 0.42;
const TICKS: usize = 10;
const TICK_FROM: f32 = 0.335;
const TICK_TO: f32 = 0.36;
/// The light inside: discs one in another, each a little of it.
const DISCS: usize = 12;
const GLOW: f32 = 0.31;
/// The light at nothing used and at all of it.
const DARK: f32 = 0.05;
const LIT: f32 = 0.32;
/// A ring's arc, and its radius as a share of its size.
const RING_ARC: f32 = 3.;
const RING_RADIUS: f32 = 0.4;

/// `share` (0 to 1, none when it was not read) of a whole, `figure` in the
/// middle, in the failed colour when `failing`.
pub fn dial(t: &Theme, share: Option<f32>, figure: impl Into<SharedString>, failing: bool) -> Div {
    let ink = if failing { t.error } else { t.chart };
    let track = t.divider;
    let words = match (failing, share) {
        (true, _) => t.error,
        (false, Some(_)) => t.text,
        (false, None) => t.dim,
    };
    let share = share.map(|s| s.clamp(0., 1.));
    div()
        .relative()
        .w_full()
        .max_w(px(WIDEST))
        .aspect_square()
        .child(
            canvas(
                |_, _, _| (),
                paint(move |b: Bounds<Pixels>, _: (), window, _| {
                    let d = f32::from(b.size.width).min(f32::from(b.size.height));
                    if let Some(s) = share {
                        glow(b, d * GLOW, alpha(ink, DARK + LIT * s), window);
                    }
                    arc(b, d * RADIUS, (FROM, SWEEP), d * ARC, track, window);
                    if let Some(s) = share {
                        // A little is still seen.
                        arc(
                            b,
                            d * RADIUS,
                            (FROM, SWEEP * s.max(0.01)),
                            d * ARC,
                            ink,
                            window,
                        );
                    }
                    for i in 0..=TICKS {
                        let at = i as f32 / TICKS as f32;
                        let lit = share.is_some_and(|s| at <= s);
                        let (sin, cos) = (FROM + SWEEP * at).sin_cos();
                        let on = |r: f32| {
                            point(
                                b.center().x + px(d * r * cos),
                                b.center().y + px(d * r * sin),
                            )
                        };
                        let mut tick = PathBuilder::stroke(px(1.));
                        tick.move_to(on(TICK_FROM));
                        tick.line_to(on(TICK_TO));
                        if let Ok(p) = tick.build() {
                            window.paint_path(p, if lit { ink } else { track });
                        }
                    }
                }),
            )
            .absolute()
            .inset_0(),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(size::TEXT))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(words)
                .child(figure.into()),
        )
}

/// `share` (0 to 1) of a whole as a ring `d` across, from the top round.
pub fn ring(t: &Theme, d: f32, share: f32, ink: Hsla) -> impl IntoElement + use<> {
    let track = t.divider;
    canvas(
        |_, _, _| (),
        paint(move |b: Bounds<Pixels>, _: (), window, _| {
            let r = d * RING_RADIUS;
            arc(b, r, (-PI / 2., TAU), RING_ARC, track, window);
            let share = share.clamp(0., 1.);
            if share > 0. {
                arc(b, r, (-PI / 2., TAU * share), RING_ARC, ink, window);
            }
        }),
    )
    .size(px(d))
}

/// An arc about the middle of `b`: `(from, sweep)` in radians, clockwise
/// from the right.
fn arc(
    b: Bounds<Pixels>,
    r: f32,
    (from, sweep): (f32, f32),
    wide: f32,
    ink: Hsla,
    window: &mut Window,
) {
    const STEPS: usize = 64;
    let c = b.center();
    let mut path = PathBuilder::stroke(px(wide));
    for i in 0..=STEPS {
        let (sin, cos) = (from + sweep * i as f32 / STEPS as f32).sin_cos();
        let at = point(c.x + px(r * cos), c.y + px(r * sin));
        if i == 0 {
            path.move_to(at);
        } else {
            path.line_to(at);
        }
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, ink);
    }
}

/// Light in the middle of `b`, `ink` at its heart and gone at `r`.
fn glow(b: Bounds<Pixels>, r: f32, ink: Hsla, window: &mut Window) {
    let c = b.center();
    let part = alpha(ink, ink.a / DISCS as f32);
    for i in 1..=DISCS {
        let r = px(r * i as f32 / DISCS as f32);
        window.paint_quad(
            fill(
                Bounds::new(point(c.x - r, c.y - r), sz(r * 2., r * 2.)),
                part,
            )
            .corner_radii(Corners::all(r)),
        );
    }
}
