//! How a page's document looks: the sizes, gaps and inks its page gives.

use crate::theme::{FAMILY, Theme, alpha, ty};
use gpui::{FontWeight, Hsla, SharedString};

/// Sizes and gaps in pixels, as they are drawn: a page that zooms gives
/// them zoomed.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub family: SharedString,
    pub display: SharedString,
    pub display_weight: FontWeight,
    pub mono: SharedString,
    /// The words' size and line, and code's and a table's.
    pub text: f32,
    pub line: f32,
    pub code: f32,
    /// The size and line of a first-level heading the page begins with.
    pub title: (f32, f32),
    /// The sizes of headings of the first, the second and the deeper
    /// levels.
    pub heads: [f32; 3],
    /// Between blocks, between a list's items, and what a heading has
    /// above it beside the first.
    pub gap: f32,
    pub item_gap: f32,
    pub head_gap: f32,
    /// How far in an item's words and a quote's stand.
    pub indent: f32,
    pub quote_bar: f32,
    pub corner: f32,
    /// The words; headings, bold and code among them; quotes and fenced
    /// code; marks of items and what is done.
    pub ink: Hsla,
    pub strong: Hsla,
    pub soft: Hsla,
    pub dim: Hsla,
    pub rule: Hsla,
    pub code_ground: Hsla,
    pub selection: Hsla,
    pub caret: Hsla,
}

impl Look {
    /// The theme's own, for words of `text` pixels.
    pub fn of(t: &Theme, text: f32) -> Look {
        Look {
            family: t.ty.reading.into(),
            display: t.ty.display.into(),
            display_weight: t.ty.display_weight,
            mono: FAMILY.into(),
            text,
            line: text * ty::READ_LEADING,
            code: text * 0.85,
            title: (text * 1.75, text * 2.3),
            heads: [text * 1.25, text * 1.25, text * 1.07],
            gap: text * 0.9,
            item_gap: text * 0.4,
            head_gap: text * 0.8,
            indent: text * 1.3,
            quote_bar: 3.,
            corner: 6.,
            ink: alpha(t.text, 0.92),
            strong: t.text,
            soft: t.text2,
            dim: t.dim,
            rule: t.divider,
            code_ground: alpha(t.bg, 0.6),
            selection: t.selection,
            caret: t.accent,
        }
    }
}

impl Default for Look {
    fn default() -> Look {
        Look::of(&Theme::default(), ty::TITLE)
    }
}
