//! The name of the node a thing is on, where more than one node shows.

use crate::theme::{Theme, size};
use ahjo_app_kit::widgets::kit;
use gpui::{Div, FontWeight, SharedString, Stateful, div, prelude::*, px};

/// A node by its whole name, where one is picked.
pub fn name(t: &Theme, label: String) -> Div {
    div()
        .flex_none()
        .whitespace_nowrap()
        .text_size(px(size::SMALL))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.text2)
        .child(label)
}

/// [`name`] beside a session's at `place`, cut where it would crowd it; the
/// pointer over it reads it whole.
pub fn beside(t: &Theme, place: &str, label: String) -> Stateful<Div> {
    name(t, label.clone())
        .id(SharedString::from(format!("node-of-{place}")))
        .max_w(px(size::NODE_NAME_MAX))
        .overflow_hidden()
        .text_ellipsis()
        .tooltip(kit::tip(label))
}
