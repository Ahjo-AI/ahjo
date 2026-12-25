//! A document's Markdown read into the blocks and pieces that are drawn,
//! each drawn letter with the bytes it stands for.
//!
//! A piece is one text on the page: a heading, a paragraph, an item's
//! words, a table's cell. Its letters come in stretches ([`Is`]): letters
//! that are the text's own, a letter standing for more bytes than its own
//! (an escape owns its backslash, a space the whole line break), a unit
//! whose words say something else (`[[slug]]` drawn as its page's title),
//! and words written in that the text does not hold. A piece without
//! letters still has the byte where one would be typed.
//!
//! Reading takes time in step with the text's length, however its marks
//! are left open.

use super::inline;
use super::words::TAB;
use std::ops::Range;

/// How a page has its text read.
#[derive(Default)]
pub struct Reading<'a> {
    /// Bytes left out, such as front matter. A line any of them touches is
    /// left out whole.
    pub hidden: Vec<Range<usize>>,
    /// A line broken in the text stays broken, as in a comment.
    pub keeps_breaks: bool,
    /// `#123` is a link.
    pub refs: bool,
    /// `[[target]]` is a link, drawn by the name this gives its target, or
    /// by the target's last part.
    pub names: Option<Names<'a>>,
    /// The links the page lays over a piece's words: where, and what they
    /// lead to. The words keep their bytes.
    pub lays: Option<Lays<'a>>,
    /// Where the caret stands in a text being typed in. A blank line there
    /// is a paragraph with nothing in it yet, and in the words around it
    /// each space is drawn, one beside another and one at the end too.
    pub caret: Option<usize>,
}

impl Reading<'_> {
    /// Whether the caret stands in the text's `bytes`, their end included.
    pub(super) fn holds_caret(&self, bytes: Range<usize>) -> bool {
        (self.caret).is_some_and(|at| bytes.start <= at && at <= bytes.end)
    }
}

pub type Names<'a> = &'a dyn Fn(&str) -> Option<String>;
pub type Lays<'a> = &'a dyn Fn(&str) -> Vec<(Range<usize>, String)>;

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Heading(u8),
    Para,
    Item(Item),
    /// Fenced code and the language its fence names.
    Code(Option<String>),
    /// How many cells each row has. The cells are the block's pieces.
    Table(Vec<usize>),
    Rule,
    /// Front matter nobody hid, its lines as written.
    Front,
}

/// What stands before a list item's words.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// Its number as written, `2.` or `2)`; a bullet has none.
    pub number: Option<String>,
    /// A task, and whether it is done.
    pub checked: Option<bool>,
    /// The bytes of its bullet or number.
    pub marker: Range<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub kind: Kind,
    /// Its lines, without the last one's end.
    pub bytes: Range<usize>,
    /// How many quotes it stands in.
    pub quotes: usize,
    /// How many list items it stands in; an item does not count itself.
    pub depth: usize,
    /// Its texts: one, or a table's cells.
    pub pieces: Vec<Piece>,
}

/// What a stretch of a piece's words is of the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Is {
    /// The text's own letters, byte for byte.
    Letters,
    /// One letter for all of its bytes: an escape, a line break, a tab.
    Letter,
    /// Words for a stretch that says something else.
    Unit,
    /// Words written in, by the number they were given.
    Added(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Stretch {
    /// Where it is in the piece's words.
    pub drawn: Range<usize>,
    /// The text's bytes it stands for; none for words written in.
    pub bytes: Range<usize>,
    pub is: Is,
}

impl Stretch {
    /// Its words come and go as one: a unit's, and the spaces a tab is
    /// drawn as.
    pub(super) fn is_one(&self) -> bool {
        self.is == Is::Unit || self.is == Is::Letter && self.drawn.len() == TAB.len()
    }
}

impl Block {
    /// The bytes of its lines that the page does not show, with their
    /// breaks: those hidden among code's.
    pub(super) fn left_out(&self, text: &str) -> Vec<Range<usize>> {
        let (Kind::Code(_) | Kind::Front, [piece]) = (&self.kind, &self.pieces[..]) else {
            return vec![];
        };
        // Where the lines that are drawn have their words.
        let mut drawn = vec![piece.bytes.start];
        for s in &piece.stretches {
            let words = &piece.text[s.drawn.clone()];
            let ends = words.match_indices('\n').map(|(n, _)| match s.is {
                Is::Letters => s.bytes.start + n + 1,
                _ => s.bytes.end,
            });
            drawn.extend(ends);
        }
        let mut drawn = drawn.into_iter().peekable();
        let mut out = vec![];
        let mut from = self.bytes.start;
        let lines: Vec<&str> = text[self.bytes.clone()].split_inclusive('\n').collect();
        for (n, line) in lines.iter().enumerate() {
            let to = from + line.len();
            // The place at the end of a line without a break is its own.
            let own = |at: &usize| from <= *at && (*at < to || *at == to && !line.ends_with('\n'));
            let is_drawn = drawn.next_if(own).is_some();
            let is_mark = n == 0 || n + 1 == lines.len() && !line.trim().is_empty();
            if !is_drawn && !is_mark {
                out.push(from..to);
            }
            from = to;
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Style {
    Bold,
    Em,
    Code,
    Struck,
    /// A link and what it leads to, as written.
    Link(String),
    /// A picture's words and where it is.
    Picture(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    /// The words it styles.
    pub drawn: Range<usize>,
    pub style: Style,
    /// Its bytes with its marks, and between them.
    pub whole: Range<usize>,
    pub inside: Range<usize>,
}

/// One text of the page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Piece {
    pub text: String,
    /// In order, over all of `text`.
    pub stretches: Vec<Stretch>,
    /// By where they begin, the outer first.
    pub spans: Vec<Span>,
    /// The text's bytes it was read from. Empty for a piece without
    /// letters: the place of the first one typed.
    pub bytes: Range<usize>,
}

impl Piece {
    /// A piece with no letters, and where one would go.
    fn empty(at: usize) -> Piece {
        Piece {
            bytes: at..at,
            ..Piece::default()
        }
    }

    pub(super) fn push(&mut self, words: &str, bytes: Range<usize>, is: Is) {
        let from = self.text.len();
        self.text.push_str(words);
        let drawn = from..self.text.len();
        if let Some(last) = self.stretches.last_mut()
            && (last.is, is) == (Is::Letters, Is::Letters)
            && last.bytes.end == bytes.start
        {
            last.drawn.end = drawn.end;
            last.bytes.end = bytes.end;
            return;
        }
        self.stretches.push(Stretch { drawn, bytes, is });
    }

    /// The bytes of the letter drawn at `i`: a unit's whole stretch, none
    /// for a word written in.
    pub fn own(&self, i: usize) -> Option<Range<usize>> {
        let n = self.stretches.partition_point(|s| s.drawn.end <= i);
        let s = self.stretches.get(n)?;
        match s.is {
            Is::Letters => {
                let i = self.text.floor_char_boundary(i);
                let from = s.bytes.start + i - s.drawn.start;
                Some(from..from + self.text[i..].chars().next()?.len_utf8())
            }
            Is::Letter | Is::Unit => Some(s.bytes.clone()),
            Is::Added(_) => None,
        }
    }

    /// `i`, or if it is inside a unit or a tab the end of it that lies on,
    /// or back.
    pub(super) fn past_unit(&self, i: usize, on: bool) -> usize {
        let inside = |s: &&Stretch| s.is_one() && s.drawn.start < i && i < s.drawn.end;
        match self.stretches.iter().find(inside) {
            Some(s) if on => s.drawn.end,
            Some(s) => s.drawn.start,
            None => i,
        }
    }

    /// The text's byte for a caret at `i` in the words: straight after the
    /// letter before it, or before the first. Inside a unit it is the
    /// nearer end of it.
    pub fn place(&self, i: usize) -> usize {
        let before = self.stretches.partition_point(|s| s.drawn.start < i);
        for s in self.stretches[..before].iter().rev() {
            let i = i.min(s.drawn.end);
            match s.is {
                Is::Added(_) => {}
                Is::Letters => return s.bytes.start + i - s.drawn.start,
                _ if (i - s.drawn.start) * 2 >= s.drawn.len() => return s.bytes.end,
                // Before it, so after what stands before it.
                _ => {}
            }
        }
        self.own_stretches()
            .next()
            .map_or(self.bytes.start, |s| s.bytes.start)
    }

    /// Where the text's `byte` is in the words, or the first place after
    /// it that is drawn.
    pub fn at(&self, byte: usize) -> usize {
        for s in self.own_stretches() {
            if byte <= s.bytes.start {
                return s.drawn.start;
            }
            if byte < s.bytes.end && s.is == Is::Letters {
                let i = s.drawn.start + byte - s.bytes.start;
                return self.text.floor_char_boundary(i);
            }
            if byte <= s.bytes.end {
                return if byte == s.bytes.end {
                    s.drawn.end
                } else {
                    s.drawn.start
                };
            }
        }
        self.text.len()
    }

    /// The words showing any of the text's `bytes`, the first to the last.
    pub fn drawn(&self, bytes: &Range<usize>) -> Option<Range<usize>> {
        let mut shown = self
            .own_stretches()
            .skip_while(|s| s.bytes.end <= bytes.start)
            .take_while(|s| s.bytes.start < bytes.end);
        let first = shown.next()?;
        let last = shown.last().unwrap_or(first);
        if bytes.is_empty() {
            return None;
        }
        let start = match first.is {
            Is::Letters if bytes.start > first.bytes.start => self
                .text
                .floor_char_boundary(first.drawn.start + bytes.start - first.bytes.start),
            _ => first.drawn.start,
        };
        let end = match last.is {
            Is::Letters if bytes.end < last.bytes.end => self
                .text
                .ceil_char_boundary(last.drawn.start + bytes.end - last.bytes.start),
            _ => last.drawn.end,
        };
        Some(start..end)
    }

    /// The text's bytes its letters stand for, the first to the last.
    pub fn span(&self) -> Option<Range<usize>> {
        let first = self.own_stretches().next()?.bytes.start;
        Some(first..self.own_stretches().last()?.bytes.end)
    }

    /// Its letters that are the text's, in order: where each is in the
    /// words, and its bytes.
    pub fn letters(&self) -> impl Iterator<Item = (usize, char, Range<usize>)> {
        self.own_stretches().flat_map(|s| {
            self.text[s.drawn.clone()].char_indices().map(|(n, c)| {
                let bytes = match s.is {
                    Is::Letters => s.bytes.start + n..s.bytes.start + n + c.len_utf8(),
                    _ => s.bytes.clone(),
                };
                (s.drawn.start + n, c, bytes)
            })
        })
    }

    /// Writes `words`, which the text does not hold, in after the letter
    /// that stands for the text's byte `after`, and after words written in
    /// there before. False when no letter here does.
    pub fn write_in(&mut self, after: usize, words: &str, number: usize) -> bool {
        let Some(mut n) = (self.stretches.iter())
            .position(|s| !matches!(s.is, Is::Added(_)) && s.bytes.contains(&after))
        else {
            return false;
        };
        let s = &self.stretches[n];
        let mut at = s.drawn.end;
        if s.is == Is::Letters {
            let end = s.drawn.start + after - s.bytes.start + 1;
            at = self.text.ceil_char_boundary(end);
        }
        let byte = match s.is {
            Is::Letters => s.bytes.start + at - s.drawn.start,
            _ => s.bytes.end,
        };
        if at < s.drawn.end {
            let rest = Stretch {
                drawn: at..s.drawn.end,
                bytes: byte..s.bytes.end,
                is: Is::Letters,
            };
            self.stretches[n].drawn.end = at;
            self.stretches[n].bytes.end = byte;
            self.stretches.insert(n + 1, rest);
        }
        n += 1;
        while let Some(s) = self.stretches.get(n)
            && matches!(s.is, Is::Added(_))
        {
            at = s.drawn.end;
            n += 1;
        }
        self.text.insert_str(at, words);
        for later in &mut self.stretches[n..] {
            later.drawn = later.drawn.start + words.len()..later.drawn.end + words.len();
        }
        for span in &mut self.spans {
            if span.drawn.start >= at {
                span.drawn.start += words.len();
            }
            if span.drawn.end > at {
                span.drawn.end += words.len();
            }
        }
        let new = Stretch {
            drawn: at..at + words.len(),
            bytes: byte..byte,
            is: Is::Added(number),
        };
        self.stretches.insert(n, new);
        true
    }

    fn own_stretches(&self) -> impl Iterator<Item = &Stretch> {
        (self.stretches.iter()).filter(|s| !matches!(s.is, Is::Added(_)))
    }
}

// ---- Lines ----

#[derive(Clone, Copy)]
struct Line {
    /// Where the line starts.
    from: usize,
    /// Where its words start, past the marks of the quotes it stands in.
    at: usize,
    /// Where it ends, before the line break.
    end: usize,
    /// It is not shown, and stands here as an empty line.
    hidden: bool,
}

fn lines_of(text: &str, hidden: &[Range<usize>]) -> Vec<Line> {
    let mut lines = vec![];
    let mut from = 0;
    for line in text.split('\n') {
        let mut end = from + line.len();
        let next = end + 1;
        let hidden = hidden.iter().any(|h| h.start < next && h.end > from);
        if hidden {
            // A hidden line parts the blocks around it, as a blank one does.
            end = from;
        } else if line.ends_with('\r') {
            end -= 1;
        }
        lines.push(Line {
            from,
            at: from,
            end,
            hidden,
        });
        from = next;
    }
    lines
}

/// The bytes of the space a line begins with, and how wide it is.
pub(super) fn indent(line: &str) -> (usize, usize) {
    let mut wide = 0;
    for (n, c) in line.bytes().enumerate() {
        match c {
            b' ' => wide += 1,
            b'\t' => wide += 4 - wide % 4,
            _ => return (n, wide),
        }
    }
    (line.len(), wide)
}

fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

pub(super) struct Fence<'a> {
    pub mark: u8,
    pub len: usize,
    /// What follows the marks.
    pub info: &'a str,
}

/// ``` or ~~~, three or more. Backticks with another after them on the
/// line are code inside a text.
pub(super) fn fence(line: &str) -> Option<Fence<'_>> {
    let line = line.trim();
    let mark = *line.as_bytes().first()?;
    if !matches!(mark, b'`' | b'~') {
        return None;
    }
    let len = line.bytes().take_while(|b| *b == mark).count();
    let info = line[len..].trim();
    (len >= 3 && !(mark == b'`' && info.contains('`'))).then_some(Fence { mark, len, info })
}

/// A heading's level and where its words are, without closing `#`s;
/// `every` space after them is theirs too.
fn heading(line: &str, every: bool) -> Option<(u8, Range<usize>)> {
    let (at, _) = indent(line);
    let marks = line[at..].bytes().take_while(|b| *b == b'#').count();
    let rest = &line[at + marks..];
    if !(1..=6).contains(&marks) || !(rest.is_empty() || rest.starts_with([' ', '\t'])) {
        return None;
    }
    let from = at + marks + indent(rest).0;
    let words = line[from..].trim_end();
    let open = words.trim_end_matches('#');
    // `C#` keeps its mark; ` ##` after the words closes them.
    let closed = open.len() < words.len() && (open.is_empty() || open.ends_with([' ', '\t']));
    let words = match (closed, every) {
        (true, true) => &open[..open.len().saturating_sub(1)],
        (true, false) => open.trim_end(),
        (false, true) => &line[from..],
        (false, false) => words,
    };
    Some((marks as u8, from..from + words.len()))
}

fn is_rule(line: &str) -> bool {
    let mut marks = line.bytes().filter(|b| !b.is_ascii_whitespace());
    let Some(first) = marks.next().filter(|b| matches!(b, b'-' | b'*' | b'_')) else {
        return false;
    };
    let mut more = 0;
    marks.all(|b| {
        more += 1;
        b == first
    }) && more >= 2
}

/// `===` or `---` under a paragraph makes it a heading.
pub(super) fn underline(line: &str) -> Option<u8> {
    let line = line.trim();
    let first = *line.as_bytes().first()?;
    let level = match first {
        b'=' => 1,
        b'-' => 2,
        _ => return None,
    };
    (line.len() >= 2 && line.bytes().all(|b| b == first)).then_some(level)
}

/// A line between two bars, the last not let through by a backslash.
fn is_row(line: &str) -> bool {
    let Some(inner) = (line.trim().strip_prefix('|')).and_then(|l| l.strip_suffix('|')) else {
        return false;
    };
    let slashes = inner.bytes().rev().take_while(|b| *b == b'\\').count();
    slashes.is_multiple_of(2)
}

/// Where a quoted line goes on after its `>`.
pub(super) fn quote_mark(line: &str) -> Option<usize> {
    let (at, _) = indent(line);
    let rest = line[at..].strip_prefix('>')?;
    Some(at + 1 + usize::from(rest.starts_with(' ')))
}

struct Marker {
    marker: Range<usize>,
    number: Option<String>,
    checked: Option<bool>,
    /// Where its words start.
    at: usize,
}

/// `-`, `*`, `+`, `1.` or `1)` with space after it, and a task's box.
fn marker(line: &str) -> Option<Marker> {
    let (from, _) = indent(line);
    let rest = &line[from..];
    let (len, numbered) = match rest.bytes().next()? {
        b'-' | b'*' | b'+' => (1, false),
        _ => {
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            let ends = matches!(rest.as_bytes().get(digits), Some(b'.' | b')'));
            if !(1..=9).contains(&digits) || !ends {
                return None;
            }
            (digits + 1, true)
        }
    };
    let after = &rest[len..];
    if !(after.is_empty() || after.starts_with([' ', '\t'])) {
        return None;
    }
    let mut at = from + len + indent(after).0;
    // An empty item's words go one space after its mark.
    if at == line.len() {
        at = (from + len + 1).min(line.len());
    }
    let mut checked = None;
    for (task, done) in [("[ ]", false), ("[x]", true), ("[X]", true)] {
        if let Some(rest) = line[at..].strip_prefix(task)
            && (rest.is_empty() || rest.starts_with(' '))
        {
            checked = Some(done);
            at += task.len() + usize::from(!rest.is_empty());
            break;
        }
    }
    Some(Marker {
        marker: from..from + len,
        number: numbered.then(|| rest[..len].to_string()),
        checked,
        at,
    })
}

/// The marks a line begins with, when a fence follows them: that is code in
/// the last one's item. After a task's box it is the task's words.
fn marks_before_fence(line: &str) -> Vec<Marker> {
    let mut marks: Vec<Marker> = vec![];
    let mut at = 0;
    while let Some(mark) = marker(&line[at..]).filter(|mark| mark.checked.is_none()) {
        let from = at;
        at += mark.at;
        marks.push(Marker {
            marker: from + mark.marker.start..from + mark.marker.end,
            at,
            ..mark
        });
    }
    if fence(&line[at..]).is_none() {
        marks.clear();
    }
    marks
}

/// Where on a line the fence of a block of code begins, past the marks of
/// the lists it opens.
pub(in crate::widgets) fn fence_at(line: &str) -> Option<usize> {
    let at = marks_before_fence(line).last().map_or(0, |mark| mark.at);
    fence(&line[at..]).map(|_| at)
}

/// How far in a line is after `more` of it, by its space and its marks, from
/// `wide` before that.
fn column(wide: usize, more: &str) -> usize {
    more.bytes().fold(wide, |wide, c| match c {
        b'\t' => wide + 4 - wide % 4,
        _ => wide + 1,
    })
}

/// Whether a block of code opened by `open` ends with this line.
fn closes(line: &str, open: &Fence) -> bool {
    fence(line).is_some_and(|f| f.mark == open.mark && f.len >= open.len && f.info.is_empty())
}

/// The fence of a line that opens a block of code, past the marks of any
/// quotes and items.
fn any_fence(mut line: &str) -> Option<Fence<'_>> {
    let mark = |line| {
        let item = || marker(line).filter(|mark| mark.checked.is_none());
        quote_mark(line).or_else(|| item().map(|mark| mark.at))
    };
    while let Some(at) = mark(line) {
        line = &line[at..];
    }
    fence(line)
}

/// Whether a line stands far enough in to be in the item whose mark stands
/// at `item`.
fn is_in(line: &str, item: usize) -> bool {
    is_blank(line) || indent(line).1 >= item + 2
}

/// Whether a line ends the paragraph above it and begins a block. A line
/// `within` the paragraph's own list item, or in none, begins a numbered
/// list only with a 1: `1986. A good year` is a wrapped line's words.
pub(super) fn begins(line: &str, within: bool) -> bool {
    let first = |m: &Marker| {
        let number = m.number.as_deref().map(|n| &n[..n.len() - 1]);
        number.is_none_or(|n| n.parse() == Ok(1))
    };
    heading(line, false).is_some()
        || fence(line).is_some()
        || quote_mark(line).is_some()
        || is_rule(line)
        || is_row(line)
        || marker(line).is_some_and(|m| !within || first(&m))
}

/// The lines of front matter the text begins with, its marks included.
fn front(text: &str, lines: &[Line]) -> Option<usize> {
    let line = |l: &Line| text[l.at..l.end].trim_end();
    if line(lines.first()?) != "---" {
        return None;
    }
    let end = lines[1..]
        .iter()
        .position(|l| matches!(line(l), "---" | "..."))?
        + 1;
    let first = lines[1..end].iter().map(line).find(|l| !is_blank(l));
    let is_field = |l: &str| {
        let key = l.split_once(':').map_or("", |(key, _)| key);
        !key.trim().is_empty() && !key.starts_with([' ', '\t', '-'])
    };
    first.is_none_or(is_field).then_some(end + 1)
}

/// Quotes inside quotes past this many are read as words, so no text can
/// run the reading out of stack.
const DEEPEST: usize = 16;

// ---- Blocks ----

/// The text's blocks, in order.
pub fn read(text: &str, how: &Reading) -> Vec<Block> {
    let lines = lines_of(text, &how.hidden);
    let mut reader = Reader {
        text,
        how,
        blocks: vec![],
    };
    let mut from = 0;
    if let Some(end) = front(text, &lines) {
        let shown = lines[1..end - 1].iter().filter(|l| !l.hidden);
        let words: Vec<Range<usize>> = shown.map(|l| l.at..l.end).collect();
        let piece = match words.is_empty() {
            true => Piece::empty(lines[0].end),
            false => inline::raw(text, &words),
        };
        reader.blocks.push(Block {
            kind: Kind::Front,
            bytes: 0..lines[end - 1].end,
            quotes: 0,
            depth: 0,
            pieces: vec![piece],
        });
        from = end;
    }
    reader.blocks(&lines[from..], 0, 0);
    // A text typed in has a line to type on, also when none of it is shown.
    if reader.blocks.is_empty() && how.caret.is_some() {
        reader.blocks.push(Block {
            kind: Kind::Para,
            bytes: text.len()..text.len(),
            quotes: 0,
            depth: 0,
            pieces: vec![Piece::empty(text.len())],
        });
    }
    reader.blocks
}

/// The text's blocks of code, each with its lines, counted from 0, and
/// after the items its first line opens.
pub(in crate::widgets) fn codes(text: &str) -> Vec<(Range<usize>, Vec<Block>)> {
    let mut codes = vec![];
    if !text.contains("```") && !text.contains("~~~") {
        return codes;
    }
    let breaks = |bytes: Range<usize>| text[bytes].matches('\n').count();
    let (mut line, mut at) = (0, 0);
    let mut opened: Vec<Block> = vec![];
    for block in read(text, &Reading::default()) {
        // An item with words ends before a line break, so nothing touches it.
        if (opened.last()).is_some_and(|item| item.bytes.end != block.bytes.start) {
            opened.clear();
        }
        match block.kind {
            Kind::Item(_) => opened.push(block),
            Kind::Code(_) => {
                let first = line + breaks(at..block.bytes.start);
                line = first + breaks(block.bytes.clone());
                at = block.bytes.end;
                opened.push(block);
                codes.push((first..line + 1, std::mem::take(&mut opened)));
            }
            _ => {}
        }
    }
    codes
}

struct Reader<'a> {
    text: &'a str,
    how: &'a Reading<'a>,
    blocks: Vec<Block>,
}

impl<'a> Reader<'a> {
    fn line(&self, l: &Line) -> &'a str {
        &self.text[l.at..l.end]
    }

    /// Reads `lines`, which stand in `quotes` quotes and `depth` items.
    fn blocks(&mut self, lines: &[Line], quotes: usize, depth: usize) {
        // How far in the items around the line stand.
        let mut items: Vec<usize> = vec![];
        let mut i = 0;
        while i < lines.len() {
            let l = lines[i];
            let line = self.line(&l);
            let here = !l.hidden && self.how.holds_caret(l.from..l.end);
            if is_blank(line) && !here {
                i += 1;
                continue;
            }
            let (_, wide) = indent(line);
            while items.last().is_some_and(|item| wide < item + 2) {
                items.pop();
            }
            let mut block = Block {
                kind: Kind::Para,
                bytes: l.from..l.end,
                quotes,
                depth: depth + items.len(),
                pieces: vec![],
            };
            let marks = marks_before_fence(line);
            if is_blank(line) {
                block.pieces = vec![Piece::empty(l.end)];
                i += 1;
            } else if let Some(last) = marks.last() {
                let (mut at, mut wide) = (0, 0);
                for mark in &marks {
                    let end = l.at + mark.at;
                    self.blocks.push(Block {
                        kind: Kind::Item(Item {
                            number: mark.number.clone(),
                            checked: None,
                            marker: l.at + mark.marker.start..l.at + mark.marker.end,
                        }),
                        bytes: block.bytes.start..end,
                        depth: depth + items.len(),
                        pieces: vec![Piece::empty(end)],
                        ..block.clone()
                    });
                    block.bytes.start = end;
                    wide = column(wide, &line[at..mark.marker.start]);
                    at = mark.marker.start;
                    items.push(wide);
                }
                block.depth = depth + items.len();
                i = self.code(lines, i, last.at, items.last(), &mut block);
            } else if fence(line).is_some() {
                i = self.code(lines, i, indent(line).0, items.last(), &mut block);
            } else if let Some((level, words)) = heading(line, here) {
                block.kind = Kind::Heading(level);
                block.pieces = vec![self.words(&[l.at + words.start..l.at + words.end])];
                i += 1;
            } else if is_rule(line) {
                block.kind = Kind::Rule;
                block.pieces = vec![Piece {
                    bytes: l.at..l.end,
                    ..Piece::default()
                }];
                i += 1;
            } else if quotes < DEEPEST && quote_mark(line).is_some() {
                let mut inner = vec![];
                while let Some(l) = lines.get(i)
                    && let Some(at) = quote_mark(self.line(l))
                {
                    inner.push(Line {
                        at: l.at + at,
                        ..*l
                    });
                    i += 1;
                }
                let before = self.blocks.len();
                self.blocks(&inner, quotes + 1, block.depth);
                if self.blocks.len() > before {
                    continue;
                }
                // A quote with nothing in it yet has its place.
                block.quotes += 1;
                block.bytes.end = inner[inner.len() - 1].end;
                block.pieces = vec![Piece::empty(inner[0].at)];
            } else if is_row(line) {
                let from = i;
                while lines.get(i).is_some_and(|l| is_row(self.line(l))) {
                    i += 1;
                }
                block.bytes.end = lines[i - 1].end;
                self.table(&lines[from..i], &mut block);
            } else {
                let item = marker(line);
                let mut words = match &item {
                    Some(item) => vec![l.at + item.at..l.end],
                    None => vec![l.at + indent(line).0..l.end],
                };
                i += 1;
                // Where the words of the item around the paragraph begin.
                let own = match &item {
                    Some(_) => wide + 2,
                    None => items.last().map_or(0, |item| item + 2),
                };
                let mut under = None;
                while let Some(l) = lines.get(i) {
                    let line = self.line(l);
                    if item.is_none() {
                        under = underline(line);
                    }
                    if under.is_some() {
                        block.bytes.end = l.end;
                        i += 1;
                        break;
                    }
                    // A comment's own line is no paragraph to break.
                    let within = indent(line).1 >= own
                        && !words
                            .last()
                            .is_some_and(|l| self.text[l.clone()].trim_end().ends_with("-->"));
                    if is_blank(line) || begins(line, within) {
                        // The line after a break, with nothing in it yet.
                        if is_blank(line)
                            && !l.hidden
                            && self.how.holds_caret(l.from..l.end)
                            && let Some(last) = words.last()
                            && !last.is_empty()
                            && (self.how.keeps_breaks || self.text[last.clone()].ends_with("  "))
                        {
                            words.push(l.end..l.end);
                            block.bytes.end = l.end;
                            i += 1;
                        }
                        break;
                    }
                    words.push(l.at + indent(line).0..l.end);
                    block.bytes.end = l.end;
                    i += 1;
                }
                block.pieces = vec![self.words(&words)];
                if let Some(level) = under {
                    block.kind = Kind::Heading(level);
                } else if let Some(item) = item {
                    items.push(wide);
                    block.kind = Kind::Item(Item {
                        number: item.number,
                        checked: item.checked,
                        marker: l.at + item.marker.start..l.at + item.marker.end,
                    });
                }
            }
            self.blocks.push(block);
        }
    }

    fn words(&self, lines: &[Range<usize>]) -> Piece {
        inline::read(self.text, lines, self.how, false)
    }

    /// Fenced code from line `i`, whose fence is at its byte `at`; the line
    /// after it. Code nobody closed ends with the `item` it is in; a line
    /// less far in is still its code when the next fence closes it in there.
    fn code(
        &self,
        lines: &[Line],
        i: usize,
        at: usize,
        item: Option<&usize>,
        block: &mut Block,
    ) -> usize {
        let line = self.line(&lines[i]);
        let Some(open) = fence(&line[at..]) else {
            return i + 1;
        };
        let is_inside = |line| item.is_none_or(|item| is_in(line, *item));
        let ends = |l: &Line| closes(self.line(l), &open) || !is_inside(self.line(l));
        let mut last = (lines[i + 1..].iter().position(ends)).map_or(lines.len(), |n| i + 1 + n);
        // The next fence that could close it, or opens another block.
        let next = (lines[last..].iter().map(|l| self.line(l))).position(|line| {
            any_fence(line).is_some_and(|f| f.mark == open.mark && f.len >= open.len)
        });
        if let Some(next) = next.map(|n| last + n)
            && let line = self.line(&lines[next])
            && closes(line, &open)
            && is_inside(line)
        {
            last = next;
        }
        let is_closed = lines.get(last).is_some_and(|l| closes(self.line(l), &open));
        let mut held = &lines[i + 1..last];
        // The space between an item and what follows is not its code's.
        while !is_closed
            && last < lines.len()
            && let Some((l, before)) = held.split_last()
            && is_blank(self.line(l))
        {
            held = before;
        }
        // Its lines stand as far in as its fence does.
        let words: Vec<Range<usize>> = (held.iter())
            .filter(|l| !l.hidden)
            .map(|l| l.at + indent(self.line(l)).0.min(at)..l.end)
            .collect();
        block.kind = Kind::Code(open.info.split_whitespace().next().map(str::to_string));
        block.bytes.end = match is_closed {
            true => lines[last].end,
            false => held.last().unwrap_or(&lines[i]).end,
        };
        block.pieces = vec![match words.is_empty() {
            true => Piece::empty(lines[i].end),
            false => inline::raw(self.text, &words),
        }];
        last + usize::from(is_closed)
    }

    fn table(&self, lines: &[Line], block: &mut Block) {
        let mut rows = vec![];
        for (n, l) in lines.iter().enumerate() {
            let cells = self.cells(l);
            // The line of dashes under the head is not drawn.
            let is_dashes = |c: &Range<usize>| {
                let cell = &self.text[c.clone()];
                cell.contains('-') && cell.bytes().all(|b| matches!(b, b'-' | b':' | b' '))
            };
            if n <= 1 && cells.iter().all(is_dashes) {
                continue;
            }
            rows.push(cells.len());
            for cell in cells {
                block.pieces.push(inline::read(
                    self.text,
                    std::slice::from_ref(&cell),
                    self.how,
                    true,
                ));
            }
        }
        // Dashes alone are the words they are until a row stands by them.
        if rows.is_empty() {
            let words = |l: &Line| l.at + indent(self.line(l)).0..l.end;
            block.pieces = vec![self.words(&lines.iter().map(words).collect::<Vec<_>>())];
            return;
        }
        block.kind = Kind::Table(rows);
    }

    /// Where a row's cells have their words, or would.
    fn cells(&self, l: &Line) -> Vec<Range<usize>> {
        let line = self.line(l);
        let b = line.as_bytes();
        let mut bars = vec![];
        let mut k = 0;
        while k < b.len() {
            match b[k] {
                b'\\' => k += 1,
                b'|' => bars.push(k),
                // The bar of `[[target|words]]` parts no cells.
                b'[' if self.how.names.is_some() => {
                    if let Some(len) = inline::wiki_len(&line[k..]) {
                        k += len - 1;
                    }
                }
                _ => {}
            }
            k += 1;
        }
        (bars.windows(2))
            .map(|w| {
                let cell = &line[w[0] + 1..w[1]];
                let words = cell.trim();
                let at = match words.is_empty() {
                    // Its words go one space in.
                    true => usize::from(cell.starts_with(' ')),
                    false => cell.len() - cell.trim_start().len(),
                };
                let from = l.at + w[0] + 1 + at;
                let to = from + words.len();
                // The spaces typed after its words, up to the caret.
                let typed = (self.how.caret)
                    .filter(|at| !words.is_empty() && to < *at && *at <= l.at + w[1]);
                from..typed.unwrap_or(to)
            })
            .collect()
    }
}
