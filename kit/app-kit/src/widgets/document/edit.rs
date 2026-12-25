//! What a key does to a document's text.
//!
//! An edit is worked out on the blocks it is about, as parts whose words
//! are letters ([`Words`]) and not bytes. The parts are written as Markdown
//! and the whole text is read again: only when the page then shows what was
//! meant, and every other block as before, is it the edit. Otherwise the
//! parts are written another way (a letter escaped, a blank line put
//! between two blocks), so no mark is ever drawn that was typed as a
//! letter, and no letter lost that was typed as a mark.
//!
//! Tables, code and front matter are not typed in; an edit there is none.

use super::super::typing::{next, previous, word_left, word_right};
use super::super::undo::{TextEdit, starts_word};
use super::map::{Block, Item, Kind, Piece, Style, indent, quote_mark};
use super::words::{Fix, Letter, Words, Written};
use std::collections::BTreeMap;
use std::ops::Range;

/// One step to undo.
#[derive(Debug)]
pub(super) struct Edit {
    /// What changes in the text, in order and apart.
    pub changes: Vec<(Range<usize>, String)>,
    /// What is selected of the text that makes.
    pub selected: Range<usize>,
    pub step: TextEdit,
    /// The styles of what is typed next, where the letter before does not
    /// say.
    pub next: Option<Vec<Style>>,
    /// The new text's blocks.
    pub blocks: Vec<Block>,
}

impl Edit {
    pub fn apply(&self, text: &str) -> String {
        let mut text = text.to_string();
        for (r, with) in self.changes.iter().rev() {
            text.replace_range(r.clone(), with);
        }
        text
    }
}

/// How the page has its text read, the caret at a byte of it.
pub(super) type Reads<'a> = &'a dyn Fn(&str, usize) -> Vec<Block>;

/// A page's text and its blocks, read with the caret where it is.
#[derive(Clone, Copy)]
pub(super) struct On<'a> {
    pub text: &'a str,
    pub blocks: &'a [Block],
    pub read: Reads<'a>,
}

/// How far one press deletes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Reach {
    Letter,
    Word,
}

/// A place in a text block: how many letters stand before it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Spot {
    block: usize,
    letter: usize,
}

#[derive(Clone, Debug)]
enum Body {
    Words(Words),
    /// Kept as written, and what its texts show.
    Raw(String, Vec<String>),
}

/// A block as it is to be.
#[derive(Clone, Debug)]
struct Part {
    /// What stands between it and the part before; none, and it is what
    /// parts blocks of their kinds.
    gap: Option<String>,
    /// The marks of its quotes, and its indent.
    lead: String,
    /// Its bullet, number or `#`s, up to its words.
    marker: String,
    body: Body,
    /// What follows its words: closing `#`s, or the line under a heading.
    tail: String,
    kind: Kind,
    quotes: usize,
    depth: usize,
}

/// What changes of a block after the parts, whose words stay.
#[derive(Clone, Debug, Default)]
struct Moved {
    depth: isize,
    columns: isize,
    number: Option<String>,
}

/// An edit not yet known to read as it should.
#[derive(Clone, Debug)]
struct Draft {
    /// The text's bytes the parts stand in place of, and its blocks.
    bytes: Range<usize>,
    blocks: Range<usize>,
    parts: Vec<Part>,
    /// The selection: a part and how many of its letters stand before.
    from: (usize, usize),
    to: (usize, usize),
    moved: BTreeMap<usize, Moved>,
    /// A blank line before the parts, and after them.
    apart: (bool, bool),
}

fn is_text(kind: &Kind) -> bool {
    matches!(kind, Kind::Para | Kind::Heading(_) | Kind::Item(_))
}

fn is_item(kind: &Kind) -> bool {
    matches!(kind, Kind::Item(_))
}

fn is_blank(b: &Block) -> bool {
    b.kind == Kind::Para && b.pieces[0].text.is_empty()
}

/// Whether two blocks are of one kind, whatever an item's number is.
fn alike(a: &Kind, b: &Kind) -> bool {
    match (a, b) {
        (Kind::Item(a), Kind::Item(b)) => {
            a.checked == b.checked && a.number.is_some() == b.number.is_some()
        }
        _ => a == b,
    }
}

/// The kind of an item with this before its words.
fn item(marker: &str) -> Kind {
    let mark = marker.split_whitespace().next().unwrap_or("-");
    Kind::Item(Item {
        number: mark
            .starts_with(|c: char| c.is_ascii_digit())
            .then(|| mark.to_string()),
        checked: (marker.contains('[')).then(|| !marker.contains("[ ]")),
        marker: 0..0,
    })
}

/// A number and what ends it, `2.` or `2)`.
fn number(kind: &Kind) -> Option<(u64, char)> {
    let Kind::Item(Item {
        number: Some(n), ..
    }) = kind
    else {
        return None;
    };
    Some((n[..n.len() - 1].parse().ok()?, n.chars().next_back()?))
}

/// How much of `lead` is the marks of `quotes` quotes.
fn marks(lead: &str, quotes: usize) -> &str {
    let len = (0..quotes).fold(0, |at, _| at + quote_mark(&lead[at..]).unwrap_or(0));
    &lead[..len]
}

/// `lead` with its indent so many columns further in, or out.
fn shifted(lead: &str, quotes: usize, columns: isize) -> String {
    let marks = marks(lead, quotes);
    let (_, wide) = indent(&lead[marks.len()..]);
    format!("{marks}{}", " ".repeat(wide.saturating_add_signed(columns)))
}

/// For each block, the item before it in its own list. What is `blank` is
/// not there.
fn siblings(blocks: &[Stands], blank: &dyn Fn(usize) -> bool) -> Vec<Option<usize>> {
    let mut last: Vec<Option<usize>> = vec![];
    let mut around = 0;
    let end = |kind: &Kind| number(kind).map(|n| n.1);
    (blocks.iter().enumerate())
        .map(|(n, (kind, quotes, depth))| {
            if blank(n) {
                return None;
            }
            if *quotes != around {
                last.clear();
                around = *quotes;
            }
            last.resize(depth + 1, None);
            let own = is_item(kind).then_some(n);
            let before = std::mem::replace(&mut last[*depth], own)?;
            (own.is_some() && end(blocks[before].0) == end(kind)).then_some(before)
        })
        .collect()
}

impl Part {
    fn of(text: &str, b: &Block) -> Part {
        let first = b.pieces.first().map_or(b.bytes.end, |p| p.bytes.start);
        let line = &text[b.bytes.start..];
        let quotes = marks(line, b.quotes).len();
        let lead = quotes + indent(line[quotes..].lines().next().unwrap_or_default()).0;
        let lead = lead.min(b.bytes.len());
        let mut part = Part {
            gap: None,
            lead: line[..lead].to_string(),
            marker: String::new(),
            body: Body::Raw(String::new(), vec![]),
            tail: String::new(),
            kind: b.kind.clone(),
            quotes: b.quotes,
            depth: b.depth,
        };
        if !is_text(&b.kind) {
            let shows = b.pieces.iter().map(|p| p.text.clone()).collect();
            part.body = Body::Raw(text[b.bytes.start + lead..b.bytes.end].into(), shows);
            return part;
        }
        let piece = &b.pieces[0];
        part.marker = text[(b.bytes.start + lead).min(first)..first].to_string();
        part.tail = text[piece.bytes.end..b.bytes.end].to_string();
        part.body = Body::Words(Words::of(text, piece));
        if piece.text.is_empty() {
            let before = match part.marker.is_empty() {
                true => &mut part.lead,
                false => &mut part.marker,
            };
            if !before.is_empty() && !before.ends_with([' ', '\t']) {
                before.push(' ');
            }
            // Closing `#`s would be the words' once there are any.
            if !part
                .tail
                .contains(|c: char| !c.is_whitespace() && !"#>".contains(c))
            {
                part.tail.clear();
            }
        }
        part
    }

    /// A paragraph beside this part, with nothing in it.
    fn para(&self) -> Part {
        Part {
            gap: None,
            marker: String::new(),
            body: Body::Words(Words::default()),
            tail: String::new(),
            kind: Kind::Para,
            ..self.clone()
        }
    }

    /// A paragraph with nothing in it, which is a blank line.
    fn is_blank(&self) -> bool {
        self.kind == Kind::Para && self.words().is_empty()
    }

    fn words(&self) -> &Words {
        static NONE: Words = Words::NONE;
        match &self.body {
            Body::Words(w) => w,
            Body::Raw(..) => &NONE,
        }
    }

    fn words_mut(&mut self) -> &mut Words {
        if let Body::Raw(..) = self.body {
            self.body = Body::Words(Words::default());
        }
        match &mut self.body {
            Body::Words(w) => w,
            Body::Raw(..) => unreachable!("made words above"),
        }
    }

    /// The columns its indent takes.
    fn column(&self) -> usize {
        indent(&self.lead[marks(&self.lead, self.quotes).len()..]).1
    }

    /// How wide its bullet or number is, with the space after it.
    fn bullet(&self) -> usize {
        match (&self.kind, self.marker.split_whitespace().next()) {
            (Kind::Item(_), Some(mark)) => mark.len() + 1,
            _ => 0,
        }
    }

    /// What its lines after the first begin with.
    fn rest(&self) -> String {
        format!("{}{}", self.lead, " ".repeat(self.bullet()))
    }

    /// Its lines after the first follow it to where it stands now.
    fn lead_lines(&mut self, text: &str) {
        let rest = self.rest();
        self.words_mut().lead(text, &rest);
    }

    fn shift(&mut self, text: &str, columns: isize) {
        if columns == 0 {
            return;
        }
        let was = self.lead.clone();
        self.lead = shifted(&was, self.quotes, columns);
        if let Body::Raw(raw, _) = &mut self.body {
            let mut lines = raw.split('\n');
            let mut moved = lines.next().unwrap_or_default().to_string();
            for line in lines {
                let marks = marks(line, self.quotes).len();
                let lead = &line[..marks + indent(&line[marks..]).0];
                moved.push('\n');
                moved.push_str(&shifted(lead, self.quotes, columns));
                moved.push_str(&line[lead.len()..]);
            }
            *raw = moved;
        } else {
            self.lead_lines(text);
        }
    }

    fn become_para(&mut self) {
        self.kind = Kind::Para;
        self.marker.clear();
        self.tail.clear();
    }

    fn become_heading(&mut self, text: &str, level: u8) {
        self.kind = Kind::Heading(level);
        self.marker = "#".repeat(level.into()) + " ";
        if self.tail.contains('\n') {
            self.tail.clear();
        }
        self.words_mut().one_line(text);
    }

    /// Its marker as another item of the list of `like`, `after` it.
    fn become_item(&mut self, like: &Part, after: bool) {
        let mark = like.marker.split_whitespace().next().unwrap_or("-");
        let mark = match number(&like.kind) {
            Some((n, end)) => format!("{}{end}", n + u64::from(after)),
            None => mark.to_string(),
        };
        let own = self.marker.split_whitespace().next().unwrap_or_default();
        let space = match own.is_empty() {
            true => " ".to_string(),
            false => self.marker[own.len()..].to_string(),
        };
        self.marker = mark + &space;
        self.kind = item(&self.marker);
    }

    fn write(&self, text: &str) -> Written {
        match &self.body {
            Body::Raw(raw, _) => Written::raw(raw),
            Body::Words(words) => words.written(text),
        }
    }
}

impl Draft {
    fn caret_at(mut self, part: usize, letter: usize) -> Draft {
        self.from = (part, letter);
        self.to = (part, letter);
        self
    }
}

impl<'a> On<'a> {
    fn eol(&self) -> &'static str {
        match self.text.find('\n') {
            Some(n) if self.text[..n].ends_with('\r') => "\r\n",
            _ => "\n",
        }
    }

    fn block_at(&self, byte: usize) -> Option<usize> {
        let n = self.blocks.partition_point(|b| b.bytes.end < byte);
        (self.blocks.get(n)?.bytes.start <= byte).then_some(n)
    }

    fn spot(&self, byte: usize) -> Option<Spot> {
        // A blank line the caret left is no block: what follows it is.
        let after = self.blocks.partition_point(|b| b.bytes.end < byte);
        let block = after.min(self.blocks.len().checked_sub(1)?);
        let byte = byte.clamp(self.blocks[block].bytes.start, self.blocks[block].bytes.end);
        let letter = match is_text(&self.blocks[block].kind) {
            true => {
                let p = &self.blocks[block].pieces[0];
                Words::index(p, p.at(byte))
            }
            false => 0,
        };
        Some(Spot { block, letter })
    }

    /// The caret's place, where it may be typed at.
    fn text_spot(&self, byte: usize) -> Option<Spot> {
        self.spot(byte)
            .filter(|s| is_text(&self.blocks[s.block].kind))
    }

    /// The blocks `a..=z` as they are, the caret at the first's start.
    fn draft(&self, a: usize, z: usize) -> Draft {
        let mut parts: Vec<Part> = (self.blocks[a..=z].iter())
            .map(|b| Part::of(self.text, b))
            .collect();
        for n in a + 1..=z {
            let gap = self.blocks[n - 1].bytes.end..self.blocks[n].bytes.start;
            parts[n - a].gap = Some(self.text[gap].to_string());
        }
        Draft {
            bytes: self.blocks[a].bytes.start..self.blocks[z].bytes.end,
            blocks: a..z + 1,
            parts,
            from: (0, 0),
            to: (0, 0),
            moved: BTreeMap::new(),
            apart: (false, false),
        }
    }

    /// The blocks after `n` that stand in the item it is, or in one it
    /// stood in at this depth.
    fn within(&self, n: usize, depth: usize) -> Range<usize> {
        let quotes = self.blocks[n].quotes;
        let inner = |b: &&Block| b.quotes >= quotes && b.depth > depth;
        n + 1..n + 1 + self.blocks[n + 1..].iter().take_while(inner).count()
    }

    /// What stood in an item that is gone goes to where `part` is now: in
    /// it when it is an item, beside it otherwise.
    fn carry(&self, draft: &mut Draft, part: usize, within: Range<usize>) {
        let Some(first) = self.blocks.get(within.start).filter(|_| !within.is_empty()) else {
            return;
        };
        let to = &draft.parts[part];
        let depth = to.depth + usize::from(is_item(&to.kind));
        let column = to.column() + to.bullet();
        let was = Part::of(self.text, first).column();
        for n in within {
            let moved = Moved {
                depth: depth as isize - first.depth as isize,
                columns: column as isize - was as isize,
                number: None,
            };
            draft.moved.insert(n, moved);
        }
    }

    /// The text without its `bytes`: what is left of the last block joins
    /// the first. The caret stands where they were.
    fn cut(&self, bytes: &Range<usize>) -> Option<Draft> {
        let (from, to) = (self.spot(bytes.start)?, self.spot(bytes.end)?);
        let (a, z) = (from.block, to.block);
        if a == z && is_text(&self.blocks[a].kind) {
            let mut draft = self.draft(a, a);
            draft.parts[0].words_mut().cut(from.letter..to.letter);
            return Some(draft.caret_at(0, from.letter));
        }
        if a == z && bytes.is_empty() {
            return None;
        }
        // A table or code goes whole, or not at all.
        for (n, at) in [(a, bytes.start), (z, bytes.end)] {
            let b = &self.blocks[n];
            let first = b.pieces.first().map_or(b.bytes.start, |p| p.place(0));
            let last = b
                .pieces
                .last()
                .map_or(b.bytes.end, |p| p.place(p.text.len()));
            let whole = (n > a || at <= first) && (n < z || at >= last);
            if b.kind == Kind::Front || !(is_text(&b.kind) || b.kind == Kind::Rule || whole) {
                return None;
            }
        }
        if self.blocks[a..=z].iter().any(|b| b.kind == Kind::Front) {
            return None;
        }
        let mut draft = self.draft(a, z);
        let last = draft.parts.pop().filter(|_| z > a);
        draft.parts.truncate(1);
        if draft.parts.is_empty() {
            draft.parts.push(Part::of(self.text, &self.blocks[a]));
        }
        let first = &mut draft.parts[0];
        if !is_text(&first.kind) {
            *first = first.para();
        }
        let len = first.words().letters.len();
        first.words_mut().cut(from.letter..len);
        if let Some(mut last) = last.filter(|p| is_text(&p.kind)) {
            last.words_mut().cut(0..to.letter);
            self.join(first, last);
        }
        self.keep_hidden(&mut draft);
        // What stood in the items that went.
        let gone = self.blocks[a + 1..=z].iter().filter(|b| is_item(&b.kind));
        if let Some(depth) = gone.map(|b| b.depth).min() {
            self.carry(&mut draft, 0, self.within(z, depth));
        }
        Some(draft.caret_at(0, from.letter))
    }

    /// Puts the words of `last` after those of `first`, whose kind they
    /// take.
    fn join(&self, first: &mut Part, mut last: Part) {
        if first.quotes != last.quotes {
            last.lead = first.rest();
            let rest = first.rest();
            last.words_mut().lead(self.text, &rest);
        }
        if let Kind::Heading(_) = first.kind {
            last.words_mut().one_line(self.text);
        }
        let words = std::mem::take(last.words_mut());
        first.words_mut().append(words);
    }

    /// Lines the page does not show are not deleted with what stands
    /// around them: they follow the first part.
    fn keep_hidden(&self, draft: &mut Draft) {
        let blocks = &self.blocks[draft.blocks.clone()];
        let mut hidden = String::new();
        for pair in blocks.windows(2) {
            let between = &self.text[pair[0].bytes.end..pair[1].bytes.start];
            for line in between.lines() {
                let own = &line[marks(line, pair[0].quotes.min(pair[1].quotes)).len()..];
                if own.contains(|c: char| !c.is_whitespace() && c != '>') {
                    hidden += self.eol();
                    hidden += line;
                }
            }
        }
        draft.parts[0].tail += &hidden;
    }

    // ---- Typing ----

    /// `typed` in place of the text's `bytes`, and what it makes of the
    /// words before it as a step of its own.
    pub fn typed(
        &self,
        bytes: &Range<usize>,
        typed: &str,
        next: Option<&[Style]>,
        step: TextEdit,
    ) -> Vec<Edit> {
        let Some(edit) = self.letters(bytes, typed, next, step) else {
            return vec![];
        };
        if !typed.ends_with([' ', '*', '_', '~', '`', ')', ']', '-']) {
            return vec![edit];
        }
        let text = edit.apply(self.text);
        let after = On {
            text: &text,
            blocks: &edit.blocks,
            read: self.read,
        };
        let made = after.made(edit.selected.end);
        [Some(edit), made].into_iter().flatten().collect()
    }

    /// Letters still being composed in place of the text's `bytes`: they
    /// make nothing of the words before them, and are what is selected.
    pub fn composed(
        &self,
        bytes: &Range<usize>,
        typed: &str,
        next: Option<&[Style]>,
        step: TextEdit,
    ) -> Option<Edit> {
        let at = self.spot(bytes.start)?.letter;
        let mut edit = self.letters(bytes, typed, next, step)?;
        let end = edit.selected.end;
        let b = edit.blocks.iter().find(|b| b.bytes.end >= end)?;
        let p = &b.pieces[0];
        let before = (p.letters().nth(at)).filter(|_| !typed.is_empty());
        edit.selected.start = before.map_or(end, |(_, _, own)| own.start.min(end));
        Some(edit)
    }

    /// The step that typing `typed` is.
    pub fn typing(&self, bytes: &Range<usize>, typed: &str) -> TextEdit {
        let mut letters = typed.chars();
        match (letters.next(), letters.next()) {
            (Some(_), None) if bytes.is_empty() => TextEdit::Type {
                caret: bytes.start + typed.len(),
                starts_word: starts_word(self.text, bytes.start, typed),
            },
            _ => TextEdit::Whole,
        }
    }

    /// `typed` as the letters it is. Without any, the bytes are deleted.
    fn letters(
        &self,
        bytes: &Range<usize>,
        typed: &str,
        next: Option<&[Style]>,
        step: TextEdit,
    ) -> Option<Edit> {
        let first = self.text_spot(bytes.start);
        let mut draft = self.cut(bytes)?;
        let at = draft.from.1;
        // A block begins with a letter.
        let typed = if at == 0 { typed.trim_start() } else { typed };
        if typed.is_empty() && bytes.is_empty() {
            return None;
        }
        // What stands in place of words is styled as they began.
        let over = first.filter(|_| !bytes.is_empty()).and_then(|s| {
            let words = Words::of(self.text, &self.blocks[s.block].pieces[0]);
            Some(words.emphasis(&words.letters.get(s.letter)?.spans))
        });
        let words = draft.parts[0].words_mut();
        let spans = match next.map(<[Style]>::to_vec).or(over) {
            Some(styles) => words.spans_in(at, &styles),
            None => words.spans_at(at),
        };
        let styles = words.emphasis(&spans);
        let letters: Vec<Letter> = typed
            .chars()
            .map(|c| if c == '\t' { ' ' } else { c })
            .map(|c| Letter::typed(c, spans.clone()))
            .collect();
        let end = at + letters.len();
        words.letters.splice(at..at, letters);
        let open = typed.is_empty() || typed.ends_with(char::is_whitespace);
        let next = (open && !styles.is_empty()).then_some(styles);
        let mut edit = self.settled(draft.caret_at(0, end), step, next)?;
        if let TextEdit::Type { caret, .. } = &mut edit.step {
            *caret = edit.selected.end;
        }
        Some(edit)
    }

    /// What the letters before the caret make now that the last is typed:
    /// a block of their paragraph, or a style or link of the words between
    /// them.
    fn made(&self, caret: usize) -> Option<Edit> {
        let at = self.text_spot(caret)?;
        self.made_block(at).or_else(|| self.made_style(at))
    }

    fn made_block(&self, at: Spot) -> Option<Edit> {
        let mut draft = self.draft(at.block, at.block);
        let part = &mut draft.parts[0];
        let typed = &part.words().letters[..at.letter];
        if typed.len() > 7 || typed.iter().any(|l| !l.spans.is_empty()) {
            return None;
        }
        let typed: String = typed.iter().map(Letter::char).collect();
        let whole = part.words().letters.len() == at.letter;
        match (&part.kind, typed.as_str()) {
            (Kind::Item(Item { checked: None, .. }), "[ ] " | "[x] " | "[X] ") => {
                part.marker = format!("{} {typed}", part.marker.trim_end());
                part.kind = item(&part.marker);
            }
            (Kind::Para, "- " | "* " | "+ " | "1. " | "1) ") => {
                part.kind = item(&typed);
                part.marker = typed;
                part.words_mut().cut(0..at.letter);
                part.lead_lines(self.text);
                return self.settled(draft, TextEdit::Whole, None);
            }
            (Kind::Para, "> ") => {
                part.lead += "> ";
                part.quotes += 1;
                part.words_mut().cut(0..at.letter);
                part.lead_lines(self.text);
                return self.settled(draft, TextEdit::Whole, None);
            }
            (Kind::Para, "```") if whole => {
                let raw = format!("```{0}{1}{0}{1}```", self.eol(), part.lead);
                let caret = raw.len() - 3 - part.lead.len() - self.eol().len();
                part.kind = Kind::Code(None);
                part.body = Body::Raw(raw, vec![String::new()]);
                return self.settled(draft.caret_at(0, caret), TextEdit::Whole, None);
            }
            (Kind::Para, "---") if whole => {
                let after = part.para();
                part.kind = Kind::Rule;
                part.body = Body::Raw("---".into(), vec![String::new()]);
                draft.parts.push(after);
                let mut stars = draft.clone().caret_at(1, 0);
                stars.parts[0].body = Body::Raw("***".into(), vec![String::new()]);
                let draft = draft.caret_at(1, 0);
                // Dashes can be front matter where a text begins.
                return (self.settled(draft, TextEdit::Whole, None))
                    .or_else(|| self.settled(stars, TextEdit::Whole, None));
            }
            (Kind::Para, marks) => {
                let level = marks.strip_suffix(' ')?;
                if level.is_empty() || level.len() > 6 || level.contains(|c| c != '#') {
                    return None;
                }
                part.become_heading(self.text, level.len() as u8);
            }
            _ => return None,
        }
        draft.parts[0].words_mut().cut(0..at.letter);
        self.settled(draft, TextEdit::Whole, None)
    }

    fn made_style(&self, at: Spot) -> Option<Edit> {
        let mut draft = self.draft(at.block, at.block);
        let words = draft.parts[0].words_mut();
        let caret = words.make_style(at.letter, &|markdown| self.inline(markdown))?;
        let next = words.emphasis(&words.outside(caret));
        self.settled(draft.caret_at(0, caret), TextEdit::Whole, Some(next))
    }

    /// The words of one line of Markdown, whatever it begins with.
    fn inline(&self, markdown: &str) -> Words {
        let text = format!("x {markdown}");
        let blocks = (self.read)(&text, 0);
        let mut words = Words::of(&text, &blocks[0].pieces[0]).owned(&text);
        words.cut(0..words.letters.len().min(2));
        words
    }

    /// Markdown in place of the text's `bytes`.
    pub fn pasted(&self, bytes: &Range<usize>, markdown: &str) -> Option<Edit> {
        let markdown = markdown.replace("\r\n", "\n").replace('\r', "\n");
        let mut draft = self.cut(bytes)?;
        let at = draft.from.1;
        let empty = draft.parts[0].words().is_empty() && draft.parts[0].kind == Kind::Para;
        if !empty && !markdown.contains('\n') {
            let words = self.inline(&markdown);
            let caret = at + words.letters.len();
            draft.parts[0].words_mut().paste(at, words);
            return self.settled(draft.caret_at(0, caret), TextEdit::Whole, None);
        }
        let blocks = (self.read)(&markdown, markdown.len());
        let blocks: Vec<&Block> = blocks.iter().filter(|b| !is_blank(b)).collect();
        if blocks.is_empty() {
            return None;
        }
        let into = draft.parts[0].clone();
        let mut parts: Vec<Part> = vec![];
        for (n, b) in blocks.iter().enumerate() {
            let mut part = Part::of(&markdown, b);
            // Items go beside the item they are pasted in, the rest into it.
            let beside = is_item(&into.kind) && blocks.iter().all(|b| is_item(&b.kind));
            let (lead, depth) = match is_item(&into.kind) && !beside {
                true => (into.rest(), into.depth + 1),
                false => (into.lead.clone(), into.depth),
            };
            let own = part.lead.clone();
            part.lead = format!("{lead}{own}");
            part.quotes += into.quotes;
            part.depth += depth;
            if n > 0 {
                let gap = &markdown[blocks[n - 1].bytes.end..b.bytes.start];
                let within = marks(&lead, into.quotes).trim_end().to_string();
                let lines = gap.split('\n').count().saturating_sub(2);
                let blank = format!("{}{within}", self.eol());
                part.gap = Some(blank.repeat(lines) + self.eol());
            }
            match &mut part.body {
                Body::Raw(raw, _) => {
                    let line = format!("{}{lead}", self.eol());
                    *raw = raw.replace('\n', &line);
                }
                Body::Words(words) => {
                    *words = std::mem::take(words).owned(&markdown);
                    let after = format!("{lead}{}", " ".repeat(part.marker.len()));
                    words.lead(&markdown, &after);
                }
            }
            part.tail = part.tail.replace('\n', &format!("{}{lead}", self.eol()));
            parts.push(part);
        }
        let mut rest = draft.parts[0].clone();
        let after = rest.words_mut().split_off(at);
        rest.tail.clear();
        // The first paragraph goes on with the words before, and the words
        // after go on with the last.
        if !empty {
            let first = &mut draft.parts[0];
            first.words_mut().cut(at..usize::MAX);
            if parts[0].kind != Kind::Para {
                first.words_mut().trim_break();
            }
            let joins = at > 0 && parts[0].kind == Kind::Para
                || is_item(&first.kind) && alike(&first.kind, &parts[0].kind);
            if joins {
                let joined = parts.remove(0);
                self.join(first, joined);
            } else if at == 0 {
                draft.parts.clear();
            }
        }
        if empty {
            draft.parts.clear();
        }
        draft.parts.extend(parts);
        let last = draft.parts.len() - 1;
        let mut caret = (last, draft.parts[last].words().letters.len());
        if !after.is_empty() || !is_text(&draft.parts[last].kind) {
            rest.body = Body::Words(after);
            if is_text(&draft.parts[last].kind) {
                self.join(&mut draft.parts[last], rest);
            } else {
                rest.become_para();
                rest.words_mut().trim_start();
                draft.parts.push(rest);
                caret = (last + 1, 0);
            }
        }
        self.settled(draft.caret_at(caret.0, caret.1), TextEdit::Whole, None)
    }

    // ---- Enter ----

    pub fn entered(&self, bytes: &Range<usize>, next: Option<&[Style]>) -> Option<Edit> {
        let mut draft = self.cut(bytes)?;
        let at = draft.from.1;
        let block = draft.blocks.start;
        let part = &mut draft.parts[0];
        let is_empty = part.words().is_empty();
        let end = part.words().letters.len();
        if is_empty && bytes.is_empty() {
            return match part.kind {
                Kind::Item(_) => self.outdented(block, true),
                Kind::Para if part.quotes > 0 => self.unquoted(block, None),
                Kind::Heading(_) => self.unmarked(block, None),
                _ => None,
            };
        }
        let styles = match next {
            Some(styles) => styles.to_vec(),
            None => part.words().emphasis(&part.words().spans_at(at)),
        };
        if at == 0 && !is_empty {
            part.words_mut().trim_start();
            let mut above = part.para();
            if is_item(&part.kind) {
                above.marker = unticked(&part.marker);
                above.kind = item(&above.marker);
                let caret = (1, 0);
                let mut own = draft.parts.remove(0);
                own.become_item(&above, true);
                draft.parts = vec![above, own];
                return self.settled(draft.caret_at(caret.0, caret.1), TextEdit::Whole, None);
            }
            draft.parts.insert(0, above);
            return self.settled(draft, TextEdit::Whole, None);
        }
        let mut after = part.para();
        after.body = Body::Words(part.words_mut().split_off(at));
        after.words_mut().trim_start();
        part.words_mut().trim_break();
        if is_item(&part.kind) {
            after.marker = unticked(&part.marker);
            after.become_item(&part.clone(), true);
        }
        // The lines under a heading, or hidden, stay where they were.
        let goes_on = at == end && !matches!(part.kind, Kind::Heading(_)) && !styles.is_empty();
        draft.parts.push(after);
        self.settled(
            draft.caret_at(1, 0),
            TextEdit::Whole,
            goes_on.then_some(styles),
        )
    }

    /// A line broken within its paragraph.
    pub fn broken(&self, bytes: &Range<usize>, next: Option<&[Style]>) -> Option<Edit> {
        let breaks = || {
            let mut draft = self.cut(bytes)?;
            let at = draft.from.1;
            let part = &mut draft.parts[0];
            if at == 0 || matches!(part.kind, Kind::Heading(_)) {
                return None;
            }
            let rest = part.rest();
            let words = part.words_mut();
            let spans = words.spans_at(at);
            let styles = words.emphasis(&spans);
            // Spaces before a break are the break's.
            let from = words.spaces_before(at);
            let after = words.spaces_after(at);
            words.cut(from..after);
            (words.letters).insert(from, Letter::hard_break(self.eol(), &rest, spans));
            let next = next.map(<[Style]>::to_vec).unwrap_or(styles);
            let next = (!next.is_empty()).then_some(next);
            self.settled(draft.caret_at(0, from + 1), TextEdit::Whole, next)
        };
        breaks().or_else(|| self.entered(bytes, next))
    }

    // ---- Deleting ----

    /// Deletes the text's `bytes`, or without any what stands before the
    /// caret, or after it.
    pub fn erased(&self, bytes: &Range<usize>, back: bool, reach: Reach) -> Option<Edit> {
        if !bytes.is_empty() {
            return self.letters(bytes, "", None, TextEdit::Whole);
        }
        let n = self.block_at(bytes.start)?;
        let b = &self.blocks[n];
        if !is_text(&b.kind) {
            return None;
        }
        let p = &b.pieces[0];
        let i = p.at(bytes.start);
        let to = match (back, reach) {
            (true, Reach::Letter) => previous(&p.text, i),
            (true, Reach::Word) => word_left(&p.text, i),
            (false, Reach::Letter) => next(&p.text, i),
            (false, Reach::Word) => word_right(&p.text, i),
        };
        if to != i {
            let (from, to) = (i.min(to), i.max(to));
            // A unit goes whole.
            let (from, to) = (p.past_unit(from, false), p.past_unit(to, true));
            let (from, to) = (Words::index(p, from), Words::index(p, to));
            return self.erased_letters(n, from..to, back, reach);
        }
        match back {
            true => self.erased_start(n, None),
            false if is_blank(b) && n + 1 < self.blocks.len() => self.erased_blank(n),
            false => {
                let next = self.blocks.get(n + 1)?;
                match next.kind {
                    Kind::Table(_) | Kind::Code(_) | Kind::Front => None,
                    _ => self.erased_start(n + 1, Some(bytes.start)),
                }
            }
        }
    }

    fn erased_letters(
        &self,
        n: usize,
        letters: Range<usize>,
        back: bool,
        reach: Reach,
    ) -> Option<Edit> {
        let mut draft = self.draft(n, n);
        let words = draft.parts[0].words_mut();
        let last = if back { letters.start } else { letters.end - 1 };
        let styles = words.emphasis(&words.letters[last].spans);
        words.cut(letters.clone());
        // Spaces alone are no line after a break.
        if letters.start > 0
            && words.letters[letters.start - 1].char() == '\n'
            && words.spaces_after(letters.start) == words.letters.len()
        {
            words.cut(letters.start..usize::MAX);
        }
        // A styled word deleted and typed again is styled again.
        let open = letters.start == 0 || words.letters[letters.start - 1].is_space();
        let next = (open && !styles.is_empty()).then_some(styles);
        let step = match reach {
            Reach::Letter => TextEdit::Erase { caret: 0 },
            Reach::Word => TextEdit::Whole,
        };
        let mut edit = self.settled(draft.caret_at(0, letters.start), step, next)?;
        if let TextEdit::Erase { caret } = &mut edit.step {
            *caret = edit.selected.end;
        }
        Some(edit)
    }

    /// Deletes back from where a block starts. The caret stays with its
    /// words, or at the byte `stays` of the block before.
    fn erased_start(&self, n: usize, stays: Option<usize>) -> Option<Edit> {
        let b = &self.blocks[n];
        let before = n.checked_sub(1).map(|n| &self.blocks[n]);
        match b.kind {
            Kind::Heading(_) => return self.unmarked(n, stays),
            Kind::Item(_) => return self.outdented_from(n, true, stays),
            Kind::Rule => return self.erased_whole(n, stays),
            _ => {}
        }
        if b.quotes > before.map_or(0, |b| b.quotes) {
            return self.unquoted(n, stays);
        }
        let before = before?;
        match before.kind {
            Kind::Front => None,
            Kind::Table(_) | Kind::Code(_) => {
                let p = before.pieces.last()?;
                let at = p.place(p.text.len());
                let blocks = (self.read)(self.text, at);
                Some(Edit {
                    changes: vec![],
                    selected: at..at,
                    step: TextEdit::Whole,
                    next: None,
                    blocks,
                })
            }
            Kind::Rule => self.erased_whole(n - 1, None),
            _ => {
                let mut draft = self.draft(n - 1, n);
                let last = draft.parts.pop()?;
                let caret = draft.parts[0].words().letters.len();
                self.join(&mut draft.parts[0], last);
                self.keep_hidden(&mut draft);
                self.settled(draft.caret_at(0, caret), TextEdit::Whole, None)
            }
        }
    }

    /// Takes a rule out. The caret goes to the block after it, or stays.
    fn erased_whole(&self, n: usize, stays: Option<usize>) -> Option<Edit> {
        let other = match stays {
            Some(_) => n - 1,
            None => n + 1,
        };
        let mut draft = self.draft(n.min(other), n.max(other));
        draft.parts.remove(usize::from(other < n));
        draft.parts[0].gap = None;
        self.keep_hidden(&mut draft);
        let caret = stays.and_then(|at| self.spot(at)).map_or(0, |s| s.letter);
        self.settled(draft.caret_at(0, caret), TextEdit::Whole, None)
    }

    /// Takes the blank line the caret stands on out, before the next block.
    fn erased_blank(&self, n: usize) -> Option<Edit> {
        let next = &self.blocks[n + 1];
        let first = next.pieces.first()?.place(0);
        let from = self.blocks[n].bytes.start;
        let gap = self.text[self.blocks[n].bytes.end..next.bytes.start].to_string();
        if gap.contains(|c: char| !c.is_whitespace() && c != '>') {
            return None;
        }
        let text = self.text[..from].to_string() + &self.text[next.bytes.start..];
        let caret = first - (next.bytes.start - from);
        Some(Edit {
            changes: vec![(from..next.bytes.start, String::new())],
            selected: caret..caret,
            step: TextEdit::Whole,
            next: None,
            blocks: (self.read)(&text, caret),
        })
    }

    /// Where the caret stands once a block changed its kind alone.
    fn in_place(&self, draft: Draft, stays: Option<usize>, at: usize) -> Option<Edit> {
        let step = TextEdit::Whole;
        match stays {
            None => self.settled(draft.caret_at(0, at), step, None),
            Some(byte) => {
                let mut edit = self.settled(draft, step, None)?;
                // It stands before all that changed.
                let text = edit.apply(self.text);
                edit.selected = byte..byte;
                edit.blocks = (self.read)(&text, byte);
                Some(edit)
            }
        }
    }

    /// A heading becomes a paragraph.
    fn unmarked(&self, n: usize, stays: Option<usize>) -> Option<Edit> {
        let mut draft = self.draft(n, n);
        draft.parts[0].become_para();
        self.in_place(draft, stays, 0)
    }

    /// Takes a block out of the innermost quote it stands in.
    fn unquoted(&self, n: usize, stays: Option<usize>) -> Option<Edit> {
        let mut draft = self.draft(n, n);
        let part = &mut draft.parts[0];
        part.quotes -= 1;
        part.depth = match n.checked_sub(1).map(|n| &self.blocks[n]) {
            Some(b) if b.quotes == part.quotes => part.depth.min(b.depth + 1),
            _ => part.depth,
        };
        part.lead = marks(&part.lead, part.quotes).to_string();
        part.lead_lines(self.text);
        // The blank lines of the quote beside it go with its mark.
        let blank = |r: Range<usize>| {
            let own = |c: char| !c.is_whitespace() && c != '>';
            !self.text[r].contains(own)
        };
        let within = marks(&part.lead, part.quotes).trim_end().to_string();
        let between = format!("{0}{within}{0}", self.eol());
        if let Some(before) = n.checked_sub(1).map(|n| self.blocks[n].bytes.end)
            && blank(before..draft.bytes.start)
        {
            draft.bytes.start = before;
            part.gap = Some(between.clone());
        }
        if let Some(after) = self.blocks.get(n + 1).map(|b| b.bytes.start)
            && blank(draft.bytes.end..after)
        {
            draft.bytes.end = after;
            part.tail = between;
        }
        self.in_place(draft, stays, 0)
    }

    // ---- Lists ----

    /// One level out, with what stands in it. At the outermost it becomes a
    /// paragraph when `leaves`.
    fn outdented(&self, n: usize, leaves: bool) -> Option<Edit> {
        self.outdented_from(n, leaves, None)
    }

    fn outdented_from(&self, n: usize, leaves: bool, stays: Option<usize>) -> Option<Edit> {
        let b = &self.blocks[n];
        let within = self.within(n, b.depth);
        let mut draft = self.draft(n, n);
        match self.item_around(n) {
            Some(around) => {
                let around = Part::of(self.text, &self.blocks[around]);
                let part = &mut draft.parts[0];
                part.shift(self.text, around.column() as isize - part.column() as isize);
                part.depth = around.depth;
                part.become_item(&around, true);
            }
            None if leaves => {
                let part = &mut draft.parts[0];
                part.become_para();
                part.lead_lines(self.text);
            }
            None => return None,
        }
        self.carry(&mut draft, 0, within);
        self.in_place(draft, stays, 0)
    }

    /// The item that the block `n` stands in.
    fn item_around(&self, n: usize) -> Option<usize> {
        let b = &self.blocks[n];
        let outer =
            |o: &usize| self.blocks[*o].depth < b.depth || self.blocks[*o].quotes < b.quotes;
        let o = (0..n).rev().find(outer)?;
        let a = &self.blocks[o];
        (is_item(&a.kind) && a.quotes == b.quotes && a.depth + 1 == b.depth).then_some(o)
    }

    /// The items chosen go one level in, or out, with what stands in them.
    pub fn indented(&self, bytes: &Range<usize>, out: bool) -> Option<Edit> {
        let (from, to) = (self.text_spot(bytes.start)?, self.text_spot(bytes.end)?);
        let (a, b) = (from.block, &self.blocks[from.block]);
        if !is_item(&b.kind) {
            return None;
        }
        let list = |o: &&Block| {
            o.quotes == b.quotes && (o.depth > b.depth || o.depth == b.depth && is_item(&o.kind))
        };
        let z = a + self.blocks[a + 1..=to.block]
            .iter()
            .take_while(list)
            .count();
        let mut draft = self.draft(a, z);
        // The item it goes beside, and whether it is the one after it.
        let (like, column, depth) = if out {
            let around = self.item_around(a)?;
            let part = Part::of(self.text, &self.blocks[around]);
            let column = part.column();
            (Some(part), column, b.depth - 1)
        } else {
            let before = (0..a)
                .rev()
                .take_while(|o| self.blocks[*o].quotes == b.quotes);
            let mut inner = None;
            let mut found = None;
            for o in before {
                let other = &self.blocks[o];
                if other.depth <= b.depth {
                    found = (other.depth == b.depth && is_item(&other.kind)).then_some(o);
                    break;
                }
                if inner.is_none() && other.depth == b.depth + 1 && is_item(&other.kind) {
                    inner = Some(o);
                }
            }
            let above = Part::of(self.text, &self.blocks[found?]);
            let inner = inner.map(|o| Part::of(self.text, &self.blocks[o]));
            let column = (inner.as_ref()).map_or(above.column() + above.bullet(), Part::column);
            (inner, column, b.depth + 1)
        };
        let columns = column as isize - draft.parts[0].column() as isize;
        let mut before = like;
        for part in &mut draft.parts {
            let top = part.depth == b.depth;
            part.shift(self.text, columns);
            part.depth = part.depth + depth - b.depth;
            if !top {
                continue;
            }
            match &before {
                Some(like) => part.become_item(like, true),
                // The first of a list of its own.
                None if number(&part.kind).is_some() => {
                    let first = Part {
                        kind: item("1."),
                        ..part.clone()
                    };
                    part.become_item(&first, false);
                }
                None => {}
            }
            part.lead_lines(self.text);
            before = Some(part.clone());
        }
        for n in self.within(z, b.depth) {
            let moved = Moved {
                depth: depth as isize - b.depth as isize,
                columns,
                number: None,
            };
            draft.moved.insert(n, moved);
        }
        draft.from = (0, from.letter);
        draft.to = match to.block > z {
            true => (z - a, draft.parts[z - a].words().letters.len()),
            false => (to.block - a, to.letter),
        };
        self.settled(draft, TextEdit::Whole, None)
    }

    /// Ticks a task's box, or takes the tick away.
    pub fn ticked(&self, n: usize, caret: usize) -> Option<Edit> {
        let b = &self.blocks[n];
        let Kind::Item(Item {
            checked: Some(done),
            marker,
            ..
        }) = &b.kind
        else {
            return None;
        };
        let at = marker.end + self.text[marker.end..].find('[')? + 1;
        let with = if *done { " " } else { "x" };
        let mut edit = Edit {
            changes: vec![(at..at + 1, with.to_string())],
            selected: caret..caret,
            step: TextEdit::Whole,
            next: None,
            blocks: vec![],
        };
        edit.blocks = (self.read)(&edit.apply(self.text), caret);
        Some(edit)
    }

    // ---- Styles and headings ----

    /// Puts a style on the words chosen, or takes it off when all have it.
    pub fn styled(&self, bytes: &Range<usize>, style: &Style) -> Option<Edit> {
        let (from, to) = (self.spot(bytes.start)?, self.spot(bytes.end)?);
        let mut draft = self.draft(from.block, to.block);
        let last = draft.parts.len() - 1;
        let chosen = |n: usize, words: &Words| {
            let len = words.letters.len();
            let start = if n == 0 { from.letter } else { 0 };
            let letters = start..if n == last { to.letter } else { len };
            match self.blocks[from.block + n].pieces.first() {
                Some(piece) => whole(piece, letters),
                None => letters,
            }
        };
        let has = |(n, p): (usize, &Part)| p.words().has_style(chosen(n, p.words()), style);
        let off = draft.parts.iter().enumerate().all(has);
        for (n, part) in draft.parts.iter_mut().enumerate() {
            if is_text(&part.kind) {
                let letters = chosen(n, part.words());
                part.words_mut().set_style(letters, style, !off);
            }
        }
        draft.from = (0, from.letter);
        draft.to = (last, to.letter);
        self.settled(draft, TextEdit::Whole, None)
    }

    /// The styles of what is typed at the caret, `style` turned the other
    /// way.
    pub fn toggled(&self, at: usize, next: Option<&[Style]>, style: &Style) -> Option<Vec<Style>> {
        let mut styles = self.styles(at, next)?;
        match styles.iter().position(|s| s == style) {
            Some(n) => drop(styles.remove(n)),
            None => styles.push(style.clone()),
        }
        Some(styles)
    }

    /// The styles of what is typed at the caret.
    pub fn styles(&self, at: usize, next: Option<&[Style]>) -> Option<Vec<Style>> {
        let spot = self.text_spot(at)?;
        Some(match next {
            Some(next) => next.to_vec(),
            None => {
                let words = Words::of(self.text, &self.blocks[spot.block].pieces[0]);
                words.emphasis(&words.spans_at(spot.letter))
            }
        })
    }

    /// Makes the chosen paragraphs headings of a level, or paragraphs again
    /// when they all are.
    pub fn headed(&self, bytes: &Range<usize>, level: u8) -> Option<Edit> {
        let (from, to) = (self.spot(bytes.start)?, self.spot(bytes.end)?);
        let mut draft = self.draft(from.block, to.block);
        let may = |p: &&mut Part| matches!(p.kind, Kind::Para | Kind::Heading(_));
        let mut parts: Vec<&mut Part> = draft.parts.iter_mut().filter(may).collect();
        if parts.is_empty() {
            return None;
        }
        let off = parts.iter().all(|p| p.kind == Kind::Heading(level));
        for part in &mut parts {
            match off {
                true => part.become_para(),
                false => part.become_heading(self.text, level),
            }
        }
        draft.from = (0, from.letter);
        draft.to = (draft.parts.len() - 1, to.letter);
        self.settled(draft, TextEdit::Whole, None)
    }

    // ---- Writing ----

    /// The edit that makes the text show what `draft` says.
    fn settled(&self, mut draft: Draft, step: TextEdit, next: Option<Vec<Style>>) -> Option<Edit> {
        for part in &mut draft.parts {
            if let Body::Words(words) = &mut part.body {
                words.settle(self.text);
            }
        }
        self.space_apart(&mut draft);
        self.number(&mut draft);
        const FIXES: [Fix; 8] = [
            Fix::Typed,
            Fix::Lines,
            Fix::Breaks,
            Fix::Near,
            Fix::Stars,
            Fix::Shrink,
            Fix::All,
            Fix::Drop,
        ];
        let fixed = |mut draft: Draft, fix: Fix| {
            for part in &mut draft.parts {
                let is_item = is_item(&part.kind);
                if let Body::Words(words) = &mut part.body {
                    words.fix(fix, self.text, is_item, self.eol());
                }
            }
            draft
        };
        let (changes, selected, blocks) = (self.tried(&draft, true))
            .or_else(|| {
                let was = std::mem::replace(&mut draft.apart, (true, true));
                let apart = self.tried(&draft, true);
                if apart.is_none() {
                    draft.apart = was;
                }
                apart
            })
            .or_else(|| {
                let alone = |fix: &Fix| self.tried(&fixed(draft.clone(), *fix), true);
                FIXES.iter().find_map(alone)
            })
            .or_else(|| {
                draft.apart = (true, true);
                let more = |fix: &Fix| {
                    draft = fixed(draft.clone(), *fix);
                    self.tried(&draft, true)
                };
                FIXES.iter().find_map(more)
            })
            .or_else(|| self.tried(&draft, false))?;
        Some(Edit {
            changes,
            selected,
            step,
            next,
            blocks,
        })
    }

    /// Paragraphs that came to stand beside each other are kept apart.
    fn space_apart(&self, draft: &mut Draft) {
        let near = |b: &Block, gap: Range<usize>, p: &Part| {
            let lines = self.text[gap].matches('\n').count();
            lines == 1 && b.quotes == p.quotes && p.kind == Kind::Para
        };
        let (a, z) = (draft.blocks.start, draft.blocks.end);
        let before = a.checked_sub(1).map(|n| &self.blocks[n]);
        let after = self.blocks.get(z);
        let first = &draft.parts[0];
        let last = &draft.parts[draft.parts.len() - 1];
        let is_before = before.is_some_and(|b| {
            matches!(b.kind, Kind::Para | Kind::Item(_))
                && near(b, b.bytes.end..draft.bytes.start.max(b.bytes.end), first)
        });
        let is_after = after.is_some_and(|b| {
            b.kind == Kind::Para && near(b, draft.bytes.end.min(b.bytes.start)..b.bytes.start, last)
        });
        draft.apart = (is_before, is_after);
    }

    /// The draft written, if it then reads as it says. Not `strict`, it is enough that the rest does.
    #[allow(clippy::type_complexity)]
    fn tried(
        &self,
        draft: &Draft,
        strict: bool,
    ) -> Option<(Vec<(Range<usize>, String)>, Range<usize>, Vec<Block>)> {
        let (changes, selected) = self.changes(draft);
        let mut text = self.text.to_string();
        for (r, with) in changes.iter().rev() {
            text.replace_range(r.clone(), with);
        }
        let blocks = (self.read)(&text, selected.end);
        (self.holds(draft, &text, &blocks, &selected, strict))
            .then_some((changes, selected, blocks))
    }

    /// What the draft changes in the text, and what it then selects.
    fn changes(&self, draft: &Draft) -> (Vec<(Range<usize>, String)>, Range<usize>) {
        let eol = self.eol();
        let blank = |a: usize, b: &Part| marks(&b.lead, a.min(b.quotes)).trim_end().to_string();
        let mut out = String::new();
        let (first, last) = (&draft.parts[0], &draft.parts[draft.parts.len() - 1]);
        let before = draft.blocks.start.checked_sub(1);
        if let Some(gap) = &first.gap {
            out += gap;
        } else if draft.apart.0
            && let Some(before) = before
        {
            out += &blank(self.blocks[before].quotes, first);
            out += eol;
        }
        let (mut from, mut to) = (0, 0);
        for (n, part) in draft.parts.iter().enumerate() {
            if n > 0 {
                let above = &draft.parts[n - 1];
                match &part.gap {
                    Some(gap) => out += gap,
                    None => {
                        out += eol;
                        if !(is_item(&above.kind) && is_item(&part.kind)) {
                            out += &blank(above.quotes, part);
                            out += eol;
                        }
                    }
                }
            }
            out += &part.lead;
            out += &part.marker;
            let words = part.write(self.text);
            let at = out.len();
            if !words.text.is_empty()
                && !part.marker.is_empty()
                && !part.marker.ends_with([' ', '\t'])
            {
                out.push(' ');
            }
            if draft.from.0 == n {
                from = at
                    + match draft.from == draft.to {
                        true => words.place(draft.from.1),
                        false => words.start(draft.from.1),
                    };
            }
            if draft.to.0 == n {
                to = at + words.place(draft.to.1);
            }
            out += &words.text;
            out += &part.tail;
        }
        if draft.apart.1
            && let Some(after) = self.blocks.get(draft.blocks.end)
            && draft.bytes.end < after.bytes.start
        {
            out += eol;
            out += &blank(after.quotes, last);
        }
        let start = draft.bytes.start;
        let was = &self.text[draft.bytes.clone()];
        let (r, with) = differs(was, &out);
        let mut changes = vec![(start + r.start..start + r.end, with.to_string())];
        changes.retain(|(r, with)| !(r.is_empty() && with.is_empty()));
        for (n, moved) in &draft.moved {
            self.moves(*n, moved, &mut changes);
        }
        (changes, start + from.min(to)..start + from.max(to))
    }

    fn moves(&self, n: usize, moved: &Moved, changes: &mut Vec<(Range<usize>, String)>) {
        let b = &self.blocks[n];
        let mut at = b.bytes.start;
        for (l, line) in self.text[b.bytes.clone()].split_inclusive('\n').enumerate() {
            let marks = marks(line, b.quotes).len();
            let (space, wide) = indent(&line[marks..]);
            let blank = line[marks..].trim().is_empty();
            if moved.columns != 0 && !blank {
                let wide = " ".repeat(wide.saturating_add_signed(moved.columns));
                changes.push((at + marks..at + marks + space, wide));
            }
            if l == 0
                && let (Some(number), Kind::Item(item)) = (&moved.number, &b.kind)
            {
                changes.push((item.marker.clone(), number.clone()));
            }
            at += line.len();
        }
    }

    /// Whether the text made of a draft shows what it says, and all else
    /// as before.
    fn holds(
        &self,
        draft: &Draft,
        text: &str,
        blocks: &[Block],
        selected: &Range<usize>,
        strict: bool,
    ) -> bool {
        let caret = |b: &Block| b.bytes.start <= selected.end && selected.end <= b.bytes.end;
        let mut new = blocks.iter().filter(|b| !is_blank(b) || caret(b));
        let as_before = |n: usize, b: &Block| {
            let was = &self.blocks[n];
            let depth = draft.moved.get(&n).map_or(0, |m| m.depth);
            let stands =
                was.quotes == b.quotes && was.depth.saturating_add_signed(depth) == b.depth;
            alike(&was.kind, &b.kind)
                && (stands || !strict)
                && (was.pieces.iter().map(|p| &p.text)).eq(b.pieces.iter().map(|p| &p.text))
        };
        let shown = |n: &usize| !is_blank(&self.blocks[*n]);
        let others = |blocks: Range<usize>, new: &mut dyn Iterator<Item = &Block>| {
            (blocks.filter(shown)).all(|n| new.next().is_some_and(|b| as_before(n, b)))
        };
        others(0..draft.blocks.start, &mut new)
            && draft.parts.iter().enumerate().all(|(n, part)| {
                // A blank line is drawn only where the caret is.
                if part.is_blank() && draft.to.0 != n {
                    return true;
                }
                let Some(b) = new.next() else {
                    return false;
                };
                let at = |spot: (usize, usize), byte: usize| {
                    spot.0 != n || Words::index(&b.pieces[0], b.pieces[0].at(byte)) == spot.1
                };
                let shows = match &part.body {
                    Body::Raw(_, texts) => texts.iter().eq(b.pieces.iter().map(|p| &p.text)),
                    Body::Words(words) => {
                        words.shows(&Words::of(text, &b.pieces[0]))
                            && (!strict
                                || at(draft.from, selected.start) && at(draft.to, selected.end))
                    }
                };
                let stands = part.quotes == b.quotes && part.depth == b.depth;
                alike(&part.kind, &b.kind) && (stands || !strict) && shows
            })
            && others(draft.blocks.end..self.blocks.len(), &mut new)
            && new.next().is_none()
    }

    /// Numbers the lists the draft changes. An item goes on being one more
    /// than the one before it, if it was.
    fn number(&self, draft: &mut Draft) {
        let (start, end) = (draft.blocks.start, draft.blocks.end);
        let stands = |n: usize| {
            let b = &self.blocks[n];
            let depth = draft.moved.get(&n).map_or(0, |m| m.depth);
            (&b.kind, b.quotes, b.depth.saturating_add_signed(depth))
        };
        let was: Vec<Stands> = self
            .blocks
            .iter()
            .map(|b| (&b.kind, b.quotes, b.depth))
            .collect();
        // The page as it is to be: the blocks before, the parts, and after.
        let parts = start + draft.parts.len();
        let now: Vec<Stands> = (0..start)
            .map(stands)
            .chain(draft.parts.iter().map(|p| (&p.kind, p.quotes, p.depth)))
            .chain((end..self.blocks.len()).map(stands))
            .collect();
        let blank = |n: usize| {
            n >= start && n < parts && {
                draft.parts[n - start].is_blank() && draft.to.0 != n - start
            }
        };
        let (old_before, before) = (siblings(&was, &|_| false), siblings(&now, &blank));
        let mut numbers: Vec<Option<u64>> = now.iter().map(|b| Some(number(b.0)?.0)).collect();
        let count = |n: usize| number(&self.blocks[n].kind).map_or(0, |n| n.0);
        for n in start..now.len() {
            let Some(own) = numbers[n] else { continue };
            if n < parts {
                let Some(prior) = before[n] else { continue };
                // An item that only changed its words, or was split, keeps
                // its number.
                let as_it_was = (n == start || draft.parts.len() == end - start)
                    && self.blocks[n].depth == now[n].2
                    && number(&self.blocks[n].kind).is_some_and(|(n, _)| n == own);
                let next = (end..self.blocks.len())
                    .find(|n| old_before[*n].is_some_and(|b| (start..end).contains(&b)));
                let same = before[prior].is_some_and(|b| numbers[b] == numbers[prior])
                    || next.is_some_and(|n| Some(count(n)) == numbers[prior]);
                if !as_it_was {
                    numbers[n] = numbers[prior].map(|prior| prior + u64::from(!same));
                }
                continue;
            }
            let old = n - parts + end;
            let Some(prior) = old_before[old].filter(|b| own == count(*b) + 1) else {
                continue;
            };
            numbers[n] = match before[n] {
                Some(prior) => numbers[prior].map(|prior| prior + 1),
                // Its list ended before it. It goes on from what is left
                // of that, or begins as that did.
                None => {
                    let mut left = prior;
                    while left >= start
                        && let Some(before) = old_before[left]
                    {
                        left = before;
                    }
                    Some(count(left) + u64::from(left < start))
                }
            };
        }
        let changed: Vec<(usize, String)> = (start..now.len())
            .filter_map(|n| {
                let (own, end) = number(now[n].0)?;
                let next = numbers[n].filter(|next| *next != own)?;
                Some((n, format!("{next}{end}")))
            })
            .collect();
        for (n, number) in changed {
            if n >= parts {
                draft.moved.entry(n - parts + end).or_default().number = Some(number);
                continue;
            }
            let part = &mut draft.parts[n - start];
            let own = part
                .marker
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .len();
            part.marker.replace_range(..own, &number);
        }
    }
}

/// A block's kind, and the quotes and items it stands in.
type Stands<'a> = (&'a Kind, usize, usize);

/// The letters a style goes on for `letters` to have it: code, a page's
/// link and an address take it whole, and so does a link it reaches into.
fn whole(piece: &Piece, letters: Range<usize>) -> Range<usize> {
    let mut whole = letters.clone();
    for s in &piece.spans {
        let own = Words::index(piece, s.drawn.start)..Words::index(piece, s.drawn.end);
        let apart = match s.style {
            Style::Code => true,
            // One without words of its own between marks.
            Style::Link(_) => s.whole.start + 1 != s.inside.start,
            Style::Picture(_) => true,
            _ => continue,
        };
        let meets = own.start < letters.end && letters.start < own.end;
        let inside = own.start <= letters.start && letters.end <= own.end;
        if meets && (apart || !inside) {
            whole = whole.start.min(own.start)..whole.end.max(own.end);
        }
    }
    whole
}

/// A marker for the item after one: a task not done yet.
fn unticked(marker: &str) -> String {
    marker.replace("[x]", "[ ]").replace("[X]", "[ ]")
}

/// Where two texts differ: the first's bytes, and what the second has
/// there.
fn differs<'a>(was: &str, now: &'a str) -> (Range<usize>, &'a str) {
    let same = |(a, b): &(char, char)| a == b;
    let len = |(c, _): (char, char)| c.len_utf8();
    let head: usize = (was.chars().zip(now.chars()).take_while(same).map(len)).sum();
    let back = was[head..].chars().rev().zip(now[head..].chars().rev());
    let tail: usize = back.take_while(same).map(len).sum();
    (head..was.len() - tail, &now[head..now.len() - tail])
}
