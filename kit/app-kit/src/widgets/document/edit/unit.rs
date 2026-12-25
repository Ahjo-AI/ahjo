//! Units: a rule or a picture is chosen before it is taken out, and Enter
//! at one begins a paragraph after it.

use super::super::map::{Block, Kind, Piece, Span, Style};
use super::{Edit, On, Spot, has_cells, is_text};
use crate::widgets::undo::TextEdit;
use std::ops::Range;

impl On<'_> {
    /// The rule that `bytes` are.
    pub(super) fn rule_at(&self, bytes: &Range<usize>) -> Option<usize> {
        let n = self.block_at(bytes.start)?;
        let b = &self.blocks[n];
        (b.kind == Kind::Rule && b.bytes == *bytes).then_some(n)
    }

    /// Takes a rule out. The caret goes to the block after it, or to the
    /// one before when what was pressed deletes on.
    pub(super) fn erased_rule(&self, n: usize, back: bool) -> Option<Edit> {
        let may = |o: &usize| {
            let b = self.blocks.get(*o);
            b.is_some_and(|b| is_text(&b.kind) || has_cells(&b.kind))
        };
        let before = n.checked_sub(1).filter(may);
        let after = Some(n + 1).filter(may);
        let other = match back {
            true => after.or(before),
            false => before.or(after),
        };
        let Some(other) = other else {
            return self.letters(&self.blocks[n].bytes, "", None, TextEdit::Whole);
        };
        let mut draft = self.draft(n.min(other), n.max(other));
        let cell = match other < n {
            true => self.blocks[other].pieces.len() - 1,
            false => 0,
        };
        draft.parts = vec![self.opened(other, cell)];
        self.keep_hidden(&mut draft);
        let end = draft.parts[0].words().letters.len();
        let letter = if other < n { end } else { 0 };
        self.settled(draft.caret_at(0, letter), TextEdit::Whole, None)
    }

    /// Enter on a chosen rule or picture, or a caret at a rule: a paragraph
    /// after it.
    pub(super) fn entered_unit(&self, from: Spot, to: Spot, bytes: &Range<usize>) -> Option<Edit> {
        if from.block != to.block {
            return None;
        }
        let b = &self.blocks[from.block];
        if b.kind == Kind::Rule {
            let mut draft = self.draft(from.block, from.block);
            let after = draft.parts[0].para();
            draft.parts.push(after);
            return self.settled(draft.caret_at(1, 0), TextEdit::Whole, None);
        }
        let is_chosen = |s: &Span| matches!(s.style, Style::Picture(_)) && s.whole == *bytes;
        let p = b.pieces.get(from.cell)?;
        (p.spans.iter().any(is_chosen))
            .then(|| self.entered(&(bytes.end..bytes.end), None))
            .flatten()
    }
}

/// A paragraph with nothing in it but a picture.
pub(super) fn is_picture(b: &Block) -> bool {
    let is_whole =
        |p: &Piece, s: &Span| matches!(s.style, Style::Picture(_)) && s.drawn == (0..p.text.len());
    b.kind == Kind::Para && (b.pieces[0].spans.iter()).any(|s| is_whole(&b.pieces[0], s))
}
