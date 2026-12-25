//! A piece's words while they are changed: letters, each with the bytes
//! that write it and the spans over it, and out of them the Markdown again.
//!
//! What stands between two letters that stood together before is written as
//! it was. Marks are written anew only where letters came, went or took
//! another style, so an edit changes no byte it is not about.

use super::inline::address;
use super::map::{Is, Piece, Style, begins, underline};
use std::ops::Range;

/// What a tab in code is drawn as.
pub(super) const TAB: &str = "    ";

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Shown {
    Letter(char),
    /// A unit's words, which come and go as one.
    Unit(String),
}

#[derive(Clone, Debug)]
enum Bytes {
    /// These of the text.
    Kept(Range<usize>),
    New(String),
}

#[derive(Clone, Debug)]
pub(super) struct Letter {
    pub shown: Shown,
    bytes: Bytes,
    /// The spans over it, by number.
    pub spans: Vec<usize>,
    /// The piece it was read from, by number, and its place there; none once
    /// what is written beside it may be another thing than before.
    from: Option<(usize, usize)>,
    /// It is what was typed, not the text's.
    typed: bool,
    /// Lines the page does not show are among its bytes.
    hides: bool,
}

impl Letter {
    fn new(c: char, bytes: String, spans: Vec<usize>) -> Letter {
        Letter {
            shown: Shown::Letter(c),
            bytes: Bytes::New(bytes),
            spans,
            from: None,
            typed: false,
            hides: false,
        }
    }

    pub fn typed(c: char, spans: Vec<usize>) -> Letter {
        Letter {
            typed: true,
            ..Letter::new(c, c.to_string(), spans)
        }
    }

    /// A break the writer asks for, the next line beginning with `lead`.
    pub fn hard_break(eol: &str, lead: &str, spans: Vec<usize>) -> Letter {
        Letter::new('\n', format!("  {eol}{lead}"), spans)
    }

    /// A line of code broken, the next beginning with `lead`.
    pub fn line(eol: &str, lead: &str) -> Letter {
        Letter::new('\n', format!("{eol}{lead}"), vec![])
    }

    /// A tab in code, drawn as spaces.
    pub fn tab() -> Letter {
        Letter {
            shown: Shown::Unit(TAB.into()),
            ..Letter::new('\t', "\t".into(), vec![])
        }
    }

    pub fn is_tab(&self) -> bool {
        self.shown == Shown::Unit(TAB.into())
    }

    /// Space a line of code begins with.
    pub fn is_inset(&self) -> bool {
        self.char() == ' ' || self.is_tab()
    }

    /// The same letter written once more.
    pub fn again(&self, text: &str) -> Letter {
        Letter {
            bytes: Bytes::New(self.bytes(text).to_string()),
            from: None,
            ..self.clone()
        }
    }

    pub fn char(&self) -> char {
        match self.shown {
            Shown::Letter(c) => c,
            Shown::Unit(_) => '\u{fffc}',
        }
    }

    pub fn is_space(&self) -> bool {
        self.char().is_whitespace()
    }

    fn bytes<'a>(&'a self, text: &'a str) -> &'a str {
        match &self.bytes {
            Bytes::Kept(r) => &text[r.clone()],
            Bytes::New(s) => s,
        }
    }

    fn write(&mut self, bytes: String) {
        self.bytes = Bytes::New(bytes);
        self.from = None;
    }

    fn escape(&mut self) {
        if let Shown::Letter(c) = self.shown
            && c.is_ascii_punctuation()
        {
            self.write(format!("\\{c}"));
        }
    }

    /// A space that is no break of the text's lines.
    fn is_space_kept(&self, text: &str) -> bool {
        self.char() == ' ' && !self.bytes(text).contains('\n')
    }

    /// It is written with the letter it is, which a mark may be too.
    fn is_bare(&self, text: &str) -> bool {
        !self.bytes(text).starts_with('\\') || self.char() == '\\'
    }
}

#[derive(Clone, Debug)]
struct Mark {
    style: Style,
    open: String,
    close: String,
    /// The words between them as they were read; none for marks that were
    /// not.
    words: Option<String>,
}

/// The piece's place in the text, and how many letters it had.
#[derive(Clone, Debug)]
struct Source {
    bytes: Range<usize>,
    letters: usize,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Words {
    pub letters: Vec<Letter>,
    marks: Vec<Mark>,
    sources: Vec<Source>,
}

/// Words written out: the Markdown, and where each letter ends in it.
pub(super) struct Written {
    pub text: String,
    first: usize,
    starts: Vec<usize>,
    ends: Vec<usize>,
}

impl Written {
    /// Where a selection with `n` letters before it begins.
    pub fn start(&self, n: usize) -> usize {
        (self.starts.get(n).copied()).unwrap_or_else(|| self.place(n))
    }

    /// Where a caret with `n` letters before it stands.
    pub fn place(&self, n: usize) -> usize {
        match n.min(self.ends.len()) {
            0 => self.first,
            n => self.ends[n - 1],
        }
    }
}

/// A way to write words again when they do not read as they should.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Fix {
    /// What was typed is letters, not marks.
    Typed,
    /// A line's first mark makes no block of it.
    Lines,
    /// A break beside the change is written so that spaces before it are
    /// not its own.
    Breaks,
    /// `_` closes no word's middle; `*` does.
    Stars,
    /// The marks among letters beside the change are letters.
    Near,
    /// A style ends before the punctuation beside the change.
    Shrink,
    /// All marks among the letters are letters.
    All,
    /// The styles that begin or end at the change go.
    Drop,
}

pub(super) fn is_emphasis(style: &Style) -> bool {
    matches!(style, Style::Bold | Style::Em | Style::Struck)
}

fn is_mark(c: char) -> bool {
    "*_~`[]<>()!|\\#".contains(c)
}

impl Words {
    pub const NONE: Words = Words {
        letters: vec![],
        marks: vec![],
        sources: vec![],
    };

    pub fn of(text: &str, piece: &Piece) -> Words {
        let mut words = Words::default();
        // Where each letter begins in what is drawn.
        let mut at = vec![];
        let source = |n: usize| Some((0, n));
        for s in &piece.stretches {
            let mut add = |shown, bytes, from| {
                at.push(from);
                words.letters.push(Letter {
                    shown,
                    bytes: Bytes::Kept(bytes),
                    spans: vec![],
                    from: source(at.len() - 1),
                    typed: false,
                    hides: false,
                });
            };
            let drawn = &piece.text[s.drawn.clone()];
            match s.is {
                Is::Added(_) => {}
                // A tab too is one letter, however many spaces it is drawn as.
                _ if s.is_one() => {
                    add(Shown::Unit(drawn.into()), s.bytes.clone(), s.drawn.start);
                }
                _ => {
                    for (n, c) in drawn.char_indices() {
                        let bytes = match s.is {
                            Is::Letters => s.bytes.start + n..s.bytes.start + n + c.len_utf8(),
                            _ => s.bytes.clone(),
                        };
                        add(Shown::Letter(c), bytes, s.drawn.start + n);
                    }
                }
            }
        }
        for s in piece.spans.iter().filter(|s| s.whole != s.inside) {
            let first = at.partition_point(|at| *at < s.drawn.start);
            let end = at.partition_point(|at| *at < s.drawn.end);
            for l in &mut words.letters[first..end] {
                l.spans.push(words.marks.len());
            }
            words.marks.push(Mark {
                style: s.style.clone(),
                open: text[s.whole.start..s.inside.start].to_string(),
                close: text[s.inside.end..s.whole.end].to_string(),
                words: Some(piece.text[s.drawn.clone()].to_string()),
            });
        }
        words.sources.push(Source {
            bytes: piece.bytes.clone(),
            letters: words.letters.len(),
        });
        words
    }

    /// Code's letters. A break owns the lines after it that the page does
    /// not show, so they stay while it does.
    pub fn of_code(text: &str, piece: &Piece) -> Words {
        let mut words = Words::of(text, piece);
        let mut end = piece.bytes.start;
        for l in &mut words.letters {
            if let Bytes::Kept(r) = &mut l.bytes {
                l.hides = r.start > end;
                r.start = end.min(r.start);
                end = r.end;
            }
        }
        words
    }

    /// Whether deleting these of code's letters takes a line the page does
    /// not show.
    pub fn hides_lines(&self, letters: Range<usize>) -> bool {
        (self.letters[letters].iter()).any(|l| l.hides)
    }

    /// Where the line of code that `at` is on begins.
    pub fn line_start(&self, at: usize) -> usize {
        let breaks = self.letters[..at].iter().rposition(|l| l.char() == '\n');
        breaks.map_or(0, |n| n + 1)
    }

    /// What the letters show.
    pub fn drawn(&self) -> String {
        self.letters.iter().map(|l| l.char_if(true)).collect()
    }

    pub fn is_drawn_as(&self, drawn: &str) -> bool {
        self.drawn() == drawn
    }

    pub fn is_changed(&self) -> bool {
        !self.changed().is_empty()
    }

    /// In a cell a bar is written so that it ends none, in code too.
    pub fn escape_bars(&mut self, text: &str) {
        for l in &mut self.letters {
            if l.char() == '|' && l.bytes(text) == "|" {
                l.write("\\|".into());
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.letters.is_empty()
    }

    /// The letters before the place `drawn` in the piece they were read
    /// from.
    pub fn index(piece: &Piece, drawn: usize) -> usize {
        (piece.stretches.iter())
            .take_while(|s| s.drawn.start < drawn)
            .map(|s| match s.is {
                Is::Added(_) => 0,
                _ if s.is_one() => 1,
                _ => piece.text[s.drawn.start..s.drawn.end.min(drawn)]
                    .chars()
                    .count(),
            })
            .sum()
    }

    /// The bytes of the letter with `n` before it in a piece.
    pub fn bytes_of(piece: &Piece, mut n: usize) -> Option<Range<usize>> {
        for s in &piece.stretches {
            let words = &piece.text[s.drawn.clone()];
            let count = match s.is {
                Is::Added(_) => 0,
                _ if s.is_one() => 1,
                _ => words.chars().count(),
            };
            if n < count {
                let at = words.char_indices().nth(n).map_or(0, |(at, _)| at);
                return piece.own(s.drawn.start + at);
            }
            n -= count;
        }
        None
    }

    pub fn style(&self, span: usize) -> &Style {
        &self.marks[span].style
    }

    fn is_emphasis(&self, span: usize) -> bool {
        is_emphasis(&self.marks[span].style)
    }

    /// The emphasis among `spans`.
    pub fn emphasis(&self, spans: &[usize]) -> Vec<Style> {
        let styles = spans.iter().map(|s| self.style(*s));
        styles.filter(|s| is_emphasis(s)).cloned().collect()
    }

    pub fn add_span(&mut self, style: Style, open: &str, close: &str) -> usize {
        self.marks.push(Mark {
            style,
            open: open.into(),
            close: close.into(),
            words: None,
        });
        self.marks.len() - 1
    }

    pub fn add_emphasis(&mut self, style: &Style) -> usize {
        let mark = match style {
            Style::Bold => "**",
            Style::Struck => "~~",
            _ => "*",
        };
        self.add_span(style.clone(), mark, mark)
    }

    /// The spans a letter typed at `at` stands in: those of the letter
    /// before it, or of the first; past a link or code once it ends.
    pub fn spans_at(&self, at: usize) -> Vec<usize> {
        let beside = match at {
            0 => self.letters.first(),
            _ => self.letters.get(at - 1),
        };
        let within = |s: &usize| {
            self.is_emphasis(*s)
                || at > 0 && (self.letters.get(at)).is_some_and(|next| next.spans.contains(s))
        };
        let spans = beside.map_or(&[][..], |l| &l.spans);
        spans.iter().copied().filter(within).collect()
    }

    /// The spans for a letter typed at `at` in these styles: a style goes
    /// on over the space before it, or begins.
    pub fn spans_in(&mut self, at: usize, styles: &[Style]) -> Vec<usize> {
        let mut spans = self.spans_at(at);
        spans.retain(|s| !self.is_emphasis(*s));
        // Code has no styles in it.
        if spans.iter().any(|s| *self.style(*s) == Style::Code) {
            return spans;
        }
        let word = self.letters[..at].iter().rposition(|l| !l.is_space());
        for style in styles {
            let of = |l: &Letter, words: &Words| {
                (l.spans.iter().copied()).find(|s| words.style(*s) == style)
            };
            let before = word.and_then(|w| Some((w, of(&self.letters[w], self)?)));
            let after = self.letters.get(at).and_then(|l| of(l, self));
            spans.push(match (before, after) {
                (Some((w, span)), _) => {
                    for l in &mut self.letters[w + 1..at] {
                        if !l.spans.contains(&span) {
                            l.spans.push(span);
                            l.from = None;
                        }
                    }
                    span
                }
                (None, Some(span)) => span,
                (None, None) => self.add_emphasis(style),
            });
        }
        spans
    }

    /// Takes letters out.
    pub fn cut(&mut self, letters: Range<usize>) {
        let len = self.letters.len();
        self.letters
            .drain(letters.start.min(len)..letters.end.min(len));
    }

    /// Takes letters out; a line does not begin with the spaces after them,
    /// and spaces alone are no words.
    pub fn erase(&mut self, letters: Range<usize>) {
        let at = letters.start;
        self.cut(letters);
        if at > 0 && self.letters[at - 1].char() == '\n' {
            self.cut(at..self.spaces_after(at));
        }
        if at == 0 && self.letters.iter().all(Letter::is_space) {
            self.letters.clear();
        }
    }

    /// Where the spaces that end at `at` begin.
    pub fn spaces_before(&self, at: usize) -> usize {
        let spaces = self.letters[..at].iter().rev();
        at - spaces.take_while(|l| l.char() == ' ').count()
    }

    /// Where the spaces that begin at `at` end.
    pub fn spaces_after(&self, at: usize) -> usize {
        let spaces = self.letters[at..].iter();
        at + spaces.take_while(|l| l.char() == ' ').count()
    }

    /// Puts words in at `at`, in the styles there and their own.
    pub fn paste(&mut self, at: usize, mut other: Words) {
        let around = self.spans_at(at);
        let marks = self.marks.len();
        let len = other.letters.len();
        self.insert(at, std::mem::take(&mut other));
        for n in at..at + len {
            let mut own = self.letters[n].spans.clone();
            // Code has no styles in it.
            if around.iter().any(|s| *self.style(*s) == Style::Code) {
                own.retain(|s| !self.is_emphasis(*s));
            }
            let is_link = own.iter().any(|s| !self.is_emphasis(*s));
            let new = around.iter().copied().filter(|s| {
                let twice = own.iter().any(|o| self.style(*o) == self.style(*s));
                debug_assert!(*s < marks);
                !twice && (self.is_emphasis(*s) || !is_link)
            });
            let mut spans: Vec<usize> = new.collect();
            spans.extend(own);
            self.letters[n].spans = spans;
        }
    }

    /// Whether every word among `letters` has the style, spaces aside.
    pub fn has_style(&self, letters: Range<usize>, style: &Style) -> bool {
        (self.letters[letters].iter())
            .filter(|l| !l.is_space())
            .all(|l| l.spans.iter().any(|s| self.style(*s) == style))
    }

    pub fn set_style(&mut self, letters: Range<usize>, style: &Style, on: bool) {
        // Words beside each other share it, the spaces between them too.
        let (before, after) = (
            self.spaces_before(letters.start),
            self.spaces_after(letters.end),
        );
        let styled = |n: usize| n < self.letters.len() && self.has_style(n..n + 1, style);
        let letters = match on {
            true => {
                let joins = before > 0 && styled(before - 1);
                let from = if joins { before } else { letters.start };
                from..if styled(after) { after } else { letters.end }
            }
            false => letters,
        };
        let span = self.add_emphasis(style);
        for n in letters {
            let has = |s: &usize| self.marks[*s].style == *style;
            let l = &mut self.letters[n];
            if on == l.spans.iter().any(has) {
                continue;
            }
            match on {
                true => l.spans.push(span),
                false => l.spans.retain(|s| !has(s)),
            }
            l.from = None;
        }
    }

    /// The spans that go on past the letter before `at`.
    pub fn outside(&self, at: usize) -> Vec<usize> {
        let on = |s: &usize| (self.letters.get(at)).is_some_and(|l| l.spans.contains(s));
        let before = at
            .checked_sub(1)
            .map_or(&[][..], |n| &self.letters[n].spans);
        before.iter().copied().filter(on).collect()
    }

    // ---- Marks that were typed ----

    /// Makes a style or link of the marks before `end` that the last letter
    /// there closed. Where the caret then stands; none when they close
    /// nothing.
    pub fn make_style(&mut self, end: usize, read: &dyn Fn(&str) -> Words) -> Option<usize> {
        let last = end.checked_sub(1)?;
        if self.in_code(&self.letters[last]) {
            return None;
        }
        match self.letters[last].char() {
            mark @ ('*' | '_' | '~' | '`') => self.make_emphasis(end, mark),
            ')' => self.make_link(end),
            ']' => self.make_page_link(end, read),
            _ => None,
        }
    }

    fn is(&self, n: usize, c: char) -> bool {
        self.letters[n].shown == Shown::Letter(c) && !self.in_code(&self.letters[n])
    }

    fn make_emphasis(&mut self, end: usize, mark: char) -> Option<usize> {
        let run = |to: usize| (0..to).rev().take_while(|n| self.is(*n, mark)).count();
        let len = run(end);
        let close = end - len;
        let is_word = |n: usize| self.letters[n].char().is_alphanumeric();
        let after = self.letters.get(end).map(Letter::char);
        let styles: &[Style] = match (mark, len) {
            ('*' | '_', 1) => &[Style::Em],
            ('*' | '_', 2) => &[Style::Bold],
            ('*' | '_', 3) => &[Style::Bold, Style::Em],
            ('~', 2) => &[Style::Struck],
            ('`', 1) => &[Style::Code],
            _ => return None,
        };
        let goes_on = after.is_some_and(|c| c == mark || mark == '_' && c.is_alphanumeric());
        if close == 0 || goes_on || self.letters[close - 1].is_space() {
            return None;
        }
        // The nearest run of as many before it that may open.
        let mut at = close;
        let open = loop {
            let n = (0..at).rev().find(|n| self.is(*n, mark))? + 1;
            let from = n - run(n);
            let opens = n < close
                && n - from == len
                && !self.letters[n].is_space()
                && (from == 0 || !is_word(from - 1));
            if opens {
                break from;
            }
            at = from;
        };
        let inside = open..close - len;
        self.cut(close..end);
        self.cut(open..open + len);
        if mark == '`' {
            let span = self.add_span(Style::Code, "`", "`");
            self.as_code(inside.clone(), span);
            return Some(inside.end);
        }
        for style in styles {
            let marks = String::from(mark).repeat(if *style == Style::Em { 1 } else { 2 });
            let span = self.add_span(style.clone(), &marks, &marks);
            for l in &mut self.letters[inside.clone()] {
                let twice = |s: &usize| self.marks[*s].style == *style;
                l.spans.retain(|s| !twice(s));
                l.spans.push(span);
                l.from = None;
            }
        }
        Some(inside.end)
    }

    fn make_link(&mut self, end: usize) -> Option<usize> {
        let to = (0..end - 1).rev().find(|n| self.is(*n, '('))?;
        let close = to.checked_sub(1).filter(|n| self.is(*n, ']'))?;
        let open = (0..close)
            .rev()
            .find(|n| self.is(*n, '[') || self.is(*n, ']'))?;
        let beside = open.checked_sub(1).map(|n| self.letters[n].char());
        let target: String = (self.letters[to + 1..end - 1].iter())
            .map(|l| l.char_if(true))
            .collect();
        let words = &self.letters[open + 1..close];
        let is_linked = |l: &Letter| {
            (l.spans.iter()).any(|s| matches!(self.style(*s), Style::Link(_) | Style::Picture(_)))
        };
        if !self.is(open, '[')
            || matches!(beside, Some('!' | '['))
            || target.is_empty()
            || target.contains(char::is_whitespace)
            || words.iter().all(Letter::is_space)
            || words.iter().any(is_linked)
        {
            return None;
        }
        self.cut(close..end);
        self.cut(open..open + 1);
        let span = self.add_span(Style::Link(target.clone()), "[", &format!("]({target})"));
        for l in &mut self.letters[open..close - 1] {
            l.spans.push(span);
            l.from = None;
        }
        Some(close - 1)
    }

    /// `[[page]]`, where the page reads those.
    fn make_page_link(&mut self, end: usize, read: &dyn Fn(&str) -> Words) -> Option<usize> {
        let close = end.checked_sub(2).filter(|n| self.is(*n, ']'))?;
        let open = (0..close)
            .rev()
            .find(|n| self.is(*n, '[') || self.is(*n, ']'))?;
        let from = open.checked_sub(1).filter(|n| self.is(*n, '['))?;
        if !self.is(open, '[') {
            return None;
        }
        let target: String = (self.letters[open + 1..close].iter())
            .map(|l| l.char_if(true))
            .collect();
        let link = read(&format!("[[{target}]]"));
        let is_link = (link.marks.iter()).any(|m| matches!(m.style, Style::Link(_)))
            || matches!(link.letters.first(), Some(l) if matches!(l.shown, Shown::Unit(_)));
        if !is_link {
            return None;
        }
        let len = link.letters.len();
        self.cut(from..end);
        self.paste(from, link);
        Some(from + len)
    }

    /// The letters from `at` on, as words of their own.
    pub fn split_off(&mut self, at: usize) -> Words {
        Words {
            letters: self.letters.split_off(at),
            marks: self.marks.clone(),
            sources: self.sources.clone(),
        }
    }

    pub fn append(&mut self, other: Words) {
        self.insert(self.letters.len(), other);
    }

    pub fn insert(&mut self, at: usize, other: Words) {
        let (marks, sources) = (self.marks.len(), self.sources.len());
        self.marks.extend(other.marks);
        self.sources.extend(other.sources);
        let letters = other.letters.into_iter().map(|mut l| {
            l.spans.iter_mut().for_each(|s| *s += marks);
            l.from = l.from.map(|(source, n)| (source + sources, n));
            l
        });
        self.letters.splice(at..at, letters);
    }

    /// The same words, holding their own bytes and not a text's.
    pub fn owned(mut self, text: &str) -> Words {
        for l in &mut self.letters {
            l.write(l.bytes(text).to_string());
        }
        self.sources.clear();
        self
    }

    /// Takes out the spaces the words begin with, which are not drawn.
    pub fn trim_start(&mut self) {
        let spaces = self.letters.iter().take_while(|l| l.is_space()).count();
        self.letters.drain(..spaces);
    }

    /// Takes out a break the words end with, which leads to no line.
    pub fn trim_break(&mut self) {
        let last = self.letters.iter().rposition(|l| l.char() != '\n');
        self.letters.truncate(last.map_or(0, |n| n + 1));
    }

    /// The lines after the first begin with `lead`.
    pub fn lead(&mut self, text: &str, lead: &str) {
        for l in &mut self.letters {
            if let Some(end) = l.bytes(text).rfind('\n') {
                l.write(format!("{}{lead}", &l.bytes(text)[..=end]));
            }
        }
    }

    /// All on one line, as a heading's are.
    pub fn one_line(&mut self, text: &str) {
        for l in &mut self.letters {
            if l.bytes(text).contains('\n') {
                l.shown = Shown::Letter(' ');
                l.write(" ".into());
            }
        }
    }

    /// Written with nothing but the letter: as code, whose letters are
    /// never marks.
    pub fn as_code(&mut self, letters: Range<usize>, span: usize) {
        for l in &mut self.letters[letters] {
            let c = if l.is_space() { ' ' } else { l.char() };
            l.write(c.to_string());
            l.spans = vec![span];
        }
    }

    fn in_code(&self, l: &Letter) -> bool {
        l.spans.iter().any(|s| *self.style(*s) == Style::Code)
    }

    // ---- Writing ----

    /// Whether the letters on both sides of `at` stood there before, with
    /// what is between them.
    fn is_kept(&self, at: usize) -> bool {
        let from = |n: usize| self.letters.get(n).and_then(|l| l.from);
        let before = at.checked_sub(1).map(from);
        match (before, self.letters.get(at).map(|l| l.from)) {
            (Some(Some((a, m))), Some(Some((b, n)))) => a == b && m + 1 == n,
            (None, Some(Some((_, n)))) => n == 0,
            (Some(Some((a, m))), None) => m + 1 == self.sources[a].letters,
            _ => false,
        }
    }

    /// What stands before the letter `at`, if [`Self::is_kept`].
    fn kept(&self, at: usize) -> Range<usize> {
        let bytes = |n: usize| match &self.letters[n].bytes {
            Bytes::Kept(r) => r.clone(),
            Bytes::New(_) => 0..0,
        };
        let source = |n: usize| &self.sources[self.letters[n].from.map_or(0, |f| f.0)].bytes;
        let from = match at {
            0 => source(0).start,
            _ => bytes(at - 1).end,
        };
        let to = match at < self.letters.len() {
            true => bytes(at).start,
            false => source(at - 1).end,
        };
        from..to.max(from)
    }

    /// For each letter the spans over it, the outer first, and where the
    /// run of each ends.
    fn runs(&self) -> Vec<Vec<(usize, usize)>> {
        let count = self.letters.len();
        let run = |n: usize, beside: Option<&Vec<(usize, usize)>>, own: usize| {
            let along = |s: &usize| {
                let on = beside.and_then(|r| r.iter().find(|r| r.0 == *s));
                (*s, on.map_or(own, |r| r.1))
            };
            self.letters[n].spans.iter().map(along).collect()
        };
        let mut starts: Vec<Vec<(usize, usize)>> = Vec::with_capacity(count);
        for n in 0..count {
            starts.push(run(n, starts.last(), n));
        }
        let mut ends = vec![vec![]; count];
        for n in (0..count).rev() {
            ends[n] = run(n, ends.get(n + 1), n + 1);
        }
        for (ends, starts) in ends.iter_mut().zip(&starts) {
            let start = |s: usize| starts.iter().find(|r| r.0 == s).map(|r| r.1);
            // Around the same words a new style goes outside: code and a
            // page's link have no marks in them.
            let inner = |s: usize| self.marks[s].words.is_some() || !self.is_emphasis(s);
            ends.sort_by_key(|(s, end)| (std::cmp::Reverse(*end), start(*s), inner(*s), *s));
        }
        ends
    }

    pub fn written(&self, text: &str) -> Written {
        let runs = self.runs();
        let mut out = Written {
            text: String::new(),
            first: 0,
            starts: Vec::with_capacity(self.letters.len()),
            ends: Vec::with_capacity(self.letters.len()),
        };
        let mut open: Vec<usize> = vec![];
        for n in 0..=self.letters.len() {
            let over = runs.get(n).map_or(&[][..], Vec::as_slice);
            let same = (open.iter().zip(over))
                .take_while(|(a, b)| **a == b.0)
                .count();
            let kept = self.is_kept(n);
            for s in open.drain(same..).rev() {
                if !kept {
                    out.text.push_str(&self.marks[s].close);
                }
            }
            for (s, _) in &over[same..] {
                open.push(*s);
                if !kept {
                    out.text.push_str(&self.marks[*s].open);
                }
            }
            if kept {
                out.text.push_str(&text[self.kept(n)]);
            }
            if n == 0 {
                out.first = out.text.len();
            }
            if let Some(l) = self.letters.get(n) {
                out.starts.push(out.text.len());
                out.text.push_str(l.bytes(text));
                out.ends.push(out.text.len());
            }
        }
        out
    }

    // ---- What Markdown can say ----

    /// Puts the styles where marks can write them.
    pub fn settle(&mut self, text: &str) {
        self.join_styles();
        self.nest_styles();
        self.trim_styles();
        self.rewrite_marks(text);
        // A line that is gone leaves the space its break was drawn as.
        for l in self.letters.iter_mut().rev() {
            let bytes = l.bytes(text);
            if l.char() == '\n' && bytes.starts_with('\\') {
                // With no line after it the backslash would be a letter.
                let spaces = format!("  {}", &bytes[1..]);
                l.write(spaces);
            }
            if l.char() != ' ' {
                break;
            }
            if l.bytes(text).contains('\n') {
                l.write(" ".into());
            }
        }
    }

    /// Marks stand in each other, never across: of two styles that overlap,
    /// one ends where the other does and begins again.
    fn nest_styles(&mut self) {
        while let Some((span, letters)) = self.crossing() {
            self.marks.push(Mark {
                words: None,
                ..self.marks[span].clone()
            });
            let new = self.marks.len() - 1;
            for l in &mut self.letters[letters] {
                l.spans
                    .iter_mut()
                    .filter(|s| **s == span)
                    .for_each(|s| *s = new);
                l.from = None;
            }
        }
    }

    /// A style that crosses another span, and the letters to part from it.
    fn crossing(&self) -> Option<(usize, Range<usize>)> {
        let runs = self.runs();
        for n in 1..runs.len() {
            let is_new = |r: &&(usize, usize)| !runs[n - 1].iter().any(|b| b.0 == r.0);
            for (new, end) in runs[n].iter().filter(is_new) {
                let ends_within = |r: &&(usize, usize)| r.0 != *new && r.1 < *end;
                let old = runs[n].iter().filter(|r| !is_new(r)).find(ends_within);
                let Some((old, meets)) = old else { continue };
                // Best parted between words, where marks can stand.
                let parts =
                    |at: usize| self.letters[at - 1].is_space() || self.letters[at].is_space();
                let (first, second) = ((*old, n..*meets), (*new, *meets..*end));
                match (self.is_emphasis(*old), self.is_emphasis(*new)) {
                    (true, true) if parts(*meets) && !parts(n) => return Some(second),
                    (true, _) => return Some(first),
                    (_, true) => return Some(second),
                    _ => {}
                }
            }
        }
        None
    }

    /// A style ends at its words: space at its edge stands outside.
    fn trim_styles(&mut self) {
        let mut n = 0;
        while n < self.letters.len() {
            if !self.letters[n].is_space() {
                n += 1;
                continue;
            }
            let spaces = self.letters[n..].iter().take_while(|l| l.is_space());
            let end = n + spaces.count();
            for at in n..end {
                let spans = &self.letters[at].spans;
                let through = |s: &usize| {
                    let has = |l: Option<&Letter>| l.is_some_and(|l| l.spans.contains(s));
                    !self.is_emphasis(*s)
                        || has(n.checked_sub(1).map(|b| &self.letters[b]))
                            && has(self.letters.get(end))
                };
                let kept: Vec<usize> = spans.iter().copied().filter(through).collect();
                if kept.len() < spans.len() {
                    self.letters[at].spans = kept;
                    self.letters[at].from = None;
                }
            }
            n = end;
        }
    }

    /// Two spans of one style that come to stand together are one.
    fn join_styles(&mut self) {
        for n in 1..self.letters.len() {
            if self.is_kept(n) {
                continue;
            }
            let pair = |words: &Words| {
                let (a, b) = (&words.letters[n - 1].spans, &words.letters[n].spans);
                a.iter().filter(|s| !b.contains(s)).find_map(|s| {
                    let same = |o: &&usize| !a.contains(o) && words.style(**o) == words.style(*s);
                    Some((*s, *b.iter().find(same)?))
                })
            };
            while let Some((before, after)) = pair(self) {
                for l in &mut self.letters[n..] {
                    let Some(at) = l.spans.iter().position(|s| *s == after) else {
                        break;
                    };
                    l.spans[at] = before;
                    l.from = None;
                }
            }
        }
    }

    /// Marks that no longer hold their words are written another way.
    fn rewrite_marks(&mut self, text: &str) {
        for span in 0..self.marks.len() {
            let mark = &self.marks[span];
            let is_code = mark.style == Style::Code;
            if mark.open == "<" {
                // What is left of an address, or typed in it, may be none.
                let over = |l: &&Letter| l.spans.contains(&span);
                let words: String = (self.letters.iter().filter(over))
                    .map(|l| l.char_if(true))
                    .collect();
                if address(&words).is_none() {
                    for l in self.letters.iter_mut().filter(|l| l.spans.contains(&span)) {
                        l.spans.retain(|s| *s != span);
                        l.from = None;
                    }
                }
                continue;
            }
            let is_named =
                mark.open.starts_with("[[") && !mark.open.ends_with('|') && !mark.close.is_empty();
            if !(is_code || is_named) {
                continue;
            }
            let over = |l: &&Letter| l.spans.contains(&span);
            let words: String = (self.letters.iter().filter(over))
                .map(|l| {
                    if is_code { l.bytes(text) } else { "" }.to_string() + &l.char_if(!is_code)
                })
                .collect();
            if is_named && mark.words.as_ref() != Some(&words) {
                // A page's link keeps its page when its words change.
                if let Style::Link(to) = &mark.style {
                    let open = format!("[[{to}|");
                    self.remark(span, &open, "]]");
                }
            } else if is_code {
                let fence = mark.open.trim_end().len();
                let run = |len: usize| {
                    words
                        .split(|c| c != '`')
                        .any(|ticks| ticks.len() == len && len > 0)
                };
                let edge = words.starts_with('`') || words.ends_with('`');
                if run(fence) || (edge && !mark.open.ends_with(' ')) {
                    let len = (1..).find(|len| !run(*len)).unwrap_or(1);
                    let fence = "`".repeat(len);
                    let pad = if edge { " " } else { "" };
                    self.remark(span, &format!("{fence}{pad}"), &format!("{pad}{fence}"));
                }
            }
        }
    }

    fn remark(&mut self, span: usize, open: &str, close: &str) {
        self.marks[span].open = open.into();
        self.marks[span].close = close.into();
        for l in &mut self.letters {
            if l.spans.contains(&span) {
                l.from = None;
            }
        }
    }

    // ---- Fixes ----

    /// The places between letters where what is written is new.
    fn changed(&self) -> Vec<usize> {
        (0..=self.letters.len())
            .filter(|n| !self.is_kept(*n))
            .collect()
    }

    pub fn fix(&mut self, fix: Fix, text: &str, is_item: bool, eol: &str) {
        let changed = self.changed();
        match fix {
            Fix::Typed => self.escape(text, |_, l| l.typed),
            Fix::Lines => self.escape_lines(text, is_item),
            Fix::All => self.escape(text, |_, l| is_mark(l.char())),
            Fix::Near => {
                let mut near = vec![false; self.letters.len()];
                for at in changed {
                    let marks = |l: &&Letter| is_mark(l.char());
                    let before = self.letters[..at].iter().rev().take_while(marks).count();
                    let after = self.letters[at..].iter().take_while(marks).count();
                    near[at - before..at + after].fill(true);
                }
                self.escape(text, |n, _| near[n]);
            }
            Fix::Breaks => {
                for at in changed {
                    let after = self.letters[at..]
                        .iter()
                        .position(|l| !l.is_space_kept(text));
                    let Some(l) = after.and_then(|n| self.letters.get_mut(at + n)) else {
                        continue;
                    };
                    let bytes = l.bytes(text).to_string();
                    let Some(line) = bytes.rfind('\n') else {
                        continue;
                    };
                    l.write(match l.char() {
                        '\n' => format!("\\{eol}{}", &bytes[line + 1..]),
                        _ => " ".into(),
                    });
                }
            }
            Fix::Stars => {
                for span in 0..self.marks.len() {
                    if self.marks[span].open.starts_with('_') {
                        let stars = self.marks[span].open.replace('_', "*");
                        self.remark(span, &stars, &stars);
                    }
                }
            }
            Fix::Shrink => {
                for at in changed {
                    self.shrink(at, true);
                    self.shrink(at, false);
                }
            }
            Fix::Drop => {
                let mut gone: Vec<usize> = vec![];
                for at in changed {
                    let beside = [at.checked_sub(1), Some(at)].into_iter().flatten();
                    let spans = beside
                        .filter_map(|n| self.letters.get(n))
                        .flat_map(|l| &l.spans);
                    gone.extend(spans.filter(|s| self.is_emphasis(**s)));
                }
                for n in 0..self.letters.len() {
                    if !self.letters[n].spans.iter().any(|s| gone.contains(s)) {
                        continue;
                    }
                    let l = &mut self.letters[n];
                    l.spans.retain(|s| !gone.contains(s));
                    l.from = None;
                }
            }
        }
    }

    /// The styles that end at `at`, or begin there, let go of what is no
    /// letter of a word: marks beside it are read by what is around them.
    fn shrink(&mut self, mut at: usize, back: bool) {
        loop {
            let (n, beyond) = match (back, at.checked_sub(1)) {
                (true, None) => return,
                (true, Some(before)) => (before, Some(at)),
                (false, before) => (at, before),
            };
            let Some(l) = self.letters.get(n).filter(|l| !l.char().is_alphanumeric()) else {
                return;
            };
            let beyond = beyond.and_then(|n| self.letters.get(n));
            let ends =
                |s: &usize| self.is_emphasis(*s) && !beyond.is_some_and(|b| b.spans.contains(s));
            let kept: Vec<usize> = l.spans.iter().copied().filter(|s| !ends(s)).collect();
            if kept.len() == l.spans.len() {
                return;
            }
            self.letters[n].spans = kept;
            self.letters[n].from = None;
            at = if back { n } else { n + 1 };
        }
    }

    fn escape(&mut self, text: &str, which: impl Fn(usize, &Letter) -> bool) {
        for n in 0..self.letters.len() {
            let l = &self.letters[n];
            if which(n, l) && l.is_bare(text) && !self.in_code(l) {
                self.letters[n].escape();
            }
        }
    }

    fn escape_lines(&mut self, text: &str, is_item: bool) {
        let mut from = 0;
        while from <= self.letters.len() {
            let breaks = |l: &Letter| l.bytes(text).contains('\n');
            let end = (self.letters[from..].iter().position(breaks))
                .map_or(self.letters.len(), |n| from + n);
            let line: String = self.letters[from..end].iter().map(Letter::char).collect();
            let has_box = ["[ ]", "[x]", "[X]"].iter().any(|b| line.starts_with(b));
            let first = from == 0;
            // After a dash more of them are a rule.
            let is_rule = |mark: char| line.chars().all(|c| c == mark || c == ' ');
            if begins(&line, !first)
                || !first && underline(&line).is_some()
                || first && is_item && (has_box || is_rule('-') || is_rule('*'))
            {
                let mark = (from..end).find(|n| self.letters[*n].char().is_ascii_punctuation());
                if let Some(n) = mark
                    && self.letters[n].is_bare(text)
                {
                    self.letters[n].escape();
                }
            }
            from = end + 1;
        }
    }

    /// Whether these words show what `other` do, in the same styles. Spaces
    /// beside each other are one, and have no style.
    pub fn shows(&self, other: &Words) -> bool {
        let mut a = self.solid();
        let mut b = other.solid();
        loop {
            match (a.next(), b.next()) {
                (None, None) => return true,
                (Some(x), Some(y))
                    if x.shown == y.shown && (x.is_space() || self.kinds(x) == other.kinds(y)) => {}
                _ => return false,
            }
        }
    }

    fn solid(&self) -> impl Iterator<Item = &Letter> {
        let end = self.letters.iter().rposition(|l| l.char() != ' ');
        let letters = &self.letters[..end.map_or(0, |n| n + 1)];
        (letters.iter().enumerate())
            .filter(|(n, l)| l.char() != ' ' || *n > 0 && letters[n - 1].char() != ' ')
            .map(|(_, l)| l)
    }

    /// Which styles are over a letter, whatever a link leads to.
    fn kinds(&self, l: &Letter) -> Vec<u8> {
        let kind = |s: &usize| match self.style(*s) {
            Style::Bold => 0,
            Style::Em => 1,
            Style::Code => 2,
            Style::Struck => 3,
            Style::Link(_) | Style::Picture(_) => 4,
        };
        let mut kinds: Vec<u8> = l.spans.iter().map(kind).collect();
        kinds.sort_unstable();
        kinds.dedup();
        kinds
    }
}

impl Letter {
    fn char_if(&self, wanted: bool) -> String {
        match (wanted, &self.shown) {
            (false, _) => String::new(),
            (true, Shown::Letter(c)) => c.to_string(),
            (true, Shown::Unit(words)) => words.clone(),
        }
    }
}
