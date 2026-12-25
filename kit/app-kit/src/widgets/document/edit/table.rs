//! Tables: an edit stays in its cell, whose bars are written so that they
//! part no cells, and the keys that go from cell to cell add rows.

use super::super::map::Kind;
use super::{Cells, Draft, Edit, On, Part, Spot};
use crate::widgets::undo::TextEdit;

impl Cells {
    pub(super) fn settle(&mut self, text: &str) {
        for words in self.texts.iter_mut().filter(|w| w.is_changed()) {
            words.settle(text);
            words.escape_bars(text);
        }
    }
}

impl On<'_> {
    /// The caret at the end of a cell's words.
    fn at_cell(&self, block: usize, cell: usize) -> Edit {
        let p = &self.blocks[block].pieces[cell];
        let at = p.place(p.text.len());
        self.select(at..at)
    }

    /// The first cell of each row of a table, and how many it has.
    fn rows(&self, block: usize) -> Vec<(usize, usize)> {
        let Kind::Table(rows) = &self.blocks[block].kind else {
            return vec![];
        };
        let mut first = 0;
        let row = |cells: &usize| {
            first += cells;
            (first - cells, *cells)
        };
        rows.iter().map(row).collect()
    }

    /// The cell below, in a new row under the last.
    pub(super) fn entered_cell(&self, at: Spot) -> Option<Edit> {
        let rows = self.rows(at.block);
        let row = rows.iter().rposition(|(first, _)| *first <= at.cell)?;
        let column = at.cell - rows[row].0;
        match rows.get(row + 1) {
            Some((first, cells)) => Some(self.at_cell(at.block, first + column.min(cells - 1))),
            None => self.new_row(at.block, column),
        }
    }

    /// The next cell, in a new row after the last, or the one before.
    pub(super) fn beside_cell(&self, at: Spot, back: bool) -> Option<Edit> {
        let cells = self.blocks[at.block].pieces.len();
        match back {
            true => Some(self.at_cell(at.block, at.cell.checked_sub(1)?)),
            false if at.cell + 1 < cells => Some(self.at_cell(at.block, at.cell + 1)),
            false => self.new_row(at.block, 0),
        }
    }

    /// An empty row under a table's last, as wide as its first.
    fn new_row(&self, block: usize, column: usize) -> Option<Edit> {
        let b = &self.blocks[block];
        let cells = self.rows(block).first()?.1;
        let column = column.min(cells - 1);
        let before = format!("{}{}|", self.eol(), Part::of(self.text, b).lead);
        let caret = b.bytes.end + before.len() + column * "  |".len() + 1;
        let mut edit = Edit {
            changes: vec![(b.bytes.end..b.bytes.end, before + &"  |".repeat(cells))],
            selected: caret..caret,
            step: TextEdit::Whole,
            next: None,
            blocks: vec![],
        };
        edit.blocks = (self.read)(&edit.apply(self.text), caret);
        Some(edit)
    }

    /// Markdown in a cell, all on its one line.
    pub(super) fn pasted_cell(&self, mut draft: Draft, markdown: &str) -> Option<Edit> {
        let lines: Vec<&str> = (markdown.lines().map(str::trim))
            .filter(|l| !l.is_empty())
            .collect();
        // Spaces around a few words copied are theirs.
        let line = match markdown.contains('\n') {
            true => lines.join(" "),
            false => markdown.to_string(),
        };
        let mut words = self.inline(&line);
        if draft.from.letter == 0 {
            words.trim_start();
        }
        if words.is_empty() {
            return None;
        }
        let at = draft.from.letter;
        let caret = at + words.letters.len();
        draft.parts[0].words_mut().paste(at, words);
        self.settled(draft.caret_at(0, caret), TextEdit::Whole, None)
    }
}
