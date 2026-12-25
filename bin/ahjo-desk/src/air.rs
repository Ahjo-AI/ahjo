//! A world's air: what moves over its painting while nothing is shown to
//! judge (art-spec, AH58): Korpi's mist and motes, Ahjo's rising embers,
//! AgentQuest's dust in torchlight, Plutus' gold leaf and glints. Each desk
//! names its own (`air` in its world). It is drawn over the empty stage
//! only, where no words stand, and it moves only while someone is there:
//! for [`AWAKE`] after the pointer last moved over it, with the window in
//! front; then it fades out and asks for no more frames.
//!
//! Where each speck is is worked out from the time alone, so nothing is
//! kept or stepped between frames.

use ahjo_app_kit::theme::rgb;
use gpui::{Bounds, ContentMask, IntoElement, PathBuilder, Styled, canvas, point, px};
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// How long the air moves after the pointer last moved over it.
pub const AWAKE: Duration = Duration::from_secs(20);
/// How long it takes to fade out at the end, and in at the start.
const FADE: f32 = 2.;
/// The mock's frames per second, in which its speeds are given.
const FPS: f32 = 60.;

/// When the air began, woke and was last stirred: all it keeps.
pub struct Clock {
    began: Instant,
    woke: Cell<Option<Instant>>,
    stirred: Cell<Option<Instant>>,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            began: Instant::now(),
            woke: Cell::new(None),
            stirred: Cell::new(None),
        }
    }
}

impl Clock {
    /// The pointer moved over it: it moves on for [`AWAKE`]. Whether it
    /// was asleep, and so needs a frame to start.
    pub fn stir(&self) -> bool {
        let now = Instant::now();
        let asleep = self.stirred.get().is_none_or(|s| now - s >= AWAKE);
        if asleep {
            self.woke.set(Some(now));
        }
        self.stirred.set(Some(now));
        asleep
    }

    /// Someone was there within [`AWAKE`].
    pub fn is_awake(&self) -> bool {
        self.now().is_some()
    }

    /// Seconds since it began, and how much shows now; none once asleep.
    fn now(&self) -> Option<(f32, f32)> {
        let now = Instant::now();
        let (woke, stirred) = (self.woke.get()?, self.stirred.get()?);
        let left = AWAKE.as_secs_f32() - (now - stirred).as_secs_f32();
        (left > 0.).then(|| {
            let since = (now - woke).as_secs_f32();
            ((now - self.began).as_secs_f32(), shown(since, left))
        })
    }
}

/// The air drawn over the room it is put in, asking for the next frame
/// only while it is awake and the window is in front.
pub fn layer(air: Air, clock: Rc<Clock>) -> impl IntoElement {
    canvas(
        |b, _, _| b,
        move |_, b: Bounds<gpui::Pixels>, window, _| {
            let Some((t, show)) = clock.now().filter(|_| window.is_window_active()) else {
                return;
            };
            let size = (f32::from(b.size.width), f32::from(b.size.height));
            window.with_content_mask(Some(ContentMask { bounds: b }), |window| {
                for s in specks(air, t, size, show) {
                    let c = point(b.origin.x + px(s.x), b.origin.y + px(s.y));
                    let color = rgb(s.rgb);
                    let circle = |r: f32, a: f32| {
                        gpui::fill(
                            Bounds::new(
                                point(c.x - px(r), c.y - px(r)),
                                gpui::size(px(2. * r), px(2. * r)),
                            ),
                            color.opacity(a),
                        )
                        .corner_radii(px(r))
                    };
                    match s.shape {
                        Shape::Dot => {
                            window.paint_quad(circle(s.r * 3.5, s.alpha * 0.18));
                            window.paint_quad(circle(s.r, s.alpha));
                        }
                        // A soft cloud: rings, fainter outwards.
                        Shape::Cloud => {
                            for k in 1..=4 {
                                window.paint_quad(circle(s.r * k as f32 / 4., s.alpha / 2.));
                            }
                        }
                        Shape::Glint => {
                            let r = s.r * 2.;
                            let mut path = PathBuilder::fill();
                            path.move_to(point(c.x, c.y - px(r)));
                            path.line_to(point(c.x + px(r * 0.18), c.y - px(r * 0.18)));
                            path.line_to(point(c.x + px(r), c.y));
                            path.line_to(point(c.x + px(r * 0.18), c.y + px(r * 0.18)));
                            path.line_to(point(c.x, c.y + px(r)));
                            path.line_to(point(c.x - px(r * 0.18), c.y + px(r * 0.18)));
                            path.line_to(point(c.x - px(r), c.y));
                            path.line_to(point(c.x - px(r * 0.18), c.y - px(r * 0.18)));
                            path.close();
                            if let Ok(path) = path.build() {
                                window.paint_path(path, color.opacity(s.alpha));
                            }
                        }
                    }
                }
            });
            window.request_animation_frame();
        },
    )
    .absolute()
    .size_full()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Air {
    /// Korpi: mist low over the water, and motes in the low sun.
    Mist,
    /// Ahjo: embers rising from the forge.
    Embers,
    /// AgentQuest: dust drifting in torchlight.
    Dust,
    /// Plutus: gold leaf falling, and glints.
    Gold,
}

impl Air {
    /// The air a world names.
    pub fn from_key(key: &str) -> Option<Air> {
        Some(match key {
            "mist" => Air::Mist,
            "embers" => Air::Embers,
            "dust" => Air::Dust,
            "gold" => Air::Gold,
            _ => return None,
        })
    }

    fn count(self) -> usize {
        match self {
            Air::Mist | Air::Embers => 70,
            Air::Dust => 46,
            Air::Gold => 44,
        }
    }
}

/// How a speck is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    /// A soft dot with a glow about it.
    Dot,
    /// A wide, faint cloud.
    Cloud,
    /// A four-pointed glint.
    Glint,
}

/// One speck as it stands now: where (pixels in the room), how big, its
/// colour (0xRRGGBB) and how much of it shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Speck {
    pub x: f32,
    pub y: f32,
    pub r: f32,
    pub rgb: u32,
    pub alpha: f32,
    pub shape: Shape,
}

/// The air of `air` in a room `w` by `h` pixels, `t` seconds in, shown
/// `show` of the way (fading in or out).
pub fn specks(air: Air, t: f32, (w, h): (f32, f32), show: f32) -> Vec<Speck> {
    (0..air.count())
        .filter_map(|i| speck(air, i, t, (w, h)))
        .map(|mut s| {
            s.alpha *= show.clamp(0., 1.);
            s
        })
        .filter(|s| s.alpha > 0.005)
        .collect()
}

/// How much shows `since` seconds after it woke and `left` before it
/// sleeps: fading in, then out.
pub fn shown(since: f32, left: f32) -> f32 {
    (since / FADE).min(left / FADE).clamp(0., 1.)
}

/// Speck `i`, `t` seconds in: each lives a while, then is born again
/// elsewhere, its life staggered from the others'.
fn speck(air: Air, i: usize, t: f32, (w, h): (f32, f32)) -> Option<Speck> {
    let r = |n: u32| unit(i as u32, n);
    let between = |n: u32, a: f32, b: f32| a + r(n) * (b - a);
    // Its lifetime, in seconds, from the mock's frames.
    let kind = pick(air, r(0));
    let life = match kind {
        Kind::Mist => between(1, 1400., 2400.),
        Kind::Mote => between(1, 500., 900.),
        Kind::Ember => between(1, 260., 700.),
        Kind::Dust => between(1, 600., 1100.),
        Kind::Glint => between(1, 120., 260.),
        Kind::Leaf => between(1, 700., 1300.),
    } / FPS;
    let phase = t / life + r(2);
    let born = phase.floor() as u32;
    let k = phase.fract();
    let age = k * life * FPS;
    // Where it was born this life, and how it moves (pixels a frame).
    let q = |n: u32| unit(i as u32 ^ born.wrapping_mul(0x9e37), n + 10);
    let at = |n: u32, a: f32, b: f32| a + q(n) * (b - a);
    let fade = (std::f32::consts::PI * k).sin();
    let s = match kind {
        Kind::Mist => Speck {
            x: at(1, -200., w) + at(2, 0.08, 0.22) * age,
            y: at(3, h * 0.55, h + 60.),
            r: at(4, 120., 280.),
            rgb: 0xcddcc8,
            alpha: at(5, 0.05, 0.09) * fade,
            shape: Shape::Cloud,
        },
        Kind::Mote => Speck {
            x: at(1, 0., w) + at(2, -0.05, 0.12) * age,
            y: at(3, 0., h) + at(4, -0.12, -0.03) * age,
            r: at(5, 0.6, 1.5),
            rgb: 0xffd696,
            alpha: at(6, 0.35, 0.7) * fade,
            shape: Shape::Dot,
        },
        Kind::Ember => {
            let x0 = if q(1) < 0.55 {
                at(2, w * 0.3, w * 0.8)
            } else {
                at(2, 0., w)
            };
            let hot = q(7) > 0.7;
            let cool = 1. - k;
            let (g, b) = if hot {
                (150. + 80. * cool, 70. + 60. * cool)
            } else {
                (90. + 70. * cool, 30. + 20. * cool)
            };
            Speck {
                x: x0 + at(3, -0.25, 0.25) * age + ((age + x0) / 26.).sin() * 0.35 * 8.,
                y: h + at(4, 0., 40.) + at(5, -1.3, -0.35) * age,
                r: at(6, 0.7, 2.1),
                rgb: 0xff0000 | ((g as u32) << 8) | b as u32,
                alpha: (1. - k) * 0.95,
                shape: Shape::Dot,
            }
        }
        Kind::Dust => Speck {
            x: at(1, 0., w) + at(2, 0.04, 0.18) * age,
            y: at(3, 0., h) + at(4, -0.06, 0.03) * age,
            r: at(5, 0.6, 1.7),
            rgb: 0xffdcaa,
            alpha: at(6, 0.25, 0.55) * fade,
            shape: Shape::Dot,
        },
        Kind::Glint => Speck {
            x: at(1, 0., w * 0.75),
            y: at(2, 0., h),
            r: at(3, 3., 7.) * fade,
            rgb: 0xfff1c8,
            alpha: 0.75 * fade,
            shape: Shape::Glint,
        },
        Kind::Leaf => Speck {
            x: at(1, 0., w) + at(2, -0.05, 0.05) * age,
            y: at(3, -20., h) + at(4, 0.06, 0.2) * age,
            r: at(5, 0.6, 1.6),
            rgb: 0xecce82,
            alpha: at(6, 0.3, 0.6) * fade,
            shape: Shape::Dot,
        },
    };
    let margin = s.r * 2.;
    (s.x > -margin && s.x < w + margin && s.y > -margin && s.y < h + margin).then_some(s)
}

#[derive(Clone, Copy)]
enum Kind {
    Mist,
    Mote,
    Ember,
    Dust,
    Glint,
    Leaf,
}

/// Which speck a world's air makes, its mix as in the mock.
fn pick(air: Air, r: f32) -> Kind {
    match air {
        Air::Mist if r < 0.42 => Kind::Mist,
        Air::Mist => Kind::Mote,
        Air::Embers => Kind::Ember,
        Air::Dust => Kind::Dust,
        Air::Gold if r < 0.25 => Kind::Glint,
        Air::Gold => Kind::Leaf,
    }
}

/// A number from 0 to 1 fixed by `(i, n)`: the same every frame.
fn unit(i: u32, n: u32) -> f32 {
    let mut x = i.wrapping_mul(0x85eb_ca6b) ^ n.wrapping_mul(0xc2b2_ae35) ^ 0x27d4_eb2f;
    x ^= x >> 15;
    x = x.wrapping_mul(0x2c1b_3c6d);
    x ^= x >> 12;
    x = x.wrapping_mul(0x297a_2d39);
    x ^= x >> 15;
    (x >> 8) as f32 / (1u32 << 24) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_world_names_its_air_and_it_moves_with_time_alone() {
        assert_eq!(Air::from_key("embers"), Some(Air::Embers));
        assert_eq!(Air::from_key("rain"), None);
        let room = (1000., 700.);
        for air in [Air::Mist, Air::Embers, Air::Dust, Air::Gold] {
            let now = specks(air, 12.5, room, 1.);
            assert!(!now.is_empty(), "{air:?} shows");
            // The same moment is the same air: nothing is kept between frames.
            assert_eq!(now, specks(air, 12.5, room, 1.));
            assert_ne!(now, specks(air, 13., room, 1.), "{air:?} moves");
            assert!(now.iter().all(|s| s.alpha <= 1. && s.r > 0.));
        }
        // Embers rise.
        let ember = |t| speck(Air::Embers, 3, t, room).map(|s| s.y);
        if let (Some(a), Some(b)) = (ember(10.), ember(10.2)) {
            assert!(b < a);
        }
    }

    #[test]
    fn it_sleeps_a_while_after_the_pointer_last_moved() {
        let clock = Clock::default();
        assert!(!clock.is_awake(), "nobody was there yet");
        assert!(clock.stir() && clock.is_awake());
        let Some(long_ago) = Instant::now().checked_sub(AWAKE) else {
            return;
        };
        clock.stirred.set(Some(long_ago));
        assert!(!clock.is_awake());
    }

    #[test]
    fn it_fades_in_and_out_and_is_gone_asleep() {
        assert_eq!(shown(0., 20.), 0.);
        assert_eq!(shown(5., 10.), 1.);
        assert!(shown(19., 1.) < 1.);
        assert!(specks(Air::Dust, 4., (800., 600.), 0.).is_empty());
    }
}
