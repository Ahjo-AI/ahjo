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
//! What only lists, code, tables or units do is in the modules of those names.
//! Front matter is not typed in; an edit there is none.

mod code;
mod draft;
mod list;
mod table;
mod unit;

use draft::{At, Body, Cells, Draft, Moved, Part};
use draft::{alike, differs, has_cells, is_blank, is_item, is_text, item, marks, number};
use list::unticked;
use unit::is_picture;

use super::super::typing::{next, previous, word_left, word_right};
use super::super::undo::{TextEdit, starts_word};
use super::map::{Block, Is, Item, Kind, Piece, Stretch, Style, indent};
use super::words::{Letter, Words};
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

/// A place in a block: which of its texts, and how many letters of that
/// stand before it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Spot {
    block: usize,
    cell: usize,
    letter: usize,
}

impl<'a> On<'a> {
    pub fn eol(&self) -> &'static str {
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
        let b = &self.blocks[block];
        if !is_text(&b.kind) && !has_cells(&b.kind) {
            return Some(Spot {
                block,
                cell: 0,
                letter: 0,
            });
        }
        let after = b.pieces.partition_point(|p| p.bytes.start <= byte);
        let cell = after.saturating_sub(1);
        let p = &b.pieces[cell];
        Some(Spot {
            block,
            cell,
            letter: Words::index(p, p.at(byte)),
        })
    }

    /// The caret's place, where it may be typed at.
    fn text_spot(&self, byte: usize) -> Option<Spot> {
        let may = |s: &Spot| {
            let kind = &self.blocks[s.block].kind;
            is_text(kind) || has_cells(kind)
        };
        self.spot(byte).filter(may)
    }

    /// An edit that changes nothing but what is selected.
    fn select(&self, bytes: Range<usize>) -> Edit {
        Edit {
            changes: vec![],
            blocks: (self.read)(self.text, bytes.end),
            selected: bytes,
            step: TextEdit::Whole,
            next: None,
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
        let moved = draft.parts[part].takes(&Part::of(self.text, first));
        (draft.moved).extend(within.map(|n| (n, moved.clone())));
    }

    /// The text without its `bytes`: what is left of the last block joins
    /// the first. Code and a table that are chosen in part keep the rest of
    /// theirs as the block it is, and nothing joins them. The caret stands
    /// where the bytes were.
    fn cut(&self, bytes: &Range<usize>) -> Option<Draft> {
        let (from, to) = (self.spot(bytes.start)?, self.spot(bytes.end)?);
        let (a, z) = (from.block, to.block);
        let kind = &self.blocks[a].kind;
        let is_one = from.cell == to.cell || matches!(kind, Kind::Code(_));
        if a == z && (is_text(kind) || has_cells(kind) && is_one) {
            let mut draft = self.draft_at(from);
            let kept = draft.parts[0].clear((from.cell, from.letter), (to.cell, to.letter));
            return kept.then_some(draft);
        }
        if a == z && bytes.is_empty() {
            return None;
        }
        let is_whole = |n: usize| {
            let b = &self.blocks[n];
            let first = b.pieces.first().map_or(b.bytes.start, |p| p.place(0));
            let last = (b.pieces.last()).map_or(b.bytes.end, |p| p.place(p.text.len()));
            (n > a || bytes.start <= first) && (n < z || bytes.end >= last)
        };
        for (n, b) in (a..).zip(&self.blocks[a..=z]) {
            let hides = || is_whole(n) && !b.left_out(self.text).is_empty();
            if b.kind == Kind::Front || hides() {
                return None;
            }
        }
        let is_part = |n: usize| has_cells(&self.blocks[n].kind) && !is_whole(n);
        let mut draft = self.draft(a, z);
        draft.parts.truncate(1);
        let first = &mut draft.parts[0];
        let until = if a == z {
            (to.cell, to.letter)
        } else {
            (usize::MAX, usize::MAX)
        };
        if is_part(a) {
            *first = self.opened(a, from.cell);
            if !first.clear((from.cell, from.letter), until) {
                return None;
            }
        } else if is_text(&first.kind) {
            first.words_mut().cut(from.letter..usize::MAX);
        } else {
            *first = first.para();
        }
        let mut stays = false;
        if z > a && is_part(z) {
            let mut last = self.opened(z, to.cell);
            if !last.clear((0, 0), (to.cell, to.letter)) {
                return None;
            }
            draft.parts.push(last);
            stays = true;
        } else if z > a && is_text(&self.blocks[z].kind) {
            let mut last = Part::of(self.text, &self.blocks[z]);
            last.words_mut().cut(0..to.letter);
            if !is_part(a) {
                self.join(&mut draft.parts[0], last);
            } else if !last.words().is_empty() {
                last.words_mut().trim_start();
                draft.parts.push(last);
                stays = true;
            }
        }
        self.keep_hidden(&mut draft);
        // What stood in the items that went, what is left of the last block
        // with it.
        let went = a + 1..z + usize::from(!stays);
        let gone = (self.blocks.get(went).into_iter().flatten()).filter(|b| is_item(&b.kind));
        if let Some(depth) = gone.map(|b| b.depth).min() {
            let within = self.within(z, depth);
            if !stays {
                self.carry(&mut draft, 0, within);
            } else if self.blocks[z].depth > depth {
                let moved = draft.parts[0].takes(&draft.parts[1]);
                let last = &mut draft.parts[1];
                last.depth = last.depth.saturating_add_signed(moved.depth);
                last.shift(self.text, moved.columns);
                draft.moved.extend(within.map(|n| (n, moved.clone())));
            }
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
        draft.parts[0].tail += &self.hidden_among(draft.blocks.clone());
    }

    fn hidden_among(&self, blocks: Range<usize>) -> String {
        let blocks = &self.blocks[blocks];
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
        hidden
    }

    /// An edit in place of a choice that ends inside code or a table: what
    /// is chosen goes first, for nothing joins across their edges. At a
    /// rule it is made in a paragraph after it. Nothing for any other place.
    fn in_place_of(
        &self,
        bytes: &Range<usize>,
        then: impl Fn(&On, &Range<usize>) -> Option<Edit>,
    ) -> Option<Edit> {
        let (from, to) = (self.spot(bytes.start)?, self.spot(bytes.end)?);
        let has_cells = |s: Spot| has_cells(&self.blocks[s.block].kind);
        let is_across = from.block != to.block || from.cell != to.cell;
        let erased = if bytes.is_empty() {
            self.entered_unit(from, to, bytes)?
        } else if is_across && (has_cells(from) || has_cells(to)) {
            self.letters(bytes, "", None, TextEdit::Whole)?
        } else {
            return None;
        };
        let text = erased.apply(self.text);
        let on = On {
            text: &text,
            blocks: &erased.blocks,
            read: self.read,
        };
        let edit = then(&on, &erased.selected)?;
        let now = edit.apply(&text);
        Some(Edit {
            changes: vec![differs(self.text, &now)],
            step: TextEdit::Whole,
            ..edit
        })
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
        let mut edit = self.letters(bytes, typed, next, step)?;
        let end = edit.selected.end;
        let b = edit.blocks.iter().find(|b| b.bytes.end >= end)?;
        let p = b.pieces.iter().rfind(|p| p.bytes.start <= end)?;
        if let Some(before) = typed.chars().count().checked_sub(1) {
            let last = Words::index(p, p.at(end)).checked_sub(1)?;
            let first = Words::bytes_of(p, last.saturating_sub(before));
            edit.selected.start = first.map_or(end, |own| own.start.min(end));
        }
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
        if !typed.is_empty() {
            let then = |on: &On, at: &Range<usize>| on.letters(at, typed, next, step);
            if let Some(edit) = self.in_place_of(bytes, then) {
                return Some(edit);
            }
        }
        let first = self.text_spot(bytes.start);
        let mut draft = self.cut(bytes)?;
        let at = draft.from.letter;
        let is_code = matches!(draft.parts[0].kind, Kind::Code(_));
        // A block begins with a letter.
        let typed = match at == 0 && !is_code {
            true => typed.trim_start(),
            false => typed,
        };
        // Code has no styles.
        let next = next.filter(|_| !is_code);
        if typed.is_empty() && bytes.is_empty() {
            return None;
        }
        // What stands in place of words is styled as they began.
        let over = first
            .filter(|_| !bytes.is_empty() && !is_code)
            .and_then(|s| {
                let words = Words::of(self.text, &self.blocks[s.block].pieces[s.cell]);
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
        match self.blocks[at.block].kind {
            Kind::Code(_) => None,
            Kind::Table(_) => self.made_style(at),
            _ => self.made_block(at).or_else(|| self.made_style(at)),
        }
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
                let line = format!("{}{}", self.eol(), part.lead);
                part.kind = Kind::Code(None);
                part.body = Body::Cells(Cells {
                    between: vec![format!("```{line}"), format!("{line}```")],
                    texts: vec![Words::default()],
                    at: 0,
                });
                return self.settled(draft, TextEdit::Whole, None);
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
        let mut draft = self.draft_at(at);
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
        if let Some(edit) = self.in_place_of(bytes, |on, at| on.pasted(at, &markdown)) {
            return Some(edit);
        }
        let mut draft = self.cut(bytes)?;
        match draft.parts[0].kind {
            Kind::Code(_) => return self.pasted_code(draft, &markdown),
            Kind::Table(_) => return self.pasted_cell(draft, &markdown),
            _ => {}
        }
        let at = draft.from.letter;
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
        // Items go beside the item they are pasted in, the rest into it, or
        // above it where they come before its words.
        let beside = is_item(&into.kind) && blocks.iter().all(|b| is_item(&b.kind));
        // Code pasted in an item without words is in the item.
        let bare = into.words().is_empty() && is_item(&into.kind) && has_cells(&blocks[0].kind);
        let above = is_item(&into.kind) && !beside && !bare && at == 0;
        let above = above && blocks[0].kind != Kind::Para;
        for (n, b) in blocks.iter().enumerate() {
            let mut part = Part::of(&markdown, b);
            let (lead, depth) = match is_item(&into.kind) && !beside && !above {
                true => (into.rest(), into.depth + 1),
                false => (into.lead.clone(), into.depth),
            };
            let own = part.lead.clone();
            // The first space after a quote's mark is the mark's.
            let space = if lead.ends_with('>') { " " } else { "" };
            part.lead = format!("{lead}{space}{own}");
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
                Body::Cells(_) => unreachable!("no part here was opened"),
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
            let joins = (at > 0 || is_item(&first.kind)) && parts[0].kind == Kind::Para
                || is_item(&first.kind) && alike(&first.kind, &parts[0].kind);
            if joins {
                let joined = parts.remove(0);
                self.join(first, joined);
            } else if bare {
                // An item that begins with a blank line holds nothing.
                parts[0].gap = Some(self.eol().into());
            } else if at == 0 {
                draft.parts.clear();
            }
        }
        if empty {
            draft.parts.clear();
        }
        if draft.parts.is_empty()
            && let Some(first) = parts.first_mut()
        {
            first.tail += &self.hidden_among(draft.blocks.clone());
        }
        draft.parts.extend(parts);
        let last = draft.parts.len() - 1;
        let mut caret = (last, draft.parts[last].words().letters.len());
        if above {
            if !after.is_empty() {
                rest.body = Body::Words(after);
                draft.parts.push(rest);
            }
        } else if !after.is_empty() || !is_text(&draft.parts[last].kind) {
            rest.body = Body::Words(after);
            if is_text(&draft.parts[last].kind) {
                self.join(&mut draft.parts[last], rest);
            } else {
                rest.become_para();
                if is_item(&into.kind) {
                    (rest.lead, rest.depth) = (into.rest(), into.depth + 1);
                }
                rest.words_mut().trim_start();
                draft.parts.push(rest);
                caret = (last + 1, 0);
            }
        }
        self.settled(draft.caret_at(caret.0, caret.1), TextEdit::Whole, None)
    }

    // ---- Enter ----

    pub fn entered(&self, bytes: &Range<usize>, next: Option<&[Style]>) -> Option<Edit> {
        let (from, to) = (self.spot(bytes.start)?, self.spot(bytes.end)?);
        if let Some(edit) = self.entered_unit(from, to, bytes) {
            return Some(edit);
        }
        if from.block == to.block && matches!(self.blocks[to.block].kind, Kind::Table(_)) {
            return self.entered_cell(to);
        }
        if let Some(edit) = self.in_place_of(bytes, |on, at| on.entered(at, next)) {
            return Some(edit);
        }
        let mut draft = self.cut(bytes)?;
        let at = draft.from.letter;
        match draft.parts[0].kind {
            Kind::Code(_) => return self.entered_code(draft),
            Kind::Table(_) => return self.settled(draft, TextEdit::Whole, None),
            _ => {}
        }
        let block = draft.blocks.start;
        let part = &mut draft.parts[0];
        let is_empty = part.words().is_empty();
        let end = part.words().letters.len();
        if is_empty && bytes.is_empty() {
            return match part.kind {
                Kind::Item(_) => self.outdented(block, true, None),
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
        let (from, to) = (self.spot(bytes.start)?, self.spot(bytes.end)?);
        if from.block == to.block && matches!(self.blocks[to.block].kind, Kind::Table(_)) {
            return self.entered_cell(to);
        }
        if let Some(edit) = self.in_place_of(bytes, |on, at| on.broken(at, next)) {
            return Some(edit);
        }
        let breaks = || {
            let mut draft = self.cut(bytes)?;
            let at = draft.from.letter;
            let part = &mut draft.parts[0];
            if at == 0 || !matches!(part.kind, Kind::Para | Kind::Item(_)) {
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
            return match self.rule_at(bytes) {
                Some(n) => self.erased_rule(n, back),
                None => self.letters(bytes, "", None, TextEdit::Whole),
            };
        }
        let n = self.block_at(bytes.start)?;
        let b = &self.blocks[n];
        match b.kind {
            Kind::Front => return None,
            Kind::Rule => return Some(self.select(b.bytes.clone())),
            _ => {}
        }
        let at = self.spot(bytes.start)?;
        let p = &b.pieces[at.cell];
        let i = p.at(bytes.start);
        let to = match (back, reach) {
            (true, Reach::Letter) => previous(&p.text, i),
            (true, Reach::Word) => word_left(&p.text, i),
            (false, Reach::Letter) => next(&p.text, i),
            (false, Reach::Word) => word_right(&p.text, i),
        };
        if to != i {
            let (from, to) = (i.min(to), i.max(to));
            // A unit goes whole, and is chosen first.
            let (from, to) = (p.past_unit(from, false), p.past_unit(to, true));
            let unit = |s: &&Stretch| s.is == Is::Unit && s.drawn == (from..to);
            if let Some(unit) = p.stretches.iter().find(unit) {
                return Some(self.select(unit.bytes.clone()));
            }
            let (from, to) = (Words::index(p, from), Words::index(p, to));
            return self.erased_letters(at, from..to, back, reach);
        }
        let is_last = at.cell + 1 == b.pieces.len();
        match (&b.kind, back) {
            (Kind::Code(_), true) if p.text.is_empty() => self.unfenced(n, None),
            (Kind::Code(_) | Kind::Table(_), true) => None,
            (_, true) => self.erased_start(n, None),
            (Kind::Table(_), false) if !is_last => None,
            _ if is_blank(b) && n + 1 < self.blocks.len() => self.erased_blank(n),
            _ => {
                let next = self.blocks.get(n + 1)?;
                let stays = Some(bytes.start);
                match next.kind {
                    Kind::Code(_) if next.pieces[0].text.is_empty() => self.unfenced(n + 1, stays),
                    Kind::Table(_) | Kind::Code(_) | Kind::Front => None,
                    _ => self.erased_start(n + 1, stays),
                }
            }
        }
    }

    fn erased_letters(
        &self,
        at: Spot,
        letters: Range<usize>,
        back: bool,
        reach: Reach,
    ) -> Option<Edit> {
        let mut draft = self.draft_at(at);
        let is_code = matches!(draft.parts[0].kind, Kind::Code(_));
        let words = draft.parts[0].words_mut();
        if is_code && words.hides_lines(letters.clone()) {
            return None;
        }
        let last = if back { letters.start } else { letters.end - 1 };
        let styles = words.emphasis(&words.letters[last].spans);
        match is_code {
            true => words.cut(letters.clone()),
            false => words.erase(letters.clone()),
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
            Kind::Item(_) => return self.outdented(n, true, stays),
            Kind::Rule => return Some(self.select(b.bytes.clone())),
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
                Some(self.select(at..at))
            }
            Kind::Rule => Some(self.select(before.bytes.clone())),
            _ if stays.is_none() && is_picture(before) => {
                Some(self.select(before.pieces[0].span()?))
            }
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
        // Within an item it stands as far in as its quote did.
        let marks_left = marks(&part.lead, part.quotes).len();
        let space = match part.depth {
            0 => 0,
            _ => indent(&part.lead[marks_left..]).0,
        };
        part.lead.truncate(marks_left + space);
        part.lead_lines(self.text);
        // The blank lines of the quote beside it go with its mark.
        let blank = |r: Range<usize>| {
            let lines = &self.text[r];
            let own = |c: char| !c.is_whitespace() && c != '>';
            let is_apart = !lines.contains('>') && lines.matches('\n').count() > 1;
            !lines.contains(own) && !is_apart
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

    // ---- Styles and headings ----

    /// Puts a style on the words chosen, or takes it off when all have it.
    pub fn styled(&self, bytes: &Range<usize>, style: &Style) -> Option<Edit> {
        let (from, to) = (self.spot(bytes.start)?, self.spot(bytes.end)?);
        let mut draft = self.draft_of(from, to);
        let last = draft.parts.len() - 1;
        for n in 1..last {
            let part = std::mem::replace(&mut draft.parts[n], self.opened(from.block + n, 0));
            draft.parts[n].gap = part.gap;
        }
        // The letters chosen of each text.
        let mut chosen = vec![];
        for (n, part) in draft.parts.iter_mut().enumerate() {
            if let Kind::Code(_) = part.kind {
                continue;
            }
            for (cell, words) in part.texts_mut().iter().enumerate() {
                let (first, end) = ((0, from.cell), (last, to.cell));
                if (n, cell) < first || (n, cell) > end {
                    continue;
                }
                let start = if (n, cell) == first { from.letter } else { 0 };
                let to = match (n, cell) == end {
                    true => to.letter,
                    false => words.letters.len(),
                };
                let piece = &self.blocks[from.block + n].pieces[cell];
                chosen.push((n, cell, whole(piece, start..to)));
            }
        }
        if chosen.is_empty() {
            return None;
        }
        let has = |(n, cell, letters): &(usize, usize, Range<usize>)| {
            let part = &mut draft.parts[*n];
            part.texts_mut()[*cell].has_style(letters.clone(), style)
        };
        let off = chosen.iter().all(has);
        for (n, cell, letters) in chosen {
            draft.parts[n].texts_mut()[cell].set_style(letters, style, !off);
        }
        draft.keeps_styles = true;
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
        if let Kind::Code(_) = self.blocks[spot.block].kind {
            return None;
        }
        Some(match next {
            Some(next) => next.to_vec(),
            None => {
                let words = Words::of(self.text, &self.blocks[spot.block].pieces[spot.cell]);
                words.emphasis(&words.spans_at(spot.letter))
            }
        })
    }

    /// Makes the chosen paragraphs headings of a level, or paragraphs again
    /// when they all are.
    pub fn headed(&self, bytes: &Range<usize>, level: u8) -> Option<Edit> {
        let (from, to) = (self.spot(bytes.start)?, self.spot(bytes.end)?);
        let mut draft = self.draft_of(from, to);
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
        self.settled(draft, TextEdit::Whole, None)
    }
}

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
