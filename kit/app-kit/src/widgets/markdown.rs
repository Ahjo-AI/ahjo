//! Markdown drawn in the theme (CHROTE `Markdown.tsx`): headings,
//! paragraphs, lists with checkboxes, quotes, code, rules and tables, with
//! code, bold, emphasis and links inline. A link is handed to the caller,
//! which decides what it opens (a relative file, a work item, the web).
//! Files and Work both draw bodies with it.

use super::document::{self, Kind};
use super::select::Selectable;
use crate::theme::{FAMILY, Theme, alpha, size, ty};
use gpui::{
    AnyElement, App, Div, ElementId, FontStyle, FontWeight, HighlightStyle, InteractiveText,
    SharedString, StyledText, Window, div, prelude::*, px,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Heading(u8, String),
    Paragraph(String),
    /// Items with their depth, their marker (`None` bullet, `Some(n)`
    /// numbered) and their checkbox if any.
    List(Vec<Item>),
    Quote(String),
    /// Fenced code and the language its fence names, if any.
    Code(String, Option<String>),
    /// YAML front matter: its fields as written.
    FrontMatter(Vec<(String, String)>),
    Rule,
    Table(Vec<Vec<String>>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub depth: usize,
    pub number: Option<u32>,
    pub checked: Option<bool>,
    pub text: String,
}

fn heading(line: &str) -> Option<(u8, String)> {
    let hashes = line.chars().take_while(|c| *c == '#').count();
    let rest = &line[hashes..];
    ((1..=6).contains(&hashes) && (rest.is_empty() || rest.starts_with(' '))).then(|| {
        (
            hashes as u8,
            rest.trim().trim_end_matches('#').trim().to_string(),
        )
    })
}

fn list_item(line: &str) -> Option<Item> {
    let indent = line.len() - line.trim_start().len();
    let t = line.trim_start();
    let (number, rest) = if let Some(r) = t
        .strip_prefix("- ")
        .or_else(|| t.strip_prefix("* "))
        .or_else(|| t.strip_prefix("+ "))
    {
        (None, r)
    } else {
        let digits: String = t.chars().take_while(|c| c.is_ascii_digit()).collect();
        let r = t[digits.len()..]
            .strip_prefix(". ")
            .or_else(|| t[digits.len()..].strip_prefix(") "))?;
        if digits.is_empty() {
            return None;
        }
        (digits.parse().ok(), r)
    };
    let (checked, text) = if let Some(r) = rest.strip_prefix("[ ] ") {
        (Some(false), r)
    } else if let Some(r) = rest
        .strip_prefix("[x] ")
        .or_else(|| rest.strip_prefix("[X] "))
    {
        (Some(true), r)
    } else {
        (None, rest)
    };
    Some(Item {
        depth: indent / 2,
        number,
        checked,
        text: text.trim().to_string(),
    })
}

fn rule(line: &str) -> bool {
    let t: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    t.len() >= 3
        && (t.chars().all(|c| c == '-')
            || t.chars().all(|c| c == '*')
            || t.chars().all(|c| c == '_'))
}

fn table_row(line: &str) -> Option<Vec<String>> {
    let t = line.trim();
    (t.starts_with('|') && t.ends_with('|') && t.len() > 1).then(|| {
        t[1..t.len() - 1]
            .split('|')
            .map(|c| c.trim().to_string())
            .collect()
    })
}

fn divider_row(cells: &[String]) -> bool {
    cells
        .iter()
        .all(|c| !c.is_empty() && c.chars().all(|ch| matches!(ch, '-' | ':' | ' ')))
}

/// `===` under a line makes it a first heading, `---` a second.
fn underline(t: &str) -> Option<u8> {
    let level = match t.chars().next()? {
        '=' => 1,
        '-' => 2,
        _ => return None,
    };
    (t.len() >= 2 && t.chars().all(|c| c == t.chars().next().unwrap_or(' '))).then_some(level)
}

pub fn parse(text: &str) -> Vec<Block> {
    parse_lines(text).into_iter().map(|(b, _)| b).collect()
}

/// [`parse`] for what is written in a comment field: a line broken there
/// stays broken, where a document's lines run on as one paragraph.
pub fn parse_comment(text: &str) -> Vec<Block> {
    blocks(text, "\n").into_iter().map(|(b, _)| b).collect()
}

/// YAML front matter at the very start (`---` lines around `key: value`
/// lines): its fields as written, and the line after it. A value that
/// goes on in indented or listed lines keeps them, joined.
fn front_matter(lines: &[&str]) -> Option<(Vec<(String, String)>, usize)> {
    if lines.first()?.trim_end() != "---" {
        return None;
    }
    let end = lines[1..]
        .iter()
        .position(|l| matches!(l.trim_end(), "---" | "..."))?
        + 1;
    let mut fields: Vec<(String, String)> = vec![];
    for line in &lines[1..end] {
        let more = line.starts_with([' ', '\t']) || line.trim_start().starts_with("- ");
        match line.split_once(':') {
            Some((key, value)) if !more && !key.trim().is_empty() => {
                fields.push((key.trim().to_string(), unquote(value.trim())));
            }
            _ if line.trim().is_empty() => {}
            _ => {
                let (_, value) = fields.last_mut()?;
                if !value.is_empty() {
                    value.push_str(if more { ", " } else { " " });
                }
                value.push_str(line.trim().trim_start_matches("- "));
            }
        }
    }
    Some((fields, end + 1))
}

/// A YAML scalar without the quotes around it; a list written in
/// brackets, its items.
fn unquote(v: &str) -> String {
    if let Some(inner) = v.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
        return inner.trim().to_string();
    }
    for q in ['"', '\''] {
        if v.len() >= 2 && v.starts_with(q) && v.ends_with(q) {
            return v[1..v.len() - 1].to_string();
        }
    }
    v.to_string()
}

/// The blocks, each with the lines (0-based) of the text it came from.
pub fn parse_lines(text: &str) -> Vec<(Block, Range<usize>)> {
    blocks(text, " ")
}

/// [`parse_lines`], with `between` where a paragraph, a quote or a list's
/// item goes on in the next line.
fn blocks(text: &str, between: &str) -> Vec<(Block, Range<usize>)> {
    let mut out = vec![];
    let mut para: Vec<&str> = vec![];
    let mut para_at = 0;
    let lines: Vec<&str> = text.lines().collect();
    let flush = |para: &mut Vec<&str>, at: usize, out: &mut Vec<(Block, Range<usize>)>| {
        if !para.is_empty() {
            out.push((Block::Paragraph(para.join(between)), at..at + para.len()));
            para.clear();
        }
    };
    // Where code is, a page's reader says; by the line each begins on.
    let mut codes: HashMap<_, _> = (document::codes(text.trim_end()).into_iter())
        .map(|(at, blocks)| (at.start, (at, blocks)))
        .collect();
    let mut i = 0;
    if let Some((fields, end)) = front_matter(&lines) {
        out.push((Block::FrontMatter(fields), 0..end));
        i = end;
    }
    while i < lines.len() {
        let line = lines[i];
        let t = line.trim();
        let from = i;
        if let Some((at, blocks)) = codes.remove(&i) {
            flush(&mut para, para_at, &mut out);
            let mut items = vec![];
            for b in blocks {
                match b.kind {
                    // An item the code's first line opens has no words.
                    Kind::Item(item) => items.push(Item {
                        depth: b.depth,
                        number: (item.number)
                            .and_then(|n| n.trim_end_matches(['.', ')']).parse().ok()),
                        checked: None,
                        text: String::new(),
                    }),
                    Kind::Code(lang) => {
                        if !items.is_empty() {
                            out.push((Block::List(std::mem::take(&mut items)), from..from + 1));
                        }
                        let code = b.pieces.into_iter().map(|p| p.text).collect();
                        out.push((Block::Code(code, lang), at.clone()));
                    }
                    _ => {}
                }
            }
            i = at.end - 1;
        } else if t.is_empty() {
            flush(&mut para, para_at, &mut out);
        } else if para.is_empty()
            && list_item(line).is_none()
            && let Some(level) = lines.get(i + 1).and_then(|n| underline(n.trim()))
        {
            // A setext heading: the line underlined with `===` or `---`.
            i += 1;
            out.push((Block::Heading(level, t.to_string()), from..i + 1));
        } else if let Some((level, h)) = heading(t) {
            flush(&mut para, para_at, &mut out);
            out.push((Block::Heading(level, h), from..i + 1));
        } else if rule(t) && para.is_empty() {
            out.push((Block::Rule, from..i + 1));
        } else if let Some(q) = t.strip_prefix('>') {
            flush(&mut para, para_at, &mut out);
            let mut quote = vec![q.trim()];
            while i + 1 < lines.len()
                && !codes.contains_key(&(i + 1))
                && lines[i + 1].trim().starts_with('>')
            {
                i += 1;
                quote.push(lines[i].trim()[1..].trim());
            }
            out.push((Block::Quote(quote.join(between)), from..i + 1));
        } else if let Some(item) = list_item(line) {
            flush(&mut para, para_at, &mut out);
            let mut items = vec![item];
            while i + 1 < lines.len() && !codes.contains_key(&(i + 1)) {
                let next = lines[i + 1];
                if let Some(it) = list_item(next) {
                    items.push(it);
                } else if !next.trim().is_empty()
                    && next.starts_with(' ')
                    && let Some(last) = items.last_mut()
                {
                    last.text.push_str(between);
                    last.text.push_str(next.trim());
                } else {
                    break;
                }
                i += 1;
            }
            out.push((Block::List(items), from..i + 1));
        } else if let Some(row) = table_row(t) {
            flush(&mut para, para_at, &mut out);
            let mut rows = vec![row];
            while i + 1 < lines.len()
                && let Some(r) = table_row(lines[i + 1])
            {
                if !divider_row(&r) {
                    rows.push(r);
                }
                i += 1;
            }
            out.push((Block::Table(rows), from..i + 1));
        } else {
            if para.is_empty() {
                para_at = i;
            }
            para.push(t);
        }
        i += 1;
    }
    flush(&mut para, para_at, &mut out);
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Span {
    Code,
    Bold,
    Em,
    /// A link: the index into the links found.
    Link(usize),
}

/// Inline text without its marks, the styled ranges, and each link's target.
pub struct Runs {
    pub text: String,
    pub spans: Vec<(Range<usize>, Span)>,
    pub links: Vec<String>,
}

pub fn inline(src: &str, refs: bool) -> Runs {
    let mut text = String::new();
    let mut spans = vec![];
    let mut links = vec![];
    let b = src.as_bytes();
    let mut i = 0;
    while i < src.len() {
        let rest = &src[i..];
        if rest.starts_with('`')
            && let Some(end) = rest[1..].find('`')
        {
            let s = text.len();
            text.push_str(&rest[1..1 + end]);
            spans.push((s..text.len(), Span::Code));
            i += end + 2;
            continue;
        }
        if (rest.starts_with("**") || rest.starts_with("__"))
            && let Some(end) = rest[2..].find(&rest[..2])
            && end > 0
        {
            let s = text.len();
            text.push_str(&rest[2..2 + end]);
            spans.push((s..text.len(), Span::Bold));
            i += end + 4;
            continue;
        }
        if (rest.starts_with('*') || rest.starts_with('_'))
            && rest.len() > 2
            && !rest[1..].starts_with(' ')
            && (i == 0 || !b[i - 1].is_ascii_alphanumeric())
            && let Some(end) = rest[1..].find(&rest[..1])
            && end > 0
        {
            let s = text.len();
            text.push_str(&rest[1..1 + end]);
            spans.push((s..text.len(), Span::Em));
            i += end + 2;
            continue;
        }
        // A picture inside text reads as a link to it, by its words.
        if rest.starts_with("![")
            && rest[1..]
                .find("](")
                .is_some_and(|c| rest[1 + c..].contains(')'))
        {
            i += 1;
            continue;
        }
        if rest.starts_with('[')
            && let Some(close) = rest.find("](")
            && let Some(end) = rest[close..].find(')')
        {
            let s = text.len();
            text.push_str(&rest[1..close]);
            spans.push((s..text.len(), Span::Link(links.len())));
            links.push(rest[close + 2..close + end].to_string());
            i += close + end + 1;
            continue;
        }
        if let Some(end) = url_len(rest) {
            let url = &rest[..end];
            let s = text.len();
            text.push_str(url);
            spans.push((s..text.len(), Span::Link(links.len())));
            links.push(url.to_string());
            i += url.len();
            continue;
        }
        if refs && rest.starts_with('#') && (i == 0 || !b[i - 1].is_ascii_alphanumeric()) {
            let digits: String = rest[1..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if !digits.is_empty() {
                let s = text.len();
                text.push('#');
                text.push_str(&digits);
                spans.push((s..text.len(), Span::Link(links.len())));
                links.push(format!("#{digits}"));
                i += digits.len() + 1;
                continue;
            }
        }
        let c = rest.chars().next().unwrap_or(' ');
        text.push(c);
        i += c.len_utf8();
    }
    Runs { text, spans, links }
}

/// How long the web address `rest` starts with is, if it starts with one:
/// to the first space, `)` or `>`, less a sentence's last `.` or `,`.
fn url_len(rest: &str) -> Option<usize> {
    let scheme = ["https://", "http://"]
        .into_iter()
        .find(|s| rest.starts_with(s))?;
    let end = rest
        .find(|c: char| c.is_whitespace() || c == ')' || c == '>')
        .unwrap_or(rest.len());
    let n = rest[..end].trim_end_matches(['.', ',']).len();
    (n > scheme.len()).then_some(n)
}

/// The web addresses in plain `text`, where they are.
pub fn urls(text: &str) -> Vec<Range<usize>> {
    let mut found = vec![];
    let mut i = 0;
    while let Some(at) = text[i..].find("http").map(|at| i + at) {
        match url_len(&text[at..]) {
            Some(n) => {
                found.push(at..at + n);
                i = at + n;
            }
            None => i = at + "http".len(),
        }
    }
    found
}

/// What a link click is given: the link's target as written.
pub type OnLink = Rc<dyn Fn(&str, &mut Window, &mut App)>;

/// How the text is drawn, whether `#123` counts as a link, and where its
/// texts are kept to be selected across (`select::track` on the area the
/// column scrolls in takes the mouse).
pub struct Look<'a> {
    pub t: &'a Theme,
    pub refs: bool,
    pub on_link: Option<OnLink>,
    pub select: Option<Rc<RefCell<Selectable>>>,
}

/// Separators between texts when copied: blocks a blank line apart, list
/// items and table rows a line apart, cells a tab apart.
const BLOCK: &str = "\n\n";
const LINE: &str = "\n";
const CELL: &str = "\t";

/// `text` drawn with `highlights`, selectable after `sep` when the look
/// keeps a selection.
fn text(
    look: &Look,
    text: String,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    mono: Vec<Range<usize>>,
    sep: &'static str,
) -> StyledText {
    let styled = match &look.select {
        Some(s) => s.borrow_mut().text(text, highlights, sep, look.t.selection),
        None => StyledText::new(SharedString::from(text)).with_highlights(highlights),
    };
    styled.with_font_family_overrides(mono.into_iter().map(|r| (r, SharedString::from(FAMILY))))
}

fn styled(
    look: &Look,
    id: ElementId,
    src: &str,
    base: HighlightStyle,
    sep: &'static str,
) -> AnyElement {
    let t = look.t;
    let Runs { text, spans, links } = inline(src, look.refs);
    let mut highlights = vec![];
    let mut clickable = vec![];
    let mut mono = vec![];
    for (r, s) in spans {
        let style = match s {
            Span::Code => {
                mono.push(r.clone());
                HighlightStyle {
                    background_color: Some(alpha(t.text, 0.08)),
                    color: Some(t.text),
                    ..Default::default()
                }
            }
            Span::Bold => HighlightStyle {
                font_weight: Some(FontWeight::BOLD),
                ..Default::default()
            },
            Span::Em => HighlightStyle {
                font_style: Some(FontStyle::Italic),
                ..Default::default()
            },
            Span::Link(_) => {
                clickable.push(r.clone());
                HighlightStyle {
                    color: Some(t.accent),
                    underline: Some(gpui::UnderlineStyle {
                        color: Some(alpha(t.accent, 0.5)),
                        thickness: px(1.),
                        wavy: false,
                    }),
                    ..Default::default()
                }
            }
        };
        highlights.push((r, style));
    }
    let highlights = merge(base, text.len(), highlights);
    let st = self::text(look, text, highlights, mono, sep);
    match &look.on_link {
        Some(on) if !links.is_empty() => {
            let on = on.clone();
            let select = look.select.clone();
            InteractiveText::new(id, st)
                .on_click(clickable, move |i, window, cx| {
                    // A drag that selected words is not a click on a link.
                    if select
                        .as_ref()
                        .is_some_and(|s| !s.borrow().selection.is_empty())
                    {
                        return;
                    }
                    if let Some(l) = links.get(i) {
                        on(l, window, cx)
                    }
                })
                .into_any_element()
        }
        _ => st.into_any_element(),
    }
}

/// Highlights must not overlap: the base style is laid under the whole text
/// and split around the others, which take it on.
pub fn merge(
    base: HighlightStyle,
    len: usize,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
) -> Vec<(Range<usize>, HighlightStyle)> {
    if base == HighlightStyle::default() || len == 0 {
        return highlights;
    }
    let mut out = vec![];
    let mut at = 0;
    for (r, s) in highlights {
        if r.start > at {
            out.push((at..r.start, base));
        }
        out.push((r.clone(), base.highlight(s)));
        at = r.end;
    }
    if at < len {
        out.push((at..len, base));
    }
    out
}

/// The document as elements, one column.
pub fn render(look: &Look, id: &str, blocks: &[Block]) -> Div {
    render_marked(look, id, blocks, &[])
}

/// What changed in each block since the last commit, by the lines it came
/// from (`parse_lines`): new where any of its lines is, else gone where
/// lines were taken out inside it or just before it.
pub fn block_marks(
    ranges: &[Range<usize>],
    marks: &[(usize, super::code::Mark)],
) -> Vec<Option<super::code::Mark>> {
    use super::code::Mark;
    ranges
        .iter()
        .map(|r| {
            let here = marks.iter().filter(|(line, _)| r.contains(line));
            let mut kinds = here.map(|(_, m)| *m);
            if kinds.clone().any(|m| m == Mark::New) {
                Some(Mark::New)
            } else {
                kinds.next()
            }
        })
        .collect()
}

/// A paragraph that is one picture, `![words](where)`: its words and
/// where it is.
pub fn lone_picture(p: &str) -> Option<(String, String)> {
    let inner = p.trim().strip_prefix("![")?.strip_suffix(')')?;
    let (alt, src) = inner.split_once("](")?;
    let src = src.split_whitespace().next().unwrap_or("");
    (!src.is_empty() && !alt.contains(']')).then(|| (alt.to_string(), src.to_string()))
}

/// What draws a paragraph that is one picture, given its words and where
/// it is; `None` leaves it a link to the picture.
pub type Picture<'a> = &'a dyn Fn(&str, &str) -> Option<AnyElement>;

/// [`render`], each block with a bar in the margin to its left in the
/// colour of its mark, when it has one.
pub fn render_marked(
    look: &Look,
    id: &str,
    blocks: &[Block],
    marks: &[Option<super::code::Mark>],
) -> Div {
    render_pictured(look, id, blocks, marks, None)
}

/// [`render_marked`], a paragraph that is one picture drawn by `picture`.
pub fn render_pictured(
    look: &Look,
    id: &str,
    blocks: &[Block],
    marks: &[Option<super::code::Mark>],
    picture: Option<Picture>,
) -> Div {
    if let Some(s) = &look.select {
        s.borrow_mut().begin();
    }
    column(look, id, blocks, marks, picture)
}

/// One of several columns selected and copied as one text: the caller
/// begins the look's [`Selectable`] once, then draws them in order, with
/// anything of its own between them.
pub fn render_part(look: &Look, id: &str, blocks: &[Block]) -> Div {
    column(look, id, blocks, &[], None)
}

fn column(
    look: &Look,
    id: &str,
    blocks: &[Block],
    marks: &[Option<super::code::Mark>],
    picture: Option<Picture>,
) -> Div {
    let t = look.t;
    let mut col = div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .font_family(t.ty.reading)
        .text_size(px(t.ty.read))
        .text_color(t.text);
    for (n, b) in blocks.iter().enumerate() {
        let eid = ElementId::Name(format!("{id}-{n}").into());
        let mark = marks.get(n).copied().flatten();
        let block = match b {
            Block::Heading(level, h) => {
                let sz = match level {
                    1 => ty::PAGE,
                    2 => ty::PAGE - 4.,
                    3 => t.ty.read + 1.,
                    _ => t.ty.read,
                };
                div()
                    .pt(px(if *level <= 2 { 8. } else { 4. }))
                    .text_size(px(sz))
                    .font_weight(FontWeight::BOLD)
                    .when(*level <= 2, |d| {
                        d.font_family(t.ty.display).font_weight(t.ty.display_weight)
                    })
                    .when(*level <= 2, |d| {
                        d.pb(px(4.)).border_b_1().border_color(t.divider)
                    })
                    .child(styled(look, eid, h, HighlightStyle::default(), BLOCK))
            }
            Block::Paragraph(p) => match picture
                .zip(lone_picture(p))
                .and_then(|(draw, (alt, src))| draw(&alt, &src))
            {
                Some(drawn) => div().child(drawn),
                None => div()
                    .line_height(px(t.ty.read * ty::READ_LEADING))
                    .child(styled(look, eid, p, HighlightStyle::default(), BLOCK)),
            },
            Block::Quote(q) => div()
                .pl(px(12.))
                .border_l_2()
                .border_color(t.divider)
                .text_color(t.text2)
                .child(styled(look, eid, q, HighlightStyle::default(), BLOCK)),
            Block::Code(c, lang) => {
                let c = c.replace('\t', "    ");
                let colours = lang
                    .as_deref()
                    .and_then(super::syntax::fence)
                    .filter(|_| c.len() <= super::syntax::MAX_BYTES)
                    .map(|l| {
                        super::syntax::highlight(l, &c)
                            .into_iter()
                            .map(|(r, token)| {
                                let style = HighlightStyle {
                                    color: Some(super::syntax::colour(t, token)),
                                    ..Default::default()
                                };
                                (r, style)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                // Long lines wrap inside the block: nothing runs past its
                // edge, where it could not be read.
                div()
                    .p(px(CODE_PAD))
                    .bg(t.surface)
                    .rounded(px(size::RADIUS))
                    .font_family(FAMILY)
                    .text_size(px(size::SMALL + 1.))
                    .child(text(look, c, colours, vec![], BLOCK))
            }
            Block::FrontMatter(fields) => {
                // A small table of what the file says of itself, quiet
                // beside the document it heads.
                let mut table = div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .pb(px(CODE_PAD))
                    .border_b_1()
                    .border_color(t.divider)
                    .text_size(px(size::SMALL + 1.));
                for (k, (key, value)) in fields.iter().enumerate() {
                    table = table.child(
                        div()
                            .flex()
                            .gap(px(size::HEAD_GAP))
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(FIELD_COL))
                                    .overflow_hidden()
                                    .text_color(t.dim)
                                    .child(key.clone()),
                            )
                            .child(div().flex_1().min_w_0().text_color(t.text2).child(text(
                                look,
                                value.clone(),
                                vec![],
                                vec![],
                                if k == 0 { BLOCK } else { LINE },
                            ))),
                    );
                }
                table
            }
            Block::Rule => div().h(px(1.)).bg(t.divider),
            Block::List(items) => {
                let mut list = div().flex().flex_col().gap(px(4.));
                for (k, it) in items.iter().enumerate() {
                    let marker = match (it.checked, it.number) {
                        (Some(true), _) => "☑".to_string(),
                        (Some(false), _) => "☐".to_string(),
                        (None, Some(n)) => format!("{n}."),
                        (None, None) => "•".to_string(),
                    };
                    let done = it.checked == Some(true);
                    let base = if done {
                        HighlightStyle {
                            color: Some(t.dim),
                            ..Default::default()
                        }
                    } else {
                        HighlightStyle::default()
                    };
                    list = list.child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .pl(px(it.depth as f32 * 18.))
                            .child(
                                div()
                                    .flex_none()
                                    .min_w(px(16.))
                                    .text_color(if done { t.done } else { t.text2 })
                                    .child(marker),
                            )
                            .child(div().flex_1().min_w_0().child(styled(
                                look,
                                ElementId::Name(format!("{id}-{n}-{k}").into()),
                                &it.text,
                                base,
                                if k == 0 { BLOCK } else { LINE },
                            ))),
                    );
                }
                list
            }
            Block::Table(rows) => {
                let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
                let mut table = div()
                    .flex()
                    .flex_col()
                    .border_1()
                    .border_color(t.divider)
                    .rounded(px(size::RADIUS));
                for (r, row) in rows.iter().enumerate() {
                    let mut line = div()
                        .flex()
                        .when(r > 0, |d| d.border_t_1().border_color(t.divider))
                        .when(r == 0, |d| {
                            d.bg(t.surface).font_weight(FontWeight::SEMIBOLD)
                        });
                    for c in 0..cols {
                        let cell = row.get(c).cloned().unwrap_or_default();
                        line = line.child(div().flex_1().min_w_0().px(px(8.)).py(px(4.)).child(
                            styled(
                                look,
                                ElementId::Name(format!("{id}-{n}-{r}-{c}").into()),
                                &cell,
                                HighlightStyle::default(),
                                match (r, c) {
                                    (0, 0) => BLOCK,
                                    (_, 0) => LINE,
                                    _ => CELL,
                                },
                            ),
                        ));
                    }
                    table = table.child(line);
                }
                table
            }
        };
        col = col.child(match mark {
            Some(m) => div()
                .relative()
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(-MARK_GAP))
                        .w(px(MARK_W))
                        .rounded(px(MARK_W / 2.))
                        .bg(m.colour(t)),
                )
                .child(block),
            None => block,
        });
    }
    col
}

/// Fenced code's padding, and the room a front matter field's name has.
const CODE_PAD: f32 = 10.;
const FIELD_COL: f32 = 120.;
/// A changed block's bar: its width and how far left of the text it
/// stands.
const MARK_W: f32 = 3.;
const MARK_GAP: f32 = 14.;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_broken_in_a_comment_stays_broken_and_a_documents_runs_on() {
        let text = "It is\n  the driver.\n\n> was\n> it\n\n- one\n  more\n- two";
        let said = |blocks: Vec<Block>| -> Vec<String> {
            let texts = blocks.into_iter().flat_map(|block| match block {
                Block::Paragraph(words) | Block::Quote(words) => vec![words],
                Block::List(items) => items.into_iter().map(|i| i.text).collect(),
                other => panic!("{other:?}"),
            });
            texts.collect()
        };
        assert_eq!(
            said(parse_comment(text)),
            ["It is\nthe driver.", "was\nit", "one\nmore", "two"]
        );
        assert_eq!(
            said(parse(text)),
            ["It is the driver.", "was it", "one more", "two"]
        );
    }

    #[test]
    fn blocks() {
        let doc = "# Title\n\nSome *text*\nwraps.\n\n- [ ] todo\n- [x] done\n  more\n1. one\n\n```\ncode\n```\n> quote\n\n---\n| a | b |\n|---|---|\n| 1 | 2 |\n";
        let b = parse(doc);
        assert_eq!(b[0], Block::Heading(1, "Title".into()));
        assert_eq!(b[1], Block::Paragraph("Some *text* wraps.".into()));
        let Block::List(items) = &b[2] else {
            panic!("{:?}", b[2])
        };
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].checked, Some(false));
        assert_eq!(items[1].text, "done more");
        assert_eq!(items[2].number, Some(1));
        assert_eq!(b[3], Block::Code("code".into(), None));
        assert_eq!(b[4], Block::Quote("quote".into()));
        assert_eq!(b[5], Block::Rule);
        assert_eq!(
            b[6],
            Block::Table(vec![
                vec!["a".into(), "b".into()],
                vec!["1".into(), "2".into()]
            ])
        );
    }

    #[test]
    fn a_selection_across_the_blocks_copies_their_words_as_laid_out() {
        use crate::text::text_select::Spot;
        let doc = "# Title\n\nSome **bold** [link](x.md).\n\n- one\n- two\n\n```\nlet a = 1;\n\tb\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n";
        let t = Theme::default();
        let select = Rc::new(RefCell::new(Selectable::default()));
        let look = Look {
            t: &t,
            refs: false,
            on_link: None,
            select: Some(select.clone()),
        };
        let _ = render(&look, "doc", &parse(doc));
        let mut s = select.borrow_mut();
        s.selection.press(Spot { text: 0, at: 2 });
        s.selection.drag(Spot {
            text: usize::MAX,
            at: 0,
        });
        assert_eq!(
            s.copied().as_deref(),
            Some("tle\n\nSome bold link.\n\none\ntwo\n\nlet a = 1;\n    b\n\na\tb\n1\t2")
        );
    }

    #[test]
    fn front_matter_reads_as_fields_and_blocks_know_their_lines() {
        let doc = "---\nkind: [plan]\ntitle: \"Files: read\"\ntags:\n  - a\n  - b\n---\n\n# Plan\n\nOne\ntwo.\n\n```rust\nfn x() {}\n```\n";
        let b = parse_lines(doc);
        assert_eq!(
            b[0],
            (
                Block::FrontMatter(vec![
                    ("kind".into(), "plan".into()),
                    ("title".into(), "Files: read".into()),
                    ("tags".into(), "a, b".into()),
                ]),
                0..7
            )
        );
        assert_eq!(b[1], (Block::Heading(1, "Plan".into()), 8..9));
        assert_eq!(b[2], (Block::Paragraph("One two.".into()), 10..12));
        assert_eq!(
            b[3],
            (Block::Code("fn x() {}".into(), Some("rust".into())), 13..16)
        );
        // A rule at the top with no closing one is not front matter.
        assert_eq!(parse("---\nplain")[0], Block::Rule);
    }

    #[test]
    fn a_block_is_marked_by_the_lines_it_came_from() {
        use super::super::code::Mark;
        let ranges = [0..2, 2..5, 5..6, 6..9];
        let marks = [
            (1, Mark::Gone),
            (3, Mark::New),
            (4, Mark::Gone),
            (7, Mark::Gone),
        ];
        assert_eq!(
            block_marks(&ranges, &marks),
            vec![Some(Mark::Gone), Some(Mark::New), None, Some(Mark::Gone)]
        );
    }

    #[test]
    fn code_is_where_a_page_has_it() {
        let pages: &[(&str, usize)] = include!("../../../document/src/test_pages.rs");
        for &(text, links) in pages {
            let mut words = String::new();
            for b in parse(text) {
                match b {
                    Block::Heading(_, t) | Block::Paragraph(t) | Block::Quote(t) => words += &t,
                    Block::List(items) => words.extend(items.into_iter().map(|i| i.text)),
                    _ => {}
                }
            }
            assert_eq!(words.matches("[[knots]]").count(), links, "{text:?}");
            assert!(!words.contains("[[x]]"), "{text:?}");
        }
    }

    #[test]
    fn code_in_a_list_stands_under_its_item() {
        let item = |depth, number, text: &str| Item {
            depth,
            number,
            checked: None,
            text: text.into(),
        };
        let code = |text: &str, lang: Option<&str>| Block::Code(text.into(), lang.map(Into::into));
        let text = "- a\n  ```\n    b\n  ```\n2. - ```sh\n     c\n     ```\n- d";
        assert_eq!(
            parse_lines(text),
            [
                (Block::List(vec![item(0, None, "a")]), 0..1),
                (code("  b", None), 1..4),
                (
                    Block::List(vec![item(0, Some(2), ""), item(1, None, "")]),
                    4..5
                ),
                (code("c", Some("sh")), 4..7),
                (Block::List(vec![item(0, None, "d")]), 7..8),
            ]
        );
    }

    #[test]
    fn underlined_lines_are_headings() {
        let b = parse("Plan\n====\n\nSteps\n---\n- a\n");
        assert_eq!(b[0], Block::Heading(1, "Plan".into()));
        assert_eq!(b[1], Block::Heading(2, "Steps".into()));
        assert!(matches!(b[2], Block::List(_)));
    }

    #[test]
    fn a_picture_is_its_words_linked_or_drawn_alone() {
        let r = inline("See ![the map](a/map.png) here", false);
        assert_eq!(r.text, "See the map here", "no stray !");
        assert_eq!(r.links, ["a/map.png"]);
        assert_eq!(
            lone_picture(" ![map](assets/map.png) "),
            Some(("map".into(), "assets/map.png".into()))
        );
        assert_eq!(
            lone_picture("![map](map.png \"Title\")"),
            Some(("map".into(), "map.png".into()))
        );
        assert_eq!(lone_picture("Text ![map](map.png)"), None);
        assert_eq!(inline("Wow!", false).text, "Wow!");
    }

    #[test]
    fn inline_marks_and_links() {
        let Runs { text, spans, links } = inline(
            "Run `bd` on **this** and [docs](../a.md), see #12 or https://x.y/z.",
            true,
        );
        assert_eq!(text, "Run bd on this and docs, see #12 or https://x.y/z.");
        assert_eq!(spans[0], (4..6, Span::Code));
        assert_eq!(spans[1], (10..14, Span::Bold));
        assert_eq!(links, ["../a.md", "#12", "https://x.y/z"]);
        let none = inline("issue#12 and snake_case_name", true).links;
        assert!(none.is_empty());
    }

    #[test]
    fn plain_text_finds_its_web_addresses() {
        let text = "See https://x.y/z, (http://a.b/c) and https:// alone; httpd";
        let found: Vec<&str> = urls(text).into_iter().map(|r| &text[r]).collect();
        assert_eq!(found, ["https://x.y/z", "http://a.b/c"]);
    }

    #[test]
    fn a_base_style_is_split_around_marks() {
        let bold = HighlightStyle {
            font_weight: Some(FontWeight::BOLD),
            ..Default::default()
        };
        let base = HighlightStyle {
            fade_out: Some(0.5),
            ..Default::default()
        };
        let m = merge(base, 10, vec![(2..4, bold)]);
        let ranges: Vec<_> = m.iter().map(|(r, _)| r.clone()).collect();
        assert_eq!(ranges, [0..2, 2..4, 4..10]);
    }

    #[test]
    fn a_paragraph_starting_with_code_keeps_its_prose_plain() {
        let base = HighlightStyle {
            fade_out: Some(0.5),
            ..Default::default()
        };
        let Runs { text, spans, .. } = inline("`ahjo` copies both binaries.", false);
        assert_eq!(spans, [(0..4, Span::Code)]);
        let code = HighlightStyle {
            background_color: Some(gpui::black()),
            ..Default::default()
        };
        let m = merge(base, text.len(), vec![(0..4, code)]);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].1.background_color, code.background_color);
        assert_eq!(m[1], (4..text.len(), base));
        // Without a base the code run alone is styled, nothing is made up.
        let plain = merge(HighlightStyle::default(), text.len(), vec![(0..4, code)]);
        assert_eq!(plain, [(0..4, code)]);
    }
}
