//! One rule for zooming what the user reads or works in, on every
//! surface that has a size of its own (a terminal, a code view, a picture,
//! a reader): Ctrl+wheel over the surface zooms it, Ctrl+= (or Ctrl++) and
//! Ctrl+- step it from the keyboard, Ctrl+0 puts it back. Each surface keeps
//! its own level where it keeps its other settings; this reads the gesture.

use crate::chords::KeyLike;
use crate::keymap::From;
use crate::keys_file;
use gpui::{
    App, DispatchPhase, HitboxBehavior, IntoElement, Keystroke, Pixels, Point, ScrollDelta,
    ScrollEvent, Styled, Window, canvas,
};
use std::cell::Cell;
use std::rc::Rc;

/// What a zoom gesture asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zoom {
    In,
    Out,
    Reset,
}

/// How zooming reads in the Keys panel.
pub const HINT: &str = "Zoom: Ctrl+wheel over a terminal, code, a picture, a page you read or a calendar's hours zooms it; anywhere else, the whole app.";

/// The whole app's size, in percent of its own measures: the `size`
/// setting. Terminals keep their text size through it; code, pictures and
/// the relay canvas zoom on top of it.
///
/// It is the window's own scale, which `vendor/gpui-pre` adds to GPUI
/// (`Window::set_ui_scale`, marked `Ahjo:`). It works as a browser's zoom
/// does: GPUI multiplies the display's scale factor by it and divides the
/// viewport and every input position by it, so every measure grows
/// together (tokens, a page's own pixels, what a canvas draws, a measured
/// text width) and no view needs to know the zoom. GPUI's rem size is not
/// used: it would scale only what is written in rems, and the apps size
/// everything in pixels, much of it from measured widths.
pub mod app {
    use super::Zoom;

    pub const DEFAULT: u16 = 100;
    pub const MIN: u16 = 75;
    pub const MAX: u16 = 200;
    pub const STEP: u16 = 5;

    /// What a window's measures are multiplied by at `percent`, held in range.
    pub fn scale(percent: u16) -> f32 {
        f32::from(percent.clamp(MIN, MAX)) / 100.
    }

    /// The size a gesture takes `at` to, `n` steps at a time; `None` when
    /// it would not change.
    pub fn zoomed(at: u16, z: Zoom, n: i32) -> Option<u16> {
        let to = match z {
            Zoom::Reset => DEFAULT,
            Zoom::In | Zoom::Out => {
                let n = if z == Zoom::In { n } else { -n };
                // From a size off the steps (typed into app.json), the first
                // step lands on one.
                let base = i32::from(at.clamp(MIN, MAX));
                let snapped = if n > 0 {
                    base - base % i32::from(STEP)
                } else {
                    base + (i32::from(STEP) - base % i32::from(STEP)) % i32::from(STEP)
                };
                (snapped + n * i32::from(STEP)).clamp(i32::from(MIN), i32::from(MAX)) as u16
            }
        };
        (to != at).then_some(to)
    }

    /// What the toast says at `percent`.
    pub fn words(percent: u16, cx: &gpui::App) -> String {
        if percent == DEFAULT {
            format!("App zoom {percent}%")
        } else {
            format!("App zoom {percent}%{}", super::resets(cx))
        }
    }
}

thread_local! {
    /// A surface with its own zoom took this wheel event's Ctrl+wheel.
    static CLAIMED: Cell<bool> = const { Cell::new(false) };
    /// The zoom [`ask`] is handing on.
    static ASKED: Cell<Option<Zoom>> = const { Cell::new(None) };
}

/// Put over a surface with a zoom of its own that reads Ctrl+wheel in its
/// own scroll handler (a terminal, the relay canvas): the wheel there
/// stays the surface's, and the app's zoom leaves it alone. `over` says
/// whether a point in it is where the surface zooms (a terminal's body, not
/// its head).
pub fn claim(over: impl Fn(Point<Pixels>, &App) -> bool + 'static) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture
                    && e.modifiers.control
                    && hitbox.should_handle_scroll(window)
                    && over(e.position, cx)
                {
                    CLAIMED.set(true);
                }
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// The app's zoom: takes every Ctrl+wheel no surface took and gives `on`
/// its steps, before any list scrolls by it. Drawn last of all (a deferred
/// element above every other), so each surface's own [`catch`] or
/// [`claim`] has heard the wheel first, a layer's too.
pub fn app_catch(
    wheel: Rc<Cell<Wheel>>,
    on: impl Fn(i32, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    gpui::deferred(
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                let wheel = wheel.clone();
                window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    if CLAIMED.replace(false) {
                        return;
                    }
                    let mut w = wheel.get();
                    let steps = w.steps(e);
                    wheel.set(w);
                    if let Some(n) = steps {
                        cx.stop_propagation();
                        if n != 0 {
                            on(n, window, cx);
                        }
                    }
                });
            },
        )
        .absolute()
        .size_0(),
    )
    .with_priority(usize::MAX)
}

/// The zoom actions, by their names in `keys.toml`: what the keys panel
/// calls each, and the key of its own it has by default.
pub const ACTIONS: [(Zoom, &str, &str, &str); 3] = [
    (Zoom::In, "zoom.in", "Zoom in", "+"),
    (Zoom::Out, "zoom.out", "Zoom out", "-"),
    (Zoom::Reset, "zoom.reset", "Reset zoom", "0"),
];

/// The zoom a key asks for: the user's own key for it (`keys.toml`), else
/// Ctrl and the browser's, with or without Shift.
pub fn from_key(k: &Keystroke, window: &Window, cx: &App) -> Option<Zoom> {
    if let Some(asked) = ASKED.get() {
        return Some(asked);
    }
    let Some(keys) = keys_file::keys(cx) else {
        return by_default(k);
    };
    let keys = keys.read(cx);
    let mut pressed = KeyLike::of_stroke(k);
    // The platforms drop Shift from a key whose shifted character they
    // report.
    pressed.shift |= window.modifiers().shift;
    ACTIONS.iter().find_map(|&(zoom, id, ..)| {
        let own = keys.of(id);
        let hit = match keys.from(id) {
            // Its key may be another action's now: then it has none.
            From::Default => !own.is_empty() && by_default(k) == Some(zoom),
            _ => own.iter().any(|c| c.matches(&pressed)),
        };
        hit.then_some(zoom)
    })
}

fn by_default(k: &Keystroke) -> Option<Zoom> {
    let m = &k.modifiers;
    if !m.control || m.alt || m.platform {
        return None;
    }
    match k.key.as_str() {
        "=" | "+" => Some(Zoom::In),
        "-" => Some(Zoom::Out),
        "0" => Some(Zoom::Reset),
        _ => None,
    }
}

/// Zooms what has the keyboard, as its key would, whatever that key is.
pub fn ask(zoom: Zoom, window: &mut Window, cx: &mut App) {
    // Any key carries it: what hears it asks `from_key`. Ctrl, so that
    // it types nothing where no zoom is.
    let key = Keystroke {
        key: "zoom".into(),
        modifiers: gpui::Modifiers {
            control: true,
            ..Default::default()
        },
        ..Default::default()
    };
    ASKED.set(Some(zoom));
    window.dispatch_keystroke(key, cx);
    ASKED.set(None);
}

/// A zoom is on its way to what has the keyboard ([`ask`]).
pub fn asked() -> bool {
    ASKED.get().is_some()
}

/// What the note of a zoom ends with, naming the key that resets it;
/// nothing when it has none.
pub fn resets(cx: &App) -> String {
    match reset_key(cx) {
        Some(key) => format!(" · {key} resets"),
        None => String::new(),
    }
}

/// The key that resets a zoom.
pub fn reset_key(cx: &App) -> Option<String> {
    match keys_file::keys(cx) {
        Some(_) => keys_file::hint("zoom.reset", cx),
        None => Some("Ctrl+0".into()),
    }
}

/// A touchpad's pixels that make one step.
const PIXELS_PER_STEP: f32 = 50.;
/// The lines a mouse wheel's notch scrolls as the platforms report it
/// (three on Linux, and Windows' default): one step.
const LINES_PER_STEP: f32 = 3.;

/// The wheel with Ctrl held, as steps: a mouse's notch is one, a touchpad's
/// pixels add up to one. It keeps the part of a step not yet taken.
#[derive(Clone, Copy, Debug, Default)]
pub struct Wheel {
    rest: f32,
}

impl Wheel {
    /// `None` when the scroll is not a zoom (Ctrl is not held, or Alt or
    /// Shift is): it stays the surface's own scroll. Otherwise the steps it
    /// makes, up being in, and zero while a touchpad's step builds up.
    pub fn steps(&mut self, e: &ScrollEvent) -> Option<i32> {
        let m = &e.modifiers;
        if !m.control || m.alt || m.shift || m.platform {
            return None;
        }
        let amount = match e.delta {
            ScrollDelta::Lines(l) => l.y / LINES_PER_STEP,
            ScrollDelta::Pixels(p) => f32::from(p.y) / PIXELS_PER_STEP,
        };
        let total = self.rest + amount;
        let whole = total.trunc();
        self.rest = total - whole;
        Some(whole as i32)
    }
}

/// Put over a surface that scrolls (a list, a reader, a code view), it
/// takes Ctrl+wheel before the surface's own scroll does and gives `on` the
/// steps; any other wheel scrolls as before. Something drawn over it (a
/// menu, a dialog) keeps its wheel.
pub fn catch(
    wheel: Rc<Cell<Wheel>>,
    on: impl Fn(i32, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || !hitbox.should_handle_scroll(window) {
                    return;
                }
                let mut w = wheel.get();
                let steps = w.steps(e);
                wheel.set(w);
                if let Some(n) = steps {
                    cx.stop_propagation();
                    // The app's zoom never hears it, so nothing claimed it.
                    CLAIMED.set(false);
                    if n != 0 {
                        on(n, window, cx);
                    }
                }
            });
        },
    )
    // Over the whole surface, wherever among its children it is put.
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// A size `at` stepped `n` times by `by`, held between `min` and `max`;
/// `None` when it would not change.
pub fn step(at: f32, n: i32, by: f32, min: f32, max: f32) -> Option<f32> {
    let to = (at + n as f32 * by).clamp(min, max);
    (to != at).then_some(to)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, point, px};

    fn key(k: &str, control: bool, alt: bool) -> Keystroke {
        Keystroke {
            modifiers: Modifiers {
                control,
                alt,
                ..Default::default()
            },
            key: k.into(),
            key_char: None,
        }
    }

    fn wheel(delta: ScrollDelta, control: bool) -> ScrollEvent {
        ScrollEvent {
            position: point(px(0.), px(0.)),
            delta,
            modifiers: Modifiers {
                control,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn ctrl_and_the_browser_keys_zoom_and_nothing_else_does() {
        assert_eq!(by_default(&key("=", true, false)), Some(Zoom::In));
        assert_eq!(by_default(&key("+", true, false)), Some(Zoom::In));
        assert_eq!(by_default(&key("-", true, false)), Some(Zoom::Out));
        assert_eq!(by_default(&key("0", true, false)), Some(Zoom::Reset));
        assert_eq!(by_default(&key("=", false, false)), None);
        assert_eq!(
            by_default(&key("=", true, true)),
            None,
            "Alt+Ctrl is not a zoom"
        );
        assert_eq!(by_default(&key("9", true, false)), None);
    }

    #[test]
    fn a_notch_is_a_step_and_a_touchpad_adds_up_to_one() {
        let mut w = Wheel::default();
        let notch = wheel(ScrollDelta::Lines(point(0., 3.)), true);
        assert_eq!(w.steps(&notch), Some(1));
        let down = wheel(ScrollDelta::Lines(point(0., -6.)), true);
        assert_eq!(w.steps(&down), Some(-2));
        // A wheel with finer notches adds up to a step, as a touchpad does.
        let fine = wheel(ScrollDelta::Lines(point(0., 1.5)), true);
        assert_eq!(w.steps(&fine), Some(0));
        assert_eq!(w.steps(&fine), Some(1));
        let plain = wheel(ScrollDelta::Lines(point(0., 1.)), false);
        assert_eq!(w.steps(&plain), None, "without Ctrl the wheel scrolls");
        let bit = wheel(ScrollDelta::Pixels(point(px(0.), px(30.))), true);
        assert_eq!(w.steps(&bit), Some(0));
        assert_eq!(w.steps(&bit), Some(1), "60 pixels made one step");
    }

    #[test]
    fn the_app_zoom_steps_in_fives_within_its_range_and_resets_to_100() {
        use app::zoomed;
        assert_eq!(zoomed(100, Zoom::In, 1), Some(105));
        assert_eq!(zoomed(100, Zoom::In, 6), Some(130));
        assert_eq!(zoomed(100, Zoom::Out, 2), Some(90));
        assert_eq!(zoomed(130, Zoom::Reset, 1), Some(100));
        assert_eq!(zoomed(100, Zoom::Reset, 1), None);
        assert_eq!(zoomed(app::MAX, Zoom::In, 1), None);
        assert_eq!(zoomed(app::MIN, Zoom::Out, 3), None);
        // A size typed off the steps lands on one at the first step.
        assert_eq!(zoomed(112, Zoom::In, 1), Some(115));
        assert_eq!(zoomed(112, Zoom::Out, 1), Some(110));
        assert_eq!(zoomed(500, Zoom::Out, 1), Some(195));
        assert_eq!(app::scale(115), 1.15);
        assert_eq!(app::scale(5), 0.75, "held in range");
    }

    #[test]
    fn a_step_stays_in_range_and_says_when_it_did_nothing() {
        assert_eq!(step(14., 1, 1., 9., 32.), Some(15.));
        assert_eq!(step(14., -3, 1., 9., 32.), Some(11.));
        assert_eq!(step(32., 1, 1., 9., 32.), None);
        assert_eq!(step(31., 5, 1., 9., 32.), Some(32.));
    }
}
