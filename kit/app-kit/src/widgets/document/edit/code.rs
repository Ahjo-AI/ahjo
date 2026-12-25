//! Code: its letters are written as they are, and it keeps its fences
//! around them.

use super::super::map::{Block, Kind, fence};
use super::super::words::Letter;
use super::{Cells, Draft, Edit, On, Spot, marks};
use crate::widgets::undo::TextEdit;

/// What Tab puts before a line.
const STEP: usize = 2;

impl Cells {
    /// Its fences hold its lines: the first line has one to stand on, and
    /// none closes the code.
    pub(super) fn fence(&mut self, eol: &str, lead: &str) {
        let words = &self.texts[0];
        if !words.is_empty() && !self.between[0].contains('\n') {
            self.between[0] += eol;
            self.between[0] += lead;
        }
        let Some(open) = fence(self.between[0].lines().next().unwrap_or_default()) else {
            return;
        };
        let (mark, len) = (open.mark, open.len);
        let text = words.drawn();
        let closing = (text.lines().filter_map(fence))
            .filter(|f| f.mark == mark && f.len >= len && f.info.is_empty())
            .map(|f| f.len)
            .max();
        let Some(longest) = closing else {
            return;
        };
        let mark = char::from(mark);
        let lengthen = |line: &mut String, from: usize| {
            let Some(at) = line[from..].find(mark).map(|at| from + at) else {
                return;
            };
            let len = line[at..].chars().take_while(|c| *c == mark).count();
            line.insert_str(
                at,
                &mark.to_string().repeat((longest + 1).saturating_sub(len)),
            );
        };
        lengthen(&mut self.between[0], 0);
        let last = &mut self.between[1];
        let line = last.rfind('\n').map_or(last.len(), |n| n + 1);
        lengthen(last, line);
    }
}

impl On<'_> {
    /// A new line, as far in as the one before.
    pub(super) fn entered_code(&self, mut draft: Draft) -> Option<Edit> {
        let at = draft.from.letter;
        let lead = draft.parts[0].lead.clone();
        let words = draft.parts[0].words_mut();
        let from = words.line_start(at);
        let inset = words.letters[from..at].iter().take_while(|l| l.is_inset());
        let mut line = vec![Letter::line(self.eol(), &lead)];
        line.extend(inset.map(|l| l.again(self.text)));
        let caret = at + line.len();
        words.letters.splice(at..at, line);
        self.settled(draft.caret_at(0, caret), TextEdit::Whole, None)
    }

    /// Text as it is, not read as Markdown.
    pub(super) fn pasted_code(&self, mut draft: Draft, text: &str) -> Option<Edit> {
        let at = draft.from.letter;
        let lead = draft.parts[0].lead.clone();
        let letter = |c: char| match c {
            '\n' => Letter::line(self.eol(), &lead),
            '\t' => Letter::tab(),
            c => Letter::typed(c, vec![]),
        };
        let letters: Vec<Letter> = text.chars().map(letter).collect();
        let caret = at + letters.len();
        draft.parts[0].words_mut().letters.splice(at..at, letters);
        self.settled(draft.caret_at(0, caret), TextEdit::Whole, None)
    }

    /// The lines chosen, or the caret's, two spaces in or out.
    pub(super) fn indented_code(&self, from: Spot, to: Spot, out: bool) -> Option<Edit> {
        if from.block != to.block {
            return None;
        }
        let mut draft = self.draft_of(from, to);
        let is_caret = from == to;
        let words = draft.parts[0].words_mut();
        if is_caret && !out {
            let at = from.letter;
            words
                .letters
                .splice(at..at, vec![Letter::typed(' ', vec![]); STEP]);
            return self.settled(draft.caret_at(0, at + STEP), TextEdit::Whole, None);
        }
        let first = words.line_start(from.letter);
        // A choice that ends at a line's start does not reach into it.
        let last = match !is_caret && words.line_start(to.letter) == to.letter {
            true => to.letter - 1,
            false => to.letter,
        };
        let starts: Vec<usize> = (first..=last)
            .filter(|n| *n == first || words.line_start(*n) == *n)
            .collect();
        let (mut a, mut z) = (from.letter, to.letter);
        for start in starts.into_iter().rev() {
            let line = &words.letters[start..];
            if out {
                let tab = line.first().is_some_and(Letter::is_tab);
                let spaces = line.iter().take(STEP).take_while(|l| l.char() == ' ');
                let len = if tab { 1 } else { spaces.count() };
                words.cut(start..start + len);
                a -= a.saturating_sub(start).min(len);
                z -= z.saturating_sub(start).min(len);
            } else if line.first().is_some_and(|l| l.char() != '\n') {
                let spaces = vec![Letter::typed(' ', vec![]); STEP];
                words.letters.splice(start..start, spaces);
                a += if a > start { STEP } else { 0 };
                z += STEP;
            }
        }
        (draft.from.letter, draft.to.letter) = (a, z);
        self.settled(draft, TextEdit::Whole, None)
            .filter(|edit| !edit.changes.is_empty())
    }

    /// Code with nothing in it becomes a paragraph.
    pub(super) fn unfenced(&self, n: usize, stays: Option<usize>) -> Option<Edit> {
        if !self.blocks[n].left_out(self.text).is_empty() {
            return None;
        }
        let mut draft = self.draft(n, n);
        draft.parts[0] = draft.parts[0].para();
        self.in_place(draft, stays, 0)
    }

    /// Down from code or a table that ends the document: a paragraph after
    /// it.
    pub fn left_below(&self, caret: usize) -> Option<Edit> {
        let n = self.spot(caret)?.block;
        let b = &self.blocks[n];
        if n + 1 < self.blocks.len() || !super::has_cells(&b.kind) {
            return None;
        }
        // One may be there, not drawn.
        let rest = &self.text[b.bytes.end..];
        let mut breaks = rest.match_indices('\n').map(|(at, _)| b.bytes.end + at + 1);
        if rest.trim().is_empty()
            && let Some(at) = breaks.nth(1)
        {
            return Some(self.select(at..at));
        }
        let mut draft = self.draft(n, n);
        let after = draft.parts[0].para();
        if let (Kind::Code(_), Some(close)) = (&b.kind, self.missing_fence(b)) {
            draft.parts[0].tail = format!("{}{}{close}", self.eol(), after.lead);
        }
        draft.parts.push(after);
        self.settled(draft.caret_at(1, 0), TextEdit::Whole, None)
    }

    /// The fence that would close code whose last line has none.
    fn missing_fence(&self, b: &Block) -> Option<String> {
        let lines = &self.text[b.bytes.clone()];
        let line = lines.lines().next().unwrap_or_default();
        let open = fence(&line[marks(line, b.quotes).len()..])?;
        let last = lines
            .split_inclusive('\n')
            .skip(1)
            .last()
            .unwrap_or_default();
        let last = &last[marks(last, b.quotes).len()..];
        let closes = fence(last)
            .is_some_and(|f| f.mark == open.mark && f.len >= open.len && f.info.is_empty());
        (!closes).then(|| char::from(open.mark).to_string().repeat(open.len))
    }
}
