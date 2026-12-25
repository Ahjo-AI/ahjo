//! A change before it is made: blocks as they are to be, written as
//! Markdown, and accepted if the whole text then reads as it says.

use super::super::map::{Block, Item, Kind, Piece, Style, indent, quote_mark};
use super::super::words::{Fix, Words, Written};
use super::{Edit, On, Spot};
use crate::widgets::undo::{TextEdit, same_ends};
use std::collections::BTreeMap;
use std::ops::Range;

/// A place in a part of a draft.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct At {
    pub(super) part: usize,
    pub(super) cell: usize,
    pub(super) letter: usize,
}

/// Code or a table while it is typed in: its texts, and what is written
/// before, between and after them.
#[derive(Clone, Debug)]
pub(super) struct Cells {
    pub(super) between: Vec<String>,
    pub(super) texts: Vec<Words>,
    /// The one an edit is in.
    pub(super) at: usize,
}

#[derive(Clone, Debug)]
pub(super) enum Body {
    Words(Words),
    /// Kept as written, and what its texts show.
    Raw(String, Vec<String>),
    Cells(Cells),
}

/// A block as it is to be.
#[derive(Clone, Debug)]
pub(super) struct Part {
    /// What stands between it and the part before; none, and it is what
    /// parts blocks of their kinds.
    pub(super) gap: Option<String>,
    /// The marks of its quotes, and its indent.
    pub(super) lead: String,
    /// Its bullet, number or `#`s, up to its words.
    pub(super) marker: String,
    pub(super) body: Body,
    /// What follows its words: closing `#`s, or the line under a heading.
    pub(super) tail: String,
    pub(super) kind: Kind,
    pub(super) quotes: usize,
    pub(super) depth: usize,
}

/// What changes of a block after the parts, whose words stay.
#[derive(Clone, Debug, Default)]
pub(super) struct Moved {
    pub(super) depth: isize,
    pub(super) columns: isize,
    pub(super) number: Option<String>,
}

/// What a draft changes in the text, what it then selects, and the blocks.
pub(super) type Tried = (Vec<(Range<usize>, String)>, Range<usize>, Vec<Block>);

/// An edit not yet known to read as it should.
#[derive(Clone, Debug)]
pub(super) struct Draft {
    /// The text's bytes the parts stand in place of, and its blocks.
    pub(super) bytes: Range<usize>,
    pub(super) blocks: Range<usize>,
    pub(super) parts: Vec<Part>,
    /// The selection.
    pub(super) from: At,
    pub(super) to: At,
    pub(super) moved: BTreeMap<usize, Moved>,
    /// A blank line before the parts, and after them.
    pub(super) apart: (bool, bool),
    /// It is about styles, so rather none than one that loses any.
    pub(super) keeps_styles: bool,
}

pub(super) fn is_text(kind: &Kind) -> bool {
    matches!(kind, Kind::Para | Kind::Heading(_) | Kind::Item(_))
}

/// Code or a table: what is chosen of one stays in it.
pub(super) fn has_cells(kind: &Kind) -> bool {
    matches!(kind, Kind::Code(_) | Kind::Table(_))
}

pub(super) fn is_item(kind: &Kind) -> bool {
    matches!(kind, Kind::Item(_))
}

pub(super) fn is_blank(b: &Block) -> bool {
    b.kind == Kind::Para && b.pieces[0].text.is_empty()
}

/// Whether two blocks are of one kind, whatever an item's number is.
pub(super) fn alike(a: &Kind, b: &Kind) -> bool {
    match (a, b) {
        (Kind::Item(a), Kind::Item(b)) => {
            a.checked == b.checked && a.number.is_some() == b.number.is_some()
        }
        _ => a == b,
    }
}

/// The kind of an item with this before its words.
pub(super) fn item(marker: &str) -> Kind {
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
pub(super) fn number(kind: &Kind) -> Option<(u64, char)> {
    let Kind::Item(Item {
        number: Some(n), ..
    }) = kind
    else {
        return None;
    };
    Some((n[..n.len() - 1].parse().ok()?, n.chars().next_back()?))
}

/// How much of `lead` is the marks of `quotes` quotes.
pub(super) fn marks(lead: &str, quotes: usize) -> &str {
    let len = (0..quotes).fold(0, |at, _| at + quote_mark(&lead[at..]).unwrap_or(0));
    &lead[..len]
}

/// `lead` with its indent so many columns further in, or out.
pub(super) fn shifted(lead: &str, quotes: usize, columns: isize) -> String {
    let marks = marks(lead, quotes);
    let (_, wide) = indent(&lead[marks.len()..]);
    format!("{marks}{}", " ".repeat(wide.saturating_add_signed(columns)))
}

impl Part {
    pub(super) fn of(text: &str, b: &Block) -> Part {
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
    pub(super) fn para(&self) -> Part {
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
    pub(super) fn is_blank(&self) -> bool {
        self.kind == Kind::Para && self.words().is_empty()
    }

    /// The same part with its texts to be typed in, `cell` the one an edit
    /// is in.
    pub(super) fn opened(mut self, text: &str, b: &Block, cell: usize) -> Part {
        if !has_cells(&b.kind) {
            return self;
        }
        let mut from = b.bytes.start + self.lead.len();
        let mut between = vec![];
        for p in &b.pieces {
            between.push(text[from..p.bytes.start.max(from)].to_string());
            from = p.bytes.end;
        }
        between.push(text[from..b.bytes.end.max(from)].to_string());
        let texts = b.pieces.iter().map(|p| match b.kind {
            Kind::Code(_) => Words::of_code(text, p),
            _ => Words::of(text, p),
        });
        self.body = Body::Cells(Cells {
            between,
            texts: texts.collect(),
            at: cell,
        });
        self
    }

    /// The words an edit is in.
    pub(super) fn words(&self) -> &Words {
        static NONE: Words = Words::NONE;
        match &self.body {
            Body::Words(w) => w,
            Body::Cells(c) => &c.texts[c.at],
            Body::Raw(..) => &NONE,
        }
    }

    pub(super) fn words_mut(&mut self) -> &mut Words {
        if let Body::Raw(..) = self.body {
            self.body = Body::Words(Words::default());
        }
        match &mut self.body {
            Body::Words(w) => w,
            Body::Cells(c) => &mut c.texts[c.at],
            Body::Raw(..) => unreachable!("made words above"),
        }
    }

    /// All its texts that may be typed in.
    pub(super) fn texts_mut(&mut self) -> &mut [Words] {
        match &mut self.body {
            Body::Words(w) => std::slice::from_mut(w),
            Body::Cells(c) => &mut c.texts,
            Body::Raw(..) => &mut [],
        }
    }

    /// Deletes from one of its places to another; false where that would
    /// take a line the page does not show.
    pub(super) fn clear(&mut self, from: (usize, usize), to: (usize, usize)) -> bool {
        let is_code = matches!(self.kind, Kind::Code(_));
        for (n, words) in self.texts_mut().iter_mut().enumerate() {
            if n < from.0 || n > to.0 {
                continue;
            }
            let len = words.letters.len();
            let start = if n == from.0 { from.1.min(len) } else { 0 };
            let end = if n == to.0 { to.1.min(len) } else { len };
            if is_code && words.hides_lines(start..end) {
                return false;
            }
            match is_code {
                true => words.cut(start..end),
                false => words.erase(start..end),
            }
        }
        true
    }

    /// The columns its indent takes.
    pub(super) fn column(&self) -> usize {
        indent(&self.lead[marks(&self.lead, self.quotes).len()..]).1
    }

    /// How wide its bullet or number is, with the space after it.
    pub(super) fn bullet(&self) -> usize {
        match (&self.kind, self.marker.split_whitespace().next()) {
            (Kind::Item(_), Some(mark)) => mark.len() + 1,
            _ => 0,
        }
    }

    /// What its lines after the first begin with.
    pub(super) fn rest(&self) -> String {
        // The first space after a quote's mark is the mark's.
        let own = match self.lead.ends_with('>') {
            true => " ",
            false => "",
        };
        format!("{}{own}{}", self.lead, " ".repeat(self.bullet()))
    }

    /// Its lines after the first follow it to where it stands now.
    pub(super) fn lead_lines(&mut self, text: &str) {
        let rest = self.rest();
        self.words_mut().lead(text, &rest);
    }

    /// How `other` moves to stand in it when it is an item, beside it
    /// otherwise.
    pub(super) fn takes(&self, other: &Part) -> Moved {
        let depth = self.depth + usize::from(is_item(&self.kind));
        Moved {
            depth: depth as isize - other.depth as isize,
            columns: (self.column() + self.bullet()) as isize - other.column() as isize,
            number: None,
        }
    }

    pub(super) fn shift(&mut self, text: &str, columns: isize) {
        if columns == 0 {
            return;
        }
        let was = self.lead.clone();
        self.lead = shifted(&was, self.quotes, columns);
        let quotes = self.quotes;
        let shift = |raw: &mut String| {
            let mut lines = raw.split('\n');
            let mut moved = lines.next().unwrap_or_default().to_string();
            for line in lines {
                let marks = marks(line, quotes).len();
                let lead = &line[..marks + indent(&line[marks..]).0];
                moved.push('\n');
                moved.push_str(&shifted(lead, quotes, columns));
                moved.push_str(&line[lead.len()..]);
            }
            *raw = moved;
        };
        match &mut self.body {
            Body::Raw(raw, _) => shift(raw),
            Body::Words(_) => self.lead_lines(text),
            Body::Cells(cells) => {
                cells.between.iter_mut().for_each(shift);
                // A line of code begins past the indent.
                if let Kind::Code(_) = self.kind {
                    cells.texts[0].lead(text, &self.lead);
                }
            }
        }
    }

    pub(super) fn become_para(&mut self) {
        self.kind = Kind::Para;
        self.marker.clear();
        self.tail.clear();
    }

    pub(super) fn become_heading(&mut self, text: &str, level: u8) {
        self.kind = Kind::Heading(level);
        self.marker = "#".repeat(level.into()) + " ";
        if self.tail.contains('\n') {
            self.tail.clear();
        }
        self.words_mut().one_line(text);
    }

    /// A heading with nothing left over its line is written with `#`s.
    pub(super) fn underline(&mut self, level: u8) {
        if self.words().is_empty() && self.marker.is_empty() {
            self.marker = "#".repeat(level.into()) + " ";
            let line = self.tail.find('\n').map_or(0, |n| n + 1);
            let end = self.tail[line..].find('\n').map(|n| line + n);
            self.tail.drain(..end.unwrap_or(self.tail.len()));
        }
    }

    /// Its marker as another item of the list of `like`, `after` it.
    pub(super) fn become_item(&mut self, like: &Part, after: bool) {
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

    /// Its Markdown, and where in it each of its texts is.
    pub(super) fn write(&self, text: &str) -> (String, Vec<(usize, Written)>) {
        match &self.body {
            Body::Raw(raw, _) => (raw.clone(), vec![]),
            Body::Words(words) => {
                let written = words.written(text);
                (written.text.clone(), vec![(0, written)])
            }
            Body::Cells(cells) => {
                let mut out = cells.between[0].clone();
                let mut texts = vec![];
                for (words, after) in cells.texts.iter().zip(&cells.between[1..]) {
                    let written = words.written(text);
                    let at = out.len();
                    out += &written.text;
                    out += after;
                    texts.push((at, written));
                }
                (out, texts)
            }
        }
    }
}

impl Draft {
    pub(super) fn caret_at(mut self, part: usize, letter: usize) -> Draft {
        let cell = match &self.parts[part].body {
            Body::Cells(cells) => cells.at,
            _ => 0,
        };
        self.from = At { part, cell, letter };
        self.to = self.from;
        self
    }

    /// Without the spaces its paragraphs begin with, which are drawn
    /// nowhere and may move one into the item before it. None: it has none.
    fn unindented(&self) -> Option<Draft> {
        let mut draft = self.clone();
        let mut any = false;
        for (n, part) in draft.parts.iter_mut().enumerate() {
            let Body::Words(words) = &mut part.body else {
                continue;
            };
            let had = words.letters.len();
            words.trim_start();
            let gone = had - words.letters.len();
            any |= gone > 0 && part.kind == Kind::Para;
            for at in [&mut draft.from, &mut draft.to] {
                if at.part == n {
                    at.letter = at.letter.saturating_sub(gone);
                }
            }
        }
        any.then_some(draft)
    }
}

impl On<'_> {
    /// The blocks `a..=z` as they are, the caret at the first's start.
    pub(super) fn draft(&self, a: usize, z: usize) -> Draft {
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
            from: At::default(),
            to: At::default(),
            moved: BTreeMap::new(),
            apart: (false, false),
            keeps_styles: false,
        }
    }

    /// The block typed in at `at`, the caret there.
    pub(super) fn draft_at(&self, at: Spot) -> Draft {
        self.draft_of(at, at)
    }

    /// The blocks that `from` and `to` are the ends of a choice in, those
    /// two chosen.
    pub(super) fn draft_of(&self, from: Spot, to: Spot) -> Draft {
        let mut draft = self.draft(from.block, to.block);
        let last = to.block - from.block;
        for (part, spot) in [(last, to), (0, from)] {
            draft.parts[part] = self.opened(spot.block, spot.cell);
            if part > 0 {
                let gap = self.blocks[to.block - 1].bytes.end..self.blocks[to.block].bytes.start;
                draft.parts[part].gap = Some(self.text[gap].to_string());
            }
        }
        let at = |part, spot: Spot| At {
            part,
            cell: spot.cell,
            letter: spot.letter,
        };
        (draft.from, draft.to) = (at(0, from), at(last, to));
        draft
    }

    pub(super) fn opened(&self, n: usize, cell: usize) -> Part {
        let b = &self.blocks[n];
        Part::of(self.text, b).opened(self.text, b, cell)
    }

    /// The edit that makes the text show what `draft` says.
    pub(super) fn settled(
        &self,
        mut draft: Draft,
        step: TextEdit,
        next: Option<Vec<Style>>,
    ) -> Option<Edit> {
        for part in &mut draft.parts {
            if let Kind::Heading(level) = part.kind {
                part.underline(level);
            }
            match (&part.kind, &mut part.body) {
                (_, Body::Words(words)) => words.settle(self.text),
                (Kind::Code(_), Body::Cells(cells)) => cells.fence(self.eol(), &part.lead),
                (_, Body::Cells(cells)) => cells.settle(self.text),
                (_, Body::Raw(..)) => {}
            }
        }
        self.space_apart(&mut draft);
        self.number(&mut draft);
        let (changes, selected, blocks) = (self.fitted(draft.clone(), true))
            .or_else(|| self.fitted(draft.unindented()?, true))
            .or_else(|| self.fitted(draft, false))?;
        Some(Edit {
            changes,
            selected,
            step,
            next,
            blocks,
        })
    }

    /// The draft as it is, or fixed until it reads as it says. Not `strict`,
    /// the selection need not be where it was meant, nor a part in the
    /// quotes and items it was meant to be in: a key that does so much is
    /// better than one that does nothing.
    pub(super) fn fitted(&self, mut draft: Draft, strict: bool) -> Option<Tried> {
        const FIXES: [Fix; 7] = [
            Fix::Typed,
            Fix::Lines,
            Fix::Breaks,
            Fix::Near,
            Fix::Stars,
            Fix::Shrink,
            Fix::All,
        ];
        let fixed = |mut draft: Draft, fix: Fix| {
            for part in &mut draft.parts {
                let is_item = is_item(&part.kind);
                match (&part.kind, &mut part.body) {
                    (_, Body::Words(words)) => words.fix(fix, self.text, is_item, self.eol()),
                    (Kind::Table(_), Body::Cells(cells)) => {
                        let changed = cells.texts.iter_mut().filter(|w| w.is_changed());
                        changed.for_each(|w| w.fix(fix, self.text, false, self.eol()));
                    }
                    _ => {}
                }
            }
            draft
        };
        let wide = self.may_part(&draft);
        self.tried(&draft, strict)
            .or_else(|| {
                let was = std::mem::replace(&mut draft.apart, wide);
                let apart = self.tried(&draft, strict);
                if apart.is_none() {
                    draft.apart = was;
                }
                apart
            })
            .or_else(|| {
                let alone = |fix: &Fix| self.tried(&fixed(draft.clone(), *fix), strict);
                FIXES.iter().find_map(alone)
            })
            .or_else(|| {
                draft.apart = wide;
                let drops = !draft.keeps_styles;
                let bare = drops.then(|| fixed(draft.clone(), Fix::Drop));
                let mut more = |fix: &Fix| {
                    draft = fixed(draft.clone(), *fix);
                    self.tried(&draft, strict)
                };
                // A style that cannot be written goes before all are
                // written another way for it.
                (FIXES.iter().find_map(&mut more))
                    .or_else(|| self.tried(&bare?, strict))
                    .or_else(|| drops.then(|| more(&Fix::Drop))?)
            })
    }

    /// Where a blank line may help: where there is none, and not between
    /// two items.
    fn may_part(&self, draft: &Draft) -> (bool, bool) {
        let (a, z) = (draft.blocks.start, draft.blocks.end);
        let may = |b: &Block, p: &Part, gap: Range<usize>| {
            let is_parted = self.text[gap].matches('\n').count() > 1;
            !is_parted && !(is_item(&b.kind) && is_item(&p.kind))
        };
        let before = a.checked_sub(1).map(|n| &self.blocks[n]);
        let is_before = before.is_some_and(|b| {
            let start = draft.bytes.start.max(b.bytes.end);
            may(b, &draft.parts[0], b.bytes.end..start)
        });
        let is_after = self.blocks.get(z).is_some_and(|b| {
            let end = draft.bytes.end.min(b.bytes.start);
            may(b, &draft.parts[draft.parts.len() - 1], end..b.bytes.start)
        });
        (is_before, is_after)
    }

    /// Paragraphs that came to stand beside each other are kept apart.
    pub(super) fn space_apart(&self, draft: &mut Draft) {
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

    /// The draft written, if it then reads as it says.
    pub(super) fn tried(&self, draft: &Draft, strict: bool) -> Option<Tried> {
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
    pub(super) fn changes(&self, draft: &Draft) -> (Vec<(Range<usize>, String)>, Range<usize>) {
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
            let (words, texts) = part.write(self.text);
            let is_parted = part.marker.is_empty() || part.marker.ends_with([' ', '\t']);
            if !words.is_empty() && !is_parted {
                out.push(' ');
            }
            let (at, is_caret) = (out.len(), draft.from == draft.to);
            if draft.from.part == n
                && let Some((text, words)) = texts.get(draft.from.cell)
            {
                from = at
                    + text
                    + match is_caret {
                        true => words.place(draft.from.letter),
                        false => words.start(draft.from.letter),
                    };
            }
            if draft.to.part == n
                && let Some((text, words)) = texts.get(draft.to.cell)
            {
                to = at + text + words.place(draft.to.letter);
            }
            out += &words;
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
        let mut changes = vec![(start + r.start..start + r.end, with)];
        changes.retain(|(r, with)| !(r.is_empty() && with.is_empty()));
        for (n, moved) in &draft.moved {
            self.moves(*n, moved, &mut changes);
        }
        (changes, start + from.min(to)..start + from.max(to))
    }

    pub(super) fn moves(&self, n: usize, moved: &Moved, changes: &mut Vec<(Range<usize>, String)>) {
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
    pub(super) fn holds(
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
                && stands
                && (was.pieces.iter().map(|p| &p.text)).eq(b.pieces.iter().map(|p| &p.text))
        };
        let shown = |n: &usize| !is_blank(&self.blocks[*n]);
        let others = |blocks: Range<usize>, new: &mut dyn Iterator<Item = &Block>| {
            (blocks.filter(shown)).all(|n| new.next().is_some_and(|b| as_before(n, b)))
        };
        others(0..draft.blocks.start, &mut new)
            && draft.parts.iter().enumerate().all(|(n, part)| {
                // A blank line is drawn only where the caret is.
                if part.is_blank() && draft.to.part != n {
                    return true;
                }
                let Some(b) = new.next() else {
                    return false;
                };
                let at = |at: At, byte: usize| {
                    let is_there = |p: &Piece| Words::index(p, p.at(byte)) == at.letter;
                    at.part != n || b.pieces.get(at.cell).is_some_and(is_there)
                };
                let selects =
                    || !strict || at(draft.from, selected.start) && at(draft.to, selected.end);
                let shows = match &part.body {
                    Body::Raw(_, texts) => {
                        // All spaces are drawn only where the caret is.
                        let solid = |text: &str| match b.kind {
                            Kind::Code(_) => text.to_string(),
                            _ => text
                                .split(' ')
                                .filter(|w| !w.is_empty())
                                .collect::<Vec<_>>()
                                .join(" "),
                        };
                        let drawn = b.pieces.iter().map(|p| solid(&p.text));
                        texts.iter().map(|t| solid(t)).eq(drawn)
                    }
                    Body::Words(words) => words.shows(&Words::of(text, &b.pieces[0])) && selects(),
                    Body::Cells(cells) => {
                        let shows = |(words, p): (&Words, &Piece)| match b.kind {
                            Kind::Code(_) => words.is_drawn_as(&p.text),
                            _ => words.shows(&Words::of(text, p)),
                        };
                        cells.texts.len() == b.pieces.len()
                            && cells.texts.iter().zip(&b.pieces).all(shows)
                            && selects()
                    }
                };
                let stands = part.quotes == b.quotes && part.depth == b.depth;
                alike(&part.kind, &b.kind) && (stands || !strict) && shows
            })
            && others(draft.blocks.end..self.blocks.len(), &mut new)
            && new.next().is_none()
    }
}

/// The bytes of a text that another has something else in place of, and
/// what that is.
pub(super) fn differs(was: &str, now: &str) -> (Range<usize>, String) {
    let (head, tail) = same_ends(was, now);
    let with = now[head..now.len() - tail].to_string();
    (head..was.len() - tail, with)
}
