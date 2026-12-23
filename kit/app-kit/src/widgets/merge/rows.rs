//! The rows any comparison of two texts is drawn with: a line's number, its
//! sign's wash, and its text coloured as code.
use crate::theme::{Theme, size};
use crate::widgets::syntax;
use gpui::{Div, SharedString, div, prelude::*, px};

/// A letter's width in the kit's mono face, as a share of its size.
const ADVANCE: f32 = 0.6;
/// A changed line's wash.
pub const WASH: f32 = 0.12;
/// A line's height at text `text` pixels: the code's.
pub fn line(text: f32) -> f32 {
    (text * 1.55).round()
}

pub fn number_width(digits: usize, text: f32) -> f32 {
    size::SMALL * text / size::TEXT * ADVANCE * (digits + 2) as f32
}

pub fn number(t: &Theme, n: Option<usize>, digits: usize, text: f32) -> Div {
    let small = size::SMALL * text / size::TEXT;
    div()
        .flex_none()
        .w(px(number_width(digits, text)))
        .pr(px(size::HEAD_GAP))
        .flex()
        .justify_end()
        .text_size(px(small))
        .text_color(t.dim)
        .child(n.map(|n| n.to_string()).unwrap_or_default())
}

/// What colours a line as code: its language and what it starts inside.
pub type Paint = Option<(&'static syntax::Lang, syntax::Carry)>;

/// A line's text, `left` pixels of it scrolled out of view to the left.
pub fn text_cell(t: &Theme, text: &str, paint: Paint, left: f32) -> Div {
    let text = text.replace('\t', "    ");
    let cell = div()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap();
    let inner = div().ml(px(-left));
    let Some((lang, carry)) = paint else {
        return cell.child(inner.child(text));
    };
    let colours: Vec<_> = syntax::spans(lang, &text, carry)
        .0
        .into_iter()
        .map(|(range, token)| {
            let style = gpui::HighlightStyle {
                color: Some(syntax::colour(t, token)),
                ..Default::default()
            };
            (range, style)
        })
        .collect();
    cell.child(
        inner.child(gpui::StyledText::new(SharedString::from(text)).with_highlights(colours)),
    )
}

pub fn line_box(text: f32) -> Div {
    div().h(px(line(text))).w_full().flex().items_center()
}
