//! The name of the node a thing is on, where more than one node shows.

use crate::theme::{Theme, size};
use gpui::{Div, FontWeight, div, prelude::*, px};

/// A node by its name, cut where it would crowd what stands beside it.
pub fn name(t: &Theme, label: String) -> Div {
    div()
        .flex_none()
        .max_w(px(size::NODE_NAME_MAX))
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .text_size(px(size::SMALL))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.text2)
        .child(label)
}
