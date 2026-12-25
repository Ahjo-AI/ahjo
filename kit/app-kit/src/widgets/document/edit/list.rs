//! Lists: an item goes a level in or out, is ticked, and its list is
//! numbered again.

use super::super::map::{Block, Item, Kind};
use super::{At, Draft, Edit, Moved, On, Part, is_item, item, number};
use crate::widgets::undo::TextEdit;
use std::ops::Range;

/// A block's kind, and the quotes and items it stands in.
type Stands<'a> = (&'a Kind, usize, usize);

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

impl On<'_> {
    /// One level out, with what stands in it. At the outermost it becomes a
    /// paragraph when `leaves`.
    pub(super) fn outdented(&self, n: usize, leaves: bool) -> Option<Edit> {
        self.outdented_from(n, leaves, None)
    }

    pub(super) fn outdented_from(
        &self,
        n: usize,
        leaves: bool,
        stays: Option<usize>,
    ) -> Option<Edit> {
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
        let (from, to) = (self.text_spot(bytes.start)?, self.spot(bytes.end)?);
        match self.blocks[from.block].kind {
            Kind::Code(_) => return self.indented_code(from, to, out),
            Kind::Table(_) => return self.beside_cell(to, out),
            _ => {}
        }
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
        draft.from.letter = from.letter;
        draft.to = At {
            part: z.min(to.block) - a,
            cell: 0,
            letter: match to.block > z {
                true => draft.parts[z - a].words().letters.len(),
                false => to.letter,
            },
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

    /// Numbers the lists the draft changes. An item goes on being one more
    /// than the one before it, if it was.
    pub(super) fn number(&self, draft: &mut Draft) {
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
                draft.parts[n - start].is_blank() && draft.to.part != n - start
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

/// A marker for the item after one: a task not done yet.
pub(super) fn unticked(marker: &str) -> String {
    marker.replace("[x]", "[ ]").replace("[X]", "[ ]")
}
