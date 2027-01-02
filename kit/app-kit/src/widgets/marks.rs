//! What stands at the two ends of the tab bar, drawn by hand for its size:
//! the app's raven, after Ahjo Swarm's desktop icon, and the keyboard of
//! Keys. Each shape is an SVG in `assets/marks` that says only where the
//! colour goes, so the theme gives the colour and the shape is drawn anew,
//! sharp, at every scale.

use crate::theme::Theme;
use gpui::{Div, Hsla, Svg, div, prelude::*, px, svg};

const RAVEN_BODY: &[u8] = include_bytes!("../../assets/marks/raven-body.svg");
const RAVEN_LINE: &[u8] = include_bytes!("../../assets/marks/raven-line.svg");
const RAVEN_EYE: &[u8] = include_bytes!("../../assets/marks/raven-eye.svg");
const KEYBOARD: &[u8] = include_bytes!("../../assets/marks/keyboard.svg");
const KEYBOARD_OFF: &[u8] = include_bytes!("../../assets/marks/keyboard-off.svg");

/// The keyboard's width and height: its edges and keys stand on whole
/// pixels at this size and at twice it.
pub const KEYBOARD_W: f32 = 26.;
const KEYBOARD_H: f32 = 24.;

fn shape(bytes: &[u8], colour: Hsla) -> Svg {
    svg().data(bytes).flex_none().text_color(colour)
}

/// The raven's head, `side` square: black in any theme, its outline the
/// accent, its eye the lightest the theme has.
pub fn raven(t: &Theme, side: f32) -> Div {
    let eye = if t.light { t.bg } else { t.text };
    let layer = |bytes, colour| shape(bytes, colour).absolute().top_0().left_0().size_full();
    div()
        .relative()
        .flex_none()
        .size(px(side))
        .child(layer(RAVEN_BODY, t.raven()))
        .child(layer(RAVEN_LINE, t.accent))
        .child(layer(RAVEN_EYE, eye))
}

/// A keyboard, quiet while the shortcuts are on; while they are off a
/// feather lies across it, in the accent. The pointer on its `group` lights it.
pub fn keyboard(t: &Theme, is_on: bool, group: &'static str) -> Svg {
    let (bytes, colour) = match is_on {
        true => (KEYBOARD, t.text2),
        false => (KEYBOARD_OFF, t.accent),
    };
    let lit = t.text;
    shape(bytes, colour)
        .w(px(KEYBOARD_W))
        .h(px(KEYBOARD_H))
        .group_hover(group, move |s| s.text_color(lit))
}
