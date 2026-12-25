//! One block of a document as elements: a text a piece, set in the page's
//! look.

use super::look::Look;
use super::map::{Block, Kind, Piece, Style};
use crate::text::text_select::overlay;
use crate::theme::alpha;
use crate::widgets::code::FOUND_WASH;
use gpui::{
    Div, FontStyle, FontWeight, HighlightStyle, Hsla, Pixels, SharedString, StrikethroughStyle,
    StyledText, TextLayout, UnderlineStyle, div, prelude::*, px,
};
use std::ops::Range;

/// What drawing a block takes besides it.
pub(super) struct Set<'a> {
    pub look: &'a Look,
    /// The colour of a link by what it leads to.
    pub link: &'a dyn Fn(&str) -> Hsla,
    /// The bytes chosen.
    pub chosen: Option<Range<usize>>,
    /// The bytes a find found, in order.
    pub found: &'a [Range<usize>],
    /// The bytes an input method is composing.
    pub composed: Option<Range<usize>>,
    pub width: Pixels,
}

/// How a block stands to the one before it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Stand {
    /// The space above it.
    pub gap: f32,
    /// It goes on in the same quote.
    pub joined: bool,
    /// It is the page's title.
    pub title: bool,
}

impl Set<'_> {
    /// The block, and the layouts of its pieces in order.
    pub fn block(&self, b: &Block, stand: Stand) -> (Div, Vec<TextLayout>) {
        let look = self.look;
        let mut layouts = vec![];
        let text = |p: &Piece| self.piece(p, look.line, &mut layouts);
        let first = b.pieces.first();
        let inner = match &b.kind {
            Kind::Heading(level) => {
                let (size, line) = match (stand.title, level) {
                    (true, _) => look.title,
                    (_, 1) => (look.heads[0], look.heads[0] * 1.4),
                    (_, 2) => (look.heads[1], look.heads[1] * 1.4),
                    _ => (look.heads[2], look.heads[2] * 1.4),
                };
                div()
                    .when(!stand.title, |d| d.pt(px(look.head_gap)))
                    .text_size(px(size))
                    .line_height(px(line))
                    .font_family(look.display.clone())
                    .font_weight(look.display_weight)
                    .text_color(look.strong)
                    .children(first.map(|p| self.piece(p, line, &mut layouts)))
            }
            Kind::Para => div().children(first.map(text)),
            Kind::Item(item) => {
                let mark: SharedString = match (item.checked, &item.number) {
                    (Some(true), _) => "\u{2611}".into(),
                    (Some(false), _) => "\u{2610}".into(),
                    (None, Some(number)) => number.clone().into(),
                    (None, None) => "\u{2013}".into(),
                };
                div()
                    .flex()
                    .child(
                        div()
                            .flex_none()
                            .w(px(look.indent + 4.))
                            .text_color(look.dim)
                            .child(mark),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .when(item.checked == Some(true), |d| d.text_color(look.dim))
                            .children(first.map(text)),
                    )
            }
            Kind::Code(_) | Kind::Front => {
                let line = look.code * 1.55;
                div()
                    .p(px(14.))
                    .bg(look.code_ground)
                    .rounded(px(look.corner))
                    .font_family(look.mono.clone())
                    .text_size(px(look.code))
                    .line_height(px(line))
                    .text_color(look.soft)
                    .overflow_x_hidden()
                    .children(first.map(|p| self.piece(p, line, &mut layouts)))
            }
            Kind::Rule => {
                let is_chosen = (self.chosen.as_ref())
                    .is_some_and(|c| c.start <= b.bytes.start && b.bytes.end <= c.end);
                // What shows it chosen stands around the line.
                let around = look.gap / 2.;
                let line = div()
                    .py(px(around))
                    .when(is_chosen, |d| d.bg(look.selection))
                    .child(div().h(px(1.)).bg(look.rule));
                div().py(px(look.gap - around)).child(line)
            }
            Kind::Table(rows) => self.table(rows, &b.pieces, &mut layouts),
        };
        // What an item holds stands under its words.
        let inset = match (&b.kind, b.depth) {
            (_, 0) => 0.,
            (Kind::Item(_), depth) => depth as f32 * look.indent,
            (_, depth) => depth as f32 * look.indent + 4.,
        };
        let mut set = div().w_full().pl(px(inset)).child(inner);
        if stand.joined {
            set = set.pt(px(stand.gap));
        }
        for _ in 0..b.quotes {
            set = div()
                .w_full()
                .pl(px(look.indent - look.quote_bar))
                .border_l(px(look.quote_bar))
                .border_color(alpha(look.soft, 0.35))
                .text_color(look.soft)
                .child(set);
        }
        let set = div()
            .w(self.width)
            .when(!stand.joined, |d| d.pt(px(stand.gap)))
            .font_family(look.family.clone())
            .text_size(px(look.text))
            .line_height(px(look.line))
            .text_color(look.ink)
            .child(set);
        (set, layouts)
    }

    fn table(&self, rows: &[usize], cells: &[Piece], layouts: &mut Vec<TextLayout>) -> Div {
        let look = self.look;
        let line = look.code * 1.5;
        let columns = rows.iter().max().copied().unwrap_or(0);
        let mut cells = cells.iter();
        let mut table = div()
            .flex()
            .flex_col()
            .text_size(px(look.code))
            .line_height(px(line))
            .border_1()
            .border_color(look.rule)
            .rounded(px(look.corner));
        for (r, n) in rows.iter().enumerate() {
            let mut row = div()
                .flex()
                .when(r > 0, |d| {
                    d.border_t_1().border_color(alpha(look.rule, 0.6))
                })
                .when(r == 0, |d| {
                    d.font_weight(FontWeight::BOLD).text_color(look.strong)
                });
            for c in 0..columns {
                let cell = if c < *n { cells.next() } else { None };
                row = row.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .px(px(10.))
                        .py(px(6.))
                        .children(cell.map(|p| self.piece(p, line, layouts))),
                );
            }
            table = table.child(row);
        }
        table
    }

    /// One text, at least a line high: an empty one is a line too.
    fn piece(&self, p: &Piece, line: f32, layouts: &mut Vec<TextLayout>) -> Div {
        let mut styles = self.styles(p);
        let first = self.found.partition_point(|r| r.end <= p.bytes.start);
        let here = self.found[first..].iter();
        for r in here.take_while(|r| r.start < p.bytes.end) {
            if let Some(drawn) = p.drawn(r) {
                styles = overlay(&styles, drawn, |s| HighlightStyle {
                    background_color: Some(alpha(self.look.caret, FOUND_WASH)),
                    ..s
                });
            }
        }
        if let Some(drawn) = self.chosen.as_ref().and_then(|r| p.drawn(r)) {
            styles = overlay(&styles, drawn, |s| HighlightStyle {
                background_color: Some(self.look.selection),
                ..s
            });
        }
        if let Some(drawn) = self.composed.as_ref().and_then(|r| p.drawn(r)) {
            styles = overlay(&styles, drawn, |s| HighlightStyle {
                underline: Some(UnderlineStyle {
                    thickness: px(1.),
                    color: None,
                    wavy: false,
                }),
                ..s
            });
        }
        let code = (p.spans.iter())
            .filter(|s| s.style == Style::Code)
            .map(|s| (s.drawn.clone(), self.look.mono.clone()));
        let text = StyledText::new(p.text.clone())
            .with_highlights(styles)
            .with_font_family_overrides(code);
        layouts.push(text.layout().clone());
        div().min_h(px(line)).child(text)
    }

    /// The piece's spans as separate stretches, each with all the styles
    /// over it.
    fn styles(&self, p: &Piece) -> Vec<(Range<usize>, HighlightStyle)> {
        let mut cuts: Vec<usize> = (p.spans.iter())
            .flat_map(|s| [s.drawn.start, s.drawn.end])
            .collect();
        cuts.sort_unstable();
        cuts.dedup();
        let mut spans: Vec<_> = p.spans.iter().collect();
        spans.sort_by_key(|s| s.drawn.start);
        let mut spans = spans.into_iter().peekable();
        let mut over = vec![];
        let mut out = vec![];
        for cut in cuts.windows(2) {
            over.retain(|(end, _)| *end > cut[0]);
            while let Some(s) = spans.next_if(|s| s.drawn.start <= cut[0]) {
                over.push((s.drawn.end, self.style(&s.style)));
            }
            let style = (over.iter())
                .map(|(_, style)| *style)
                .reduce(|a, b| a.highlight(b));
            out.extend(style.map(|style| (cut[0]..cut[1], style)));
        }
        out
    }

    fn style(&self, style: &Style) -> HighlightStyle {
        let strong = Some(self.look.strong);
        match style {
            Style::Bold => HighlightStyle {
                font_weight: Some(FontWeight::BOLD),
                color: strong,
                ..Default::default()
            },
            Style::Em => HighlightStyle {
                font_style: Some(FontStyle::Italic),
                ..Default::default()
            },
            Style::Code => HighlightStyle {
                background_color: Some(alpha(self.look.strong, 0.07)),
                color: strong,
                ..Default::default()
            },
            Style::Struck => HighlightStyle {
                strikethrough: Some(StrikethroughStyle {
                    thickness: px(1.),
                    color: None,
                }),
                ..Default::default()
            },
            Style::Link(to) | Style::Picture(to) => {
                let ink = (self.link)(to);
                HighlightStyle {
                    color: Some(ink),
                    underline: Some(UnderlineStyle {
                        thickness: px(1.),
                        color: Some(alpha(ink, 0.45)),
                        wavy: false,
                    }),
                    ..Default::default()
                }
            }
        }
    }
}

/// How a block stands under those `above` it. `parted` is whether a blank
/// line outside any quote is between it and the last of them.
pub(super) fn stand(above: &[Block], b: &Block, parted: bool, look: &Look) -> Stand {
    let Some(before) = above.last() else {
        return Stand {
            title: b.kind == Kind::Heading(1) && b.quotes == 0,
            ..Stand::default()
        };
    };
    let in_list = |b: &Block| b.depth > 0 || matches!(b.kind, Kind::Item(_));
    let beside = above.iter().rev().find(|a| a.depth <= b.depth);
    // A list of numbers after one of marks is another list.
    let turns = match (beside.map(|a| &a.kind), &b.kind) {
        (Some(Kind::Item(a)), Kind::Item(b)) => a.number.is_some() != b.number.is_some(),
        _ => false,
    };
    let one_list = in_list(before) && in_list(b) && before.quotes == b.quotes;
    let within = b.depth > 0 || !turns;
    Stand {
        gap: match one_list && within {
            true => look.item_gap,
            false => look.gap,
        },
        joined: before.quotes > 0 && b.quotes > 0 && !parted,
        title: false,
    }
}

/// About how high a block will be, before it is laid out.
pub(super) fn guess(b: &Block, stand: Stand, look: &Look, width: f32) -> f32 {
    let lines = |p: &Piece, size: f32, width: f32| {
        let letters = (width / (size * 0.5)).max(1.);
        let breaks = match b.kind {
            Kind::Code(_) | Kind::Front => p.text.matches('\n').count(),
            _ => 0,
        };
        (p.text.len() as f32 / letters)
            .ceil()
            .max(1. + breaks as f32)
    };
    let first = |size: f32, width: f32| b.pieces.first().map_or(1., |p| lines(p, size, width));
    let high = match &b.kind {
        Kind::Heading(_) if stand.title => first(look.title.0, width) * look.title.1,
        Kind::Heading(level) => {
            let size = look.heads[usize::from(*level).clamp(1, 3) - 1];
            look.head_gap + first(size, width) * size * 1.4
        }
        Kind::Para | Kind::Item(_) => first(look.text, width) * look.line,
        Kind::Code(_) | Kind::Front => first(look.code, width) * look.code * 1.55 + 28.,
        Kind::Rule => look.gap * 2. + 1.,
        Kind::Table(rows) => {
            let mut cells = b.pieces.iter();
            let row = |n: &usize| {
                let width = (width / *n as f32 - 20.).max(1.);
                let most = (cells.by_ref().take(*n))
                    .map(|p| lines(p, look.code, width))
                    .fold(1., f32::max);
                most * look.code * 1.5 + 13.
            };
            rows.iter().map(row).sum()
        }
    };
    stand.gap + high
}
