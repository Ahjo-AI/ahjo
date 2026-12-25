//! The Markdown of the words chosen on a page.
//!
//! What a selection takes is the text itself, so a copy pasted elsewhere
//! reads as the page did: marks go with the words they style, whole when
//! the words are cut, and a line keeps what stands before its words once
//! the selection goes on past it. Within one text the lines are its words
//! alone, without the marks of the quote they stand in.

use super::map::{Block, Is, Kind, Piece, Span, Stretch, Style, quote_mark};
use std::ops::Range;

/// The Markdown of the letters drawn for `chosen`, bytes of `text`.
pub fn copied(text: &str, blocks: &[Block], chosen: &Range<usize>) -> Option<String> {
    let mut shown = blocks.iter().flat_map(|b| {
        let drawn = move |p: &'_ Piece| p.drawn(chosen);
        (b.pieces.iter().enumerate()).filter_map(move |(n, p)| Some((b, n, p, drawn(p)?)))
    });
    let Some(first) = shown.next() else {
        // A rule has no letters, and is chosen alone.
        let is_rule = |b: &&Block| b.kind == Kind::Rule && b.bytes == *chosen;
        let rule = blocks.iter().find(is_rule)?;
        return Some(text[rule.bytes.clone()].to_string());
    };
    let (b, _, p, drawn) = &first;
    let Some(last) = shown.last() else {
        let end = end(text, b, p, drawn);
        let start = start(text, b, p, drawn);
        let words = unquoted(text, b, p, start.0..end.0);
        return Some(format!("{}{words}{}", start.1, end.1));
    };

    // Across texts, a line taken from its first word is taken whole.
    let (b, _, p, drawn) = first;
    let (mut from, mut lead) = start(text, b, p, &drawn);
    match &b.kind {
        Kind::Table(_) => from = line_start(text, from),
        Kind::Code(_) if drawn.start > 0 => {
            let (before, fence) = fence(text, b);
            // Where the words of the line it starts on begin.
            let line = p.text[..drawn.start].rfind('\n').and_then(|n| p.own(n));
            let at = line.map_or(p.bytes.start, |own| own.end);
            lead = format!("{before}{fence}\n{}", &text[line_start(text, at)..at]);
        }
        _ if drawn.start == 0 => {
            from = b.bytes.start;
            lead.clear();
            if from > line_start(text, from) {
                lead = fence(text, b).0;
            }
        }
        _ if b.quotes > 0 => {
            let line = &text[line_start(text, from)..];
            lead.insert_str(0, &line[..quote_marks(line, b)]);
        }
        _ => {}
    }
    let (b, _, p, drawn) = last;
    let (mut to, mut tail) = end(text, b, p, &drawn);
    match &b.kind {
        Kind::Table(_) => to = to + text[to..].find('\n').unwrap_or(text.len() - to),
        Kind::Code(_) if drawn.end < p.text.len() => {
            let (before, fence) = fence(text, b);
            let mark = if fence.starts_with('~') { '~' } else { '`' };
            let marks = &fence[..fence.len() - fence.trim_start_matches(mark).len()];
            tail = format!("\n{before}{marks}");
        }
        _ if drawn.end == p.text.len() => {
            to = b.bytes.end;
            tail.clear();
        }
        _ => {}
    }
    let hidden: Vec<Range<usize>> = blocks.iter().flat_map(|b| b.left_out(text)).collect();
    let words = without(text, from..to.max(from), &hidden);
    Some(format!("{lead}{words}{tail}"))
}

/// The text's `bytes` but for the lines `hidden` from the page.
fn without(text: &str, bytes: Range<usize>, hidden: &[Range<usize>]) -> String {
    let mut words = String::new();
    let mut from = bytes.start;
    for r in hidden.iter().filter(|r| r.start < bytes.end) {
        words += &text[from..r.start.max(from)];
        from = r.end.clamp(from, bytes.end);
    }
    words + &text[from..bytes.end]
}

/// How much of `line` is the marks of the quotes `b` stands in.
fn quote_marks(line: &str, b: &Block) -> usize {
    (0..b.quotes).fold(0, |at, _| at + quote_mark(&line[at..]).unwrap_or(0))
}

/// The line that opens the code `b`: what stands before its fence, the marks
/// of the items it opens as space, and the fence.
fn fence<'a>(text: &'a str, b: &Block) -> (String, &'a str) {
    let start = line_start(text, b.bytes.start);
    let line = text[start..].lines().next().unwrap_or_default();
    let marks = quote_marks(line, b).max(b.bytes.start - start);
    let fence = line[marks..].trim_start();
    let before = line[..line.len() - fence.len()].chars();
    let kept = |c: char| if matches!(c, '>' | '\t') { c } else { ' ' };
    (before.map(kept).collect(), fence)
}

/// The text's `bytes` in `p`, each line break without what stands before
/// the next line's words.
fn unquoted(text: &str, b: &Block, p: &Piece, bytes: Range<usize>) -> String {
    let hidden = b.left_out(text);
    let mut words = String::new();
    let mut from = bytes.start;
    let within = |s: &&Stretch| {
        s.is == Is::Letter && s.bytes.start >= bytes.start && s.bytes.end <= bytes.end
    };
    for s in p.stretches.iter().filter(within) {
        if let Some(line) = text[s.bytes.clone()].find('\n') {
            words += &without(text, from..s.bytes.start + line + 1, &hidden);
            from = s.bytes.end;
        }
    }
    words + &without(text, from..bytes.end, &hidden)
}

fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |n| n + 1)
}

/// The spans over some of `drawn`, the outer first.
fn over<'a>(p: &'a Piece, drawn: &'a Range<usize>) -> impl DoubleEndedIterator<Item = &'a Span> {
    (p.spans.iter()).filter(|s| s.drawn.start < drawn.end && drawn.start < s.drawn.end)
}

/// Whether a link's words may be cut and still lead where it does.
fn is_cut(text: &str, s: &Span) -> bool {
    match s.style {
        Style::Link(_) => {
            let open = &text[s.whole.start..s.inside.start];
            open.is_empty() || open == "[" || open.ends_with('|')
        }
        _ => true,
    }
}

/// Where the copy of `drawn` starts in the text, and the marks to write
/// before it for the spans it starts inside of.
fn start(text: &str, b: &Block, p: &Piece, drawn: &Range<usize>) -> (usize, String) {
    let mut from = p.own(drawn.start).map_or(b.bytes.start, |own| own.start);
    let mut lead = String::new();
    for s in over(p, drawn) {
        if s.drawn.start >= drawn.start || !is_cut(text, s) {
            from = from.min(s.whole.start);
        } else {
            lead.push_str(&text[s.whole.start..s.inside.start]);
        }
    }
    (from, lead)
}

/// Where it ends, and the marks to write after it.
fn end(text: &str, b: &Block, p: &Piece, drawn: &Range<usize>) -> (usize, String) {
    let last = p.text.floor_char_boundary(drawn.end.saturating_sub(1));
    let mut to = p.own(last).map_or(b.bytes.end, |own| own.end);
    let mut tail = String::new();
    for s in over(p, drawn).rev() {
        if s.drawn.end <= drawn.end || !is_cut(text, s) {
            to = to.max(s.whole.end);
        } else {
            tail.push_str(&text[s.inside.end..s.whole.end]);
        }
    }
    (to, tail)
}
