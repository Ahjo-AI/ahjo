//! Dials: how much of a whole is used, as an arc round its figure.
//!
//! - [`dial`]: a stone lit from inside, brighter the more is used, its
//!   figure in the middle, as wide as its place up to [`WIDEST`].
//! - [`split`]: the same with what is used in two parts, told apart by how
//!   strongly they are drawn, and [`split_key`], the words for them.
//! - [`ring`]: the same at a row's height, a closed ring and no figure.

use crate::theme::{Theme, alpha, size};
use crate::widgets::boundary::paint;
use crate::widgets::chart::swatch;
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
/// How strongly each part of a split dial is drawn, and the gap between
/// them, in radians.
const PARTS: [f32; 2] = [1., 0.66];
const GAP: f32 = 0.05;
/// A ring's arc, and its radius as a share of its size.
const RING_ARC: f32 = 3.;
const RING_RADIUS: f32 = 0.4;

/// `share` (0 to 1, none when it was not read) of a whole, `figure` in the
/// middle, in the failed colour when `failing`.
pub fn dial(t: &Theme, share: Option<f32>, figure: impl Into<SharedString>, failing: bool) -> Div {
    drawn(t, share, None, figure.into(), failing)
}

/// [`dial`] for `parts` (each 0 to 1) of one whole, one after the other:
/// lit as their sum is.
pub fn split(t: &Theme, parts: [f32; 2], figure: impl Into<SharedString>, failing: bool) -> Div {
    let [first, second] = parts;
    drawn(t, Some(first + second), Some(first), figure.into(), failing)
}

/// What the parts of a [`split`] dial are, `words` for each beside its mark,
/// which has the colour of the dial.
pub fn split_key(t: &Theme, words: [String; 2], failing: bool) -> Div {
    let ink = if failing { t.error } else { t.chart };
    let mut key = div()
        .flex()
        .flex_col()
        .items_center()
        .text_size(px(size::SMALL))
        .text_color(t.text2);
    for (words, strength) in words.into_iter().zip(PARTS) {
        key = key.child(
            div()
                .flex()
                .items_center()
                .gap(px(size::POPUP_GAP))
                .whitespace_nowrap()
                .child(swatch(alpha(ink, strength)))
                .child(words),
        );
    }
    key
}

/// `share` as an arc; with `first`, that much of it as one part and the rest
/// as another.
fn drawn(
    t: &Theme,
    share: Option<f32>,
    first: Option<f32>,
    figure: SharedString,
    failing: bool,
) -> Div {
    let ink = if failing { t.error } else { t.chart };
    let (track, surface) = (t.divider, t.surface);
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
        // Held too: else its row is as tall as the whole place is wide.
        .max_h(px(WIDEST))
        .aspect_square()
        .child(
            canvas(
                |_, _, _| (),
                paint(move |b: Bounds<Pixels>, _: (), window, _| {
                    let d = f32::from(b.size.width).min(f32::from(b.size.height));
                    if let Some(s) = share {
                        glow(b, d * GLOW, alpha(ink, DARK + LIT * s), window);
                    }
                    let mut lit = |from: f32, sweep: f32, ink: Hsla| {
                        arc(b, d * RADIUS, (from, sweep), d * ARC, ink, window);
                    };
                    lit(FROM, SWEEP, track);
                    if let Some(s) = share {
                        // A little is still seen.
                        let whole = SWEEP * s.max(0.01);
                        let one = first.map_or(whole, |f| (SWEEP * f.max(0.)).min(whole));
                        lit(FROM, one, ink);
                        let rest = whole - one - GAP;
                        if rest > 0. {
                            // On the surface, not on the track: else it takes
                            // the track's colour.
                            lit(FROM + one + GAP, rest, surface);
                            lit(FROM + one + GAP, rest, alpha(ink, PARTS[1]));
                        }
                    }
                    for i in 0..=TICKS {
                        let at = i as f32 / TICKS as f32;
                        let is_lit = share.is_some_and(|s| at <= s);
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
                            window.paint_path(p, if is_lit { ink } else { track });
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
                .child(figure),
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

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, Render};

    /// Dials side by side in a row, each over its name, as the Machine page
    /// lays them.
    struct Row;

    impl Render for Row {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::default();
            let place = |i: usize| {
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        dial(&t, Some(0.5), "50%", false)
                            .debug_selector(move || format!("dial-{i}")),
                    )
                    .child(div().w_full().h(px(20.)))
            };
            div().size_full().flex().flex_col().child(
                div()
                    .debug_selector(|| "row".into())
                    .flex()
                    .children((0..4).map(place)),
            )
        }
    }

    #[gpui::test]
    fn a_row_of_dials_is_as_tall_as_they_are(cx: &mut gpui::TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Row);
        for (width, side) in [(1600., WIDEST), (240., 60.)] {
            cx.simulate_resize(sz(px(width), px(900.)));
            cx.run_until_parked();
            let dial = cx.debug_bounds("dial-0").unwrap();
            assert_eq!(dial.size, sz(px(side), px(side)), "at {width}");
            let row = cx.debug_bounds("row").unwrap();
            assert_eq!(row.size.height, px(side + 20.), "at {width}");
        }
    }
}
