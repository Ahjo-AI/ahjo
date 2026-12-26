//! Typing in the document: its caret, its keys and the input method. What
//! a key does to the text is worked out in [`super::edit`] and made by the
//! kit's [`Typing`](crate::widgets::typing::Typing).

use super::edit::{Edit, On, Reach};
use super::inline::wiki_len;
use super::map::{Block, Item, Kind, Span, Style};
use super::view::{Document, DocumentEvent, moved};
use crate::menu::MenuRow;
use crate::widgets::field::{self, CARET};
use crate::widgets::merge::word_puts;
use crate::widgets::select;
use crate::widgets::typing::{next, previous, word_left, word_right};
use crate::widgets::undo::{Forgotten, TextEdit, same_ends};
use gpui::{
    App, Bounds, Context, Div, ElementInputHandler, Entity, EntityInputHandler, KeyBinding, Pixels,
    Point, Stateful, TextLayout, UTF16Selection, Window, WrappedLineLayout, actions, fill, point,
    prelude::*, px, size,
};
use std::ops::Range;
use std::sync::Arc;

actions!(document, [Bold, Italic, Heading1, Heading2, Heading3]);

/// Binds the keys a document has beside a text field's. They are actions of
/// its own context, so that they come before what the app around it binds
/// to the same keys.
pub(in crate::widgets) fn bind_keys(cx: &mut App) {
    let c = Some("Document");
    cx.bind_keys([
        KeyBinding::new("ctrl-b", Bold, c),
        KeyBinding::new("ctrl-i", Italic, c),
        KeyBinding::new("ctrl-1", Heading1, c),
        KeyBinding::new("ctrl-2", Heading2, c),
        KeyBinding::new("ctrl-3", Heading3, c),
    ]);
}

/// A move of the caret that goes by lines as they are laid out.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Turn {
    to: To,
    select: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum To {
    Above,
    Below,
    LineStart,
    LineEnd,
}

/// One line of a piece as it is laid out.
struct Row {
    /// Where it is in the piece's words.
    drawn: Range<usize>,
    /// How far below the piece's top it begins.
    top: Pixels,
    /// Where the words between two breaks begin, their layout, and how far
    /// along it the row does.
    from: usize,
    line: Arc<WrappedLineLayout>,
    along: Pixels,
    /// The words go on in the next row, without a break.
    wraps: bool,
}

impl Row {
    fn x(&self, i: usize) -> Pixels {
        self.line.unwrapped_layout.x_for_index(i - self.from) - self.along
    }

    /// The place nearest to `x`.
    fn at(&self, x: Pixels) -> usize {
        let x = (x + self.along).max(self.along);
        let i = self.from + self.line.unwrapped_layout.closest_index_for_x(x);
        i.clamp(self.drawn.start, self.drawn.end)
    }
}

fn rows(layout: &TextLayout) -> Vec<Row> {
    let high = layout.line_height();
    let mut rows: Vec<Row> = vec![];
    let mut from = 0;
    for line in layout.line_layouts() {
        let glyph = |b: &gpui::WrapBoundary| {
            let glyph = &line.unwrapped_layout.runs[b.run_ix].glyphs[b.glyph_ix];
            (glyph.index, glyph.position.x)
        };
        let starts = std::iter::once((0, px(0.))).chain(line.wrap_boundaries.iter().map(glyph));
        let starts: Vec<(usize, Pixels)> = starts.collect();
        for (n, (start, along)) in starts.iter().enumerate() {
            let end = starts.get(n + 1).map(|s| s.0);
            rows.push(Row {
                drawn: from + start..from + end.unwrap_or(line.len()),
                top: high * rows.len() as f32,
                from,
                line: line.clone(),
                along: *along,
                wraps: end.is_some(),
            });
        }
        from += line.len() + 1;
    }
    rows
}

/// The row a caret at `i` stands in: where two share the place, the first
/// when `upper`.
fn row_at(rows: &[Row], i: usize, upper: bool) -> Option<&Row> {
    let mut holds = rows
        .iter()
        .filter(|r| r.drawn.start <= i && i <= r.drawn.end);
    if upper {
        holds.next()
    } else {
        holds.next_back()
    }
}

/// A row of a block, and where its piece's words begin.
struct Place {
    piece: usize,
    row: Row,
    left: Pixels,
    top: Pixels,
}

impl Document {
    /// The block and piece of the text's byte, and the place in its words.
    fn drawn_at(&self, byte: usize) -> Option<(usize, usize, usize)> {
        let n = self.blocks.partition_point(|b| b.bytes.end < byte);
        let b = self.blocks.get(n)?;
        let piece = b.pieces.partition_point(|p| p.bytes.start <= byte);
        let piece = piece.saturating_sub(1);
        Some((n, piece, b.pieces.get(piece)?.at(byte)))
    }

    pub(super) fn caret_block(&self) -> Option<usize> {
        Some(self.drawn_at(self.typing.cursor())?.0)
    }

    // ---- Changing the text ----

    /// Asks the text as it now reads.
    fn on<T>(&self, ask: impl FnOnce(&On) -> T) -> T {
        ask(&On {
            text: &self.typing.text,
            blocks: &self.blocks,
            read: &|text, caret| self.page.read(text, caret),
        })
    }

    /// Makes the edits a key asks for, each a step to undo; whether there
    /// were any.
    fn change(
        &mut self,
        cx: &mut Context<Self>,
        edits: impl FnOnce(&On, &Range<usize>, Option<&[Style]>) -> Vec<Edit>,
    ) -> bool {
        let line = self.begin_line();
        let edits = self.on(|on| edits(on, &self.typing.selected, self.next.as_deref()));
        let (any, changes) = (
            !edits.is_empty(),
            edits.iter().any(|e| !e.changes.is_empty()),
        );
        if !any {
            self.end_line(line);
            return false;
        }
        let was = self.typing.text.clone();
        let mut blocks = vec![];
        for edit in edits {
            match edit.changes.is_empty() {
                true => {
                    if !edit.selected.is_empty() {
                        select::take(select::Holder::Document(cx.weak_entity()), cx);
                    }
                    self.typing.move_to(edit.selected.start);
                    self.typing.select_to(edit.selected.end);
                }
                false => {
                    (self.typing).replace_ranges(&edit.changes, edit.selected, edit.step);
                }
            }
            self.next = edit.next;
            blocks = edit.blocks;
        }
        self.show(&was, blocks, cx);
        self.after(cx);
        if changes {
            cx.emit(DocumentEvent::Changed);
        }
        true
    }

    /// Ends a last line that is not shown, so that what is typed after it
    /// is not in it; answers where the text ended, if it was so, for
    /// [`end_line`](Self::end_line).
    fn begin_line(&mut self) -> Option<usize> {
        let end = self.typing.text.len();
        let only = matches!(&self.blocks[..], [only] if only.bytes == (end..end));
        if !only || end == 0 || self.typing.text.ends_with('\n') {
            return None;
        }
        // The undo ring holds whole texts, and brings back the one without.
        let eol = self.on(|on| on.eol());
        self.typing.text.push_str(eol);
        let at = self.typing.text.len();
        self.typing.move_to(at);
        self.blocks = self.page.read(&self.typing.text, at);
        Some(end)
    }

    /// Takes the line begun away again, if nothing was typed on it.
    fn end_line(&mut self, begun: Option<usize>) {
        let is_bare = |end: &usize| self.typing.text[*end..].trim().is_empty();
        if let Some(end) = begun.filter(is_bare) {
            self.typing.text.truncate(end);
            self.typing.move_to(end);
            self.blocks = self.page.read(&self.typing.text, end);
        }
    }

    /// The words of the text the caret is in, and its place in them. None
    /// in code, and while something is chosen.
    pub fn at_caret(&self) -> Option<(&str, usize)> {
        let (n, piece, at) = self.drawn_at(self.typing.cursor())?;
        let b = &self.blocks[n];
        let is_words = self.selection().is_none() && !matches!(b.kind, Kind::Code(_));
        is_words.then(|| (&*b.pieces[piece].text, at))
    }

    /// The second bracket of every `[[` that opens no link and is no code: a
    /// plain letter here, while another reader may look for its end lines on.
    pub fn open_brackets(&self) -> Vec<usize> {
        let text = &self.typing.text;
        let words = self
            .blocks
            .iter()
            .filter(|b| !matches!(b.kind, Kind::Code(_)));
        let mut found = vec![];
        for p in words.flat_map(|b| &b.pieces) {
            for (i, _) in p.text.match_indices('[') {
                let (Some(one), Some(two)) = (p.own(i), p.own(i + 1)) else {
                    continue;
                };
                let is_code = |s: &Span| s.style == Style::Code && s.drawn.contains(&i);
                let is_link = [one.start, two.start]
                    .iter()
                    .any(|at| wiki_len(&text[*at..]).is_some());
                if &text[one.start..two.end] == "[[" && !is_link && !p.spans.iter().any(is_code) {
                    found.push(two.start);
                }
            }
        }
        found
    }

    /// Puts `markdown` in place of the words `drawn` of the text the caret
    /// is in, as one step to undo, and the caret after it.
    pub fn put(&mut self, drawn: Range<usize>, markdown: &str, cx: &mut Context<Self>) {
        let Some((n, piece, _)) = self.drawn_at(self.typing.cursor()) else {
            return;
        };
        let p = &self.blocks[n].pieces[piece];
        let at = p.place(drawn.start);
        let start = p.own(drawn.start).map_or(at, |own| own.start);
        let bytes = start..p.place(drawn.end).max(start);
        let mut text = self.typing.text.clone();
        text.replace_range(bytes, markdown);
        self.change_to(&text, Some(start + markdown.len()), cx);
    }

    /// Makes the text `text`, as one step to undo, the caret at `at` or
    /// where it was in the words.
    pub fn change_to(&mut self, text: &str, at: Option<usize>, cx: &mut Context<Self>) {
        let was = self.typing.text.clone();
        if was == text {
            return;
        }
        let moved = moved(&was, text);
        let chosen = self.typing.selected.clone();
        let selected = match at {
            Some(at) => at..at,
            None => moved(chosen.start)..moved(chosen.end),
        };
        let (head, tail) = same_ends(&was, text);
        let with = text[head..text.len() - tail].to_string();
        let change = (head..was.len() - tail, with);
        (self.typing).replace_ranges(&[change], selected, TextEdit::Whole);
        self.became(&was, cx);
        self.after(cx);
        cx.emit(DocumentEvent::Changed);
    }

    /// Makes the text `text`, beside the steps to undo: for what the page
    /// itself keeps in it out of sight, such as the day it was saved.
    pub fn amend(&mut self, text: &str, cx: &mut Context<Self>) {
        self.put_beside(text, false, cx);
    }

    /// Makes the text `text`, which has what somebody else wrote besides:
    /// undoing goes on with what was typed here and never takes theirs out.
    /// Steps that wrote over theirs are forgotten.
    pub fn join(&mut self, text: &str, cx: &mut Context<Self>) -> Forgotten {
        self.put_beside(text, true, cx)
    }

    fn put_beside(&mut self, text: &str, stays: bool, cx: &mut Context<Self>) -> Forgotten {
        let was = self.typing.text.clone();
        if was == text {
            return Forgotten::default();
        }
        let caret = self.caret_stands();
        let forgotten = self.typing.put_beside(&word_puts(&was, text), stays);
        self.became(&was, cx);
        if let Some(stood) = caret {
            self.hold_caret(stood);
        }
        forgotten
    }

    /// The text was `was` and is another now.
    fn became(&mut self, was: &str, cx: &mut Context<Self>) {
        self.next = None;
        let blocks = self.page.read(&self.typing.text, self.typing.cursor());
        self.show(was, blocks, cx);
    }

    /// Puts the caret after the last words.
    pub fn go_to_end(&mut self, cx: &mut Context<Self>) {
        self.ends(false, false, cx);
    }

    fn after(&mut self, cx: &mut Context<Self>) {
        self.goal = None;
        self.turn = None;
        self.reveal = 3;
        cx.notify();
    }

    /// The caret stands elsewhere: a blank line it left is not drawn any
    /// more, and one it came to is.
    pub(super) fn caret_moved(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let at = self.typing.cursor();
        if !self.page.may_type || at == self.read_at {
            return;
        }
        let holds = |b: &&Block| b.bytes.start <= at && at <= b.bytes.end;
        // The spaces typed in a cell go with the caret too.
        let cell = |b: &Block, at: usize| match b.kind {
            Kind::Table(_) => b.pieces.partition_point(|p| p.bytes.start <= at),
            _ => 0,
        };
        let same = (self.blocks.iter().find(holds)).is_some_and(|b| {
            let was = self.read_at;
            b.bytes.start <= was && was <= b.bytes.end && cell(b, was) == cell(b, at)
        });
        if same {
            self.read_at = at;
            return;
        }
        let was = self.typing.text.clone();
        let blocks = self.page.read(&was, at);
        self.show(&was, blocks, cx);
    }

    /// Moves the caret, or how far the selection goes.
    fn go(&mut self, at: usize, select: bool, cx: &mut Context<Self>) {
        match select {
            true => {
                select::take(select::Holder::Document(cx.weak_entity()), cx);
                self.typing.select_to(at);
            }
            false => self.typing.move_to(at),
        }
        self.next = None;
        self.caret_moved(cx);
        self.after(cx);
    }

    /// The place a letter or a word from the caret.
    fn beside(&self, back: bool, reach: Reach) -> Option<usize> {
        let (n, piece, i) = self.drawn_at(self.typing.cursor())?;
        let p = &self.blocks[n].pieces[piece];
        let to = match (back, reach) {
            (true, Reach::Letter) => previous(&p.text, i),
            (true, Reach::Word) => word_left(&p.text, i),
            (false, Reach::Letter) => next(&p.text, i),
            (false, Reach::Word) => word_right(&p.text, i),
        };
        if to != i {
            return Some(p.place(p.past_unit(to, !back)));
        }
        // Past the piece's end, the next piece begins.
        let on = |b: &&Block| b.kind != Kind::Rule;
        if back {
            let before = self.blocks[n].pieces[..piece].last();
            let before = before.or_else(|| {
                let above = self.blocks[..n].iter().rev().find(on)?;
                above.pieces.last()
            })?;
            return Some(before.place(before.text.len()));
        }
        let after = self.blocks[n].pieces.get(piece + 1).or_else(|| {
            let below = self.blocks[n + 1..].iter().find(on)?;
            below.pieces.first()
        })?;
        Some(after.place(0))
    }

    fn step(&mut self, back: bool, reach: Reach, select: bool, cx: &mut Context<Self>) {
        // A chosen rule has no places of its own.
        let chosen = self.selection().filter(|_| !select && !self.is_at_rule());
        let to = match (chosen, back) {
            (Some(chosen), true) => Some(chosen.start),
            (Some(chosen), false) => Some(chosen.end),
            (None, _) => self.beside(back, reach),
        };
        if let Some(to) = to {
            self.go(to, select, cx);
        }
    }

    fn is_at_rule(&self) -> bool {
        let at = self.drawn_at(self.typing.cursor());
        at.is_some_and(|(n, ..)| self.blocks[n].kind == Kind::Rule)
    }

    /// The first place in the document or its last: for a caret one in
    /// words, if it has any.
    pub(super) fn edge(&self, start: bool, caret: bool) -> Option<usize> {
        let may = |b: &&Block| !caret || b.kind != Kind::Rule;
        let b = match start {
            true => self.blocks.iter().find(may).or(self.blocks.first()),
            false => self.blocks.iter().rfind(may).or(self.blocks.last()),
        }?;
        match (&b.kind, start) {
            (Kind::Rule, true) => Some(b.bytes.start),
            (Kind::Rule, false) => Some(b.bytes.end),
            (_, true) => b.pieces.first().map(|p| p.place(0)),
            (_, false) => b.pieces.last().map(|p| p.place(p.text.len())),
        }
    }

    fn ends(&mut self, start: bool, select: bool, cx: &mut Context<Self>) {
        if let Some(at) = self.edge(start, !select) {
            self.go(at, select, cx);
        }
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        if let (Some(from), Some(to)) = (self.edge(true, false), self.edge(false, false)) {
            self.go(from, false, cx);
            self.go(to, true, cx);
            self.reveal = 0;
        }
    }

    // ---- Moves by lines ----

    fn by_line(&mut self, to: To, select: bool, cx: &mut Context<Self>) {
        self.turn = Some(Turn { to, select });
        cx.notify();
    }

    /// The texts of block `n`, laid out from where it begins. Only to know
    /// where they stand: it is not drawn from here.
    fn laid_out(&mut self, n: usize, window: &mut Window, cx: &mut App) -> Vec<TextLayout> {
        let (mut el, layouts) = self.build(n, window, cx);
        let _ = window.transact(|window| {
            el.prepaint_at(Point::default(), window, cx);
            Err::<(), ()>(())
        });
        layouts
    }

    /// The rows of block `n`, across and down from where it begins.
    fn places(&mut self, n: usize, window: &mut Window, cx: &mut App) -> Vec<Place> {
        let layouts = self.laid_out(n, window, cx);
        let of = |(piece, layout): (usize, &TextLayout)| {
            let at = layout
                .placed_bounds()
                .map_or(Point::default(), |b| b.origin);
            rows(layout).into_iter().map(move |row| Place {
                piece,
                left: at.x,
                top: at.y + row.top,
                row,
            })
        };
        layouts.iter().enumerate().flat_map(of).collect()
    }

    /// Moves the caret by lines, now that they can be laid out.
    pub(super) fn make_turn(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(turn) = self.turn.take() else {
            return;
        };
        let Some((n, piece, i)) = self.drawn_at(self.typing.cursor()) else {
            return;
        };
        let places = self.places(n, window, cx);
        let upper = self.typing.upper;
        let mut here = (places.iter().enumerate())
            .filter(|(_, p)| p.piece == piece && p.row.drawn.start <= i && i <= p.row.drawn.end);
        let here = if upper { here.next() } else { here.next_back() };
        let Some((_, place)) = here else {
            // A chosen rule: the line over it or under.
            if matches!(turn.to, To::Above | To::Below) {
                let (down, x) = (turn.to == To::Below, self.goal.unwrap_or_default());
                let (at, _) = self.line_beside(n, vec![], px(0.), x, down, window, cx);
                if let Some(at) = at {
                    self.go(at, turn.select, cx);
                }
            }
            return;
        };
        let piece = &self.blocks[n].pieces[piece];
        let (at, upper, goal) = match turn.to {
            To::LineStart => (Some(piece.place(place.row.drawn.start)), false, None),
            To::LineEnd => {
                let end = piece.place(place.row.drawn.end);
                (Some(end), place.row.wraps, None)
            }
            To::Above | To::Below => {
                let down = turn.to == To::Below;
                let x = self.goal.unwrap_or(place.left + place.row.x(i));
                let top = place.top;
                let (at, upper) = self.line_beside(n, places, top, x, down, window, cx);
                (at, upper, Some(x))
            }
        };
        // Past the first line and the last are the text's ends.
        match at {
            Some(at) => self.go(at, turn.select, cx),
            None if turn.to == To::Below
                && !turn.select
                && self.change(cx, |on, at, _| on.left_below(at.end).into_iter().collect()) =>
            {
                return;
            }
            None => self.ends(turn.to == To::Above, turn.select, cx),
        }
        self.typing.upper = upper;
        self.goal = goal;
    }

    /// The place at `x` in the line under, or over, the one at `top` of
    /// block `n`, and whether it ends its row.
    #[allow(clippy::too_many_arguments)]
    fn line_beside(
        &mut self,
        n: usize,
        mut places: Vec<Place>,
        top: Pixels,
        x: Pixels,
        down: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> (Option<usize>, bool) {
        places.retain(|p| if down { p.top > top } else { p.top < top });
        let mut n = n;
        while places.is_empty() {
            let next = if down {
                n.checked_add(1)
            } else {
                n.checked_sub(1)
            };
            let Some(next) = next.filter(|n| *n < self.blocks.len()) else {
                return (None, false);
            };
            n = next;
            places = self.places(n, window, cx);
        }
        let near = |p: &Place| match down {
            true => f32::from(p.top),
            false => -f32::from(p.top),
        };
        let edge = places.iter().map(near).fold(f32::MAX, f32::min);
        // Cells of one line stand beside each other.
        let off = |p: &Place| {
            let (from, to) = (p.left, p.left + p.row.x(p.row.drawn.end));
            f32::from((from - x).max(x - to)).max(0.)
        };
        let row = (places.iter().filter(|p| near(p) - edge < 1.))
            .min_by(|a, b| off(a).total_cmp(&off(b)));
        let Some(place) = row else {
            return (None, false);
        };
        let i = place.row.at(x - place.left);
        let p = &self.blocks[n].pieces[place.piece];
        let i = p.past_unit(i, false);
        (
            Some(p.place(i)),
            place.row.wraps && i == place.row.drawn.end,
        )
    }

    // ---- The caret ----

    /// The caret's block, and its bounds from where that begins.
    pub(super) fn caret_built(
        &mut self,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<(usize, Bounds<Pixels>)> {
        let (n, piece, i) = self.drawn_at(self.typing.cursor())?;
        let upper = self.typing.upper;
        let layouts = self.laid_out(n, window, cx);
        Some((n, caret_in(layouts.get(piece)?, i, upper)?))
    }

    /// Where the place of the text's byte is drawn, if it is in view.
    fn drawn_bounds(&self, byte: usize, upper: bool) -> Option<Bounds<Pixels>> {
        let (n, piece, i) = self.drawn_at(byte)?;
        let laid = (self.laid.iter()).find(|l| (l.block, l.piece) == (n, piece))?;
        caret_in(&laid.layout, i, upper)
    }

    /// Where the caret is drawn, in the window, while it is in view.
    pub fn caret(&self) -> Option<Bounds<Pixels>> {
        self.drawn_bounds(self.typing.cursor(), self.typing.upper)
    }

    /// Draws the caret, and takes what is typed while the document has the
    /// keyboard.
    pub(super) fn paint_caret(
        document: &Entity<Document>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let d = document.read(cx);
        if !d.page.may_type {
            return;
        }
        let focus = d.focus.clone();
        if focus.is_focused(window)
            && d.selection().is_none()
            && let Some(caret) = d.caret()
        {
            window.paint_quad(fill(caret, d.look.caret));
        }
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, document.clone()),
            cx,
        );
    }

    // ---- A task's box ----

    /// The task whose box is at `p`.
    pub(super) fn box_at(&self, p: Point<Pixels>) -> Option<usize> {
        let is_task = |n: usize| {
            let kind = &self.blocks[n].kind;
            matches!(
                kind,
                Kind::Item(Item {
                    checked: Some(_),
                    ..
                })
            )
        };
        let wide = px(self.look.indent + 4.);
        let on = |l: &&super::view::Laid| {
            l.layout.placed_bounds().is_some_and(|b| {
                let across = b.left() - wide <= p.x && p.x < b.left();
                across && b.top() <= p.y && p.y < b.top() + l.layout.line_height()
            })
        };
        let laid = (self.laid.iter()).find(on).filter(|_| self.page.may_type)?;
        is_task(laid.block).then_some(laid.block)
    }

    pub(super) fn tick(&mut self, n: usize, cx: &mut Context<Self>) {
        let (caret, reveal) = (self.typing.cursor(), self.reveal);
        self.change(cx, |on, _, _| on.ticked(n, caret).into_iter().collect());
        self.reveal = reveal;
    }

    // ---- Keys ----

    fn erase(&mut self, back: bool, reach: Reach, cx: &mut Context<Self>) {
        self.change(cx, |on, at, _| {
            on.erased(at, back, reach).into_iter().collect()
        });
    }

    fn cut(&mut self, cx: &mut Context<Self>) {
        if let Some(words) = self.copied() {
            select::copy(words, cx);
            self.erase(true, Reach::Letter, cx);
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let words = cx.read_from_clipboard().and_then(|c| c.text());
        if let Some(words) = words {
            self.change(cx, |on, at, _| on.pasted(at, &words).into_iter().collect());
        }
    }

    fn tab(&mut self, back: bool, cx: &mut Context<Self>) {
        let is_own = |kind: &Kind| matches!(kind, Kind::Item(_) | Kind::Code(_) | Kind::Table(_));
        let stays = (self.drawn_at(self.typing.selected.start))
            .is_some_and(|(n, ..)| is_own(&self.blocks[n].kind));
        match stays {
            true => {
                self.change(cx, |on, at, _| on.indented(at, back).into_iter().collect());
            }
            false => cx.emit(DocumentEvent::Leaves { back }),
        }
    }

    /// Which of the page's own texts it is typed in, by a number the page
    /// gave with [`set_typed_in`](Self::set_typed_in): undoing a step takes
    /// it back to the one of the text that comes back. Opened with a text
    /// it is 0.
    pub fn typed_in(&self) -> usize {
        self.typing.typed_in
    }

    pub fn set_typed_in(&mut self, n: usize) {
        self.typing.typed_in = n;
    }

    /// Takes the last step back, or makes the one taken back again.
    pub fn undo(&mut self, back: bool, cx: &mut Context<Self>) {
        let was = self.typing.text.clone();
        let done = match back {
            true => self.typing.undo(),
            false => self.typing.redo(),
        };
        if done {
            self.next = None;
            let blocks = self.page.read(&self.typing.text, self.typing.cursor());
            self.show(&was, blocks, cx);
            self.after(cx);
            cx.emit(DocumentEvent::Changed);
        }
    }

    /// Puts bold or italic on the words chosen or takes it off them, or
    /// turns it on or off for what is typed next.
    fn style(&mut self, style: Style, cx: &mut Context<Self>) {
        if self.selection().is_some() {
            self.change(cx, |on, at, _| on.styled(at, &style).into_iter().collect());
            return;
        }
        let (at, next) = (self.typing.cursor(), self.next.as_deref());
        self.next = self.on(|on| on.toggled(at, next, &style));
    }

    fn head(&mut self, level: u8, cx: &mut Context<Self>) {
        self.change(cx, |on, at, _| on.headed(at, level).into_iter().collect());
    }

    /// What a right-click menu holds where the text is typed in, after
    /// Copy.
    pub(super) fn type_rows(&self, rows: &mut Vec<MenuRow>, cx: &mut Context<Self>) {
        let row = |label: &'static str,
                   chord: &'static str,
                   does: fn(&mut Document, &mut Context<Document>)| {
            let document = cx.weak_entity();
            let run = move |_: &mut Window, cx: &mut App| {
                let _ = document.update(cx, does);
            };
            MenuRow::new(label, run).chord(chord)
        };
        if !rows.is_empty() {
            rows.insert(0, row("Cut", "Ctrl X", Self::cut));
        }
        rows.push(row("Paste", "Ctrl V", Self::paste));
        rows.push(row("Select all", "Ctrl A", Self::select_all));
    }

    /// The keys of the kit's text fields, on a document typed in.
    pub(super) fn keys(d: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        use Reach::{Letter, Word};
        macro_rules! on {
            ($d:ident, $($action:ident => |$me:ident, $cx:ident| $does:expr),+ $(,)?) => {
                $d$(.on_action(cx.listener(|$me, _: &field::$action, _, $cx| { $does; })))+
            };
        }
        let d = d
            .key_context("Field Document")
            .on_action(cx.listener(|d, _: &Bold, _, cx| d.style(Style::Bold, cx)))
            .on_action(cx.listener(|d, _: &Italic, _, cx| d.style(Style::Em, cx)))
            .on_action(cx.listener(|d, _: &Heading1, _, cx| d.head(1, cx)))
            .on_action(cx.listener(|d, _: &Heading2, _, cx| d.head(2, cx)))
            .on_action(cx.listener(|d, _: &Heading3, _, cx| d.head(3, cx)));
        on!(d,
            Backspace => |d, cx| d.erase(true, Letter, cx),
            BackspaceWord => |d, cx| d.erase(true, Word, cx),
            Delete => |d, cx| d.erase(false, Letter, cx),
            Left => |d, cx| d.step(true, Letter, false, cx),
            Right => |d, cx| d.step(false, Letter, false, cx),
            WordLeft => |d, cx| d.step(true, Word, false, cx),
            WordRight => |d, cx| d.step(false, Word, false, cx),
            SelectLeft => |d, cx| d.step(true, Letter, true, cx),
            SelectRight => |d, cx| d.step(false, Letter, true, cx),
            SelectWordLeft => |d, cx| d.step(true, Word, true, cx),
            SelectWordRight => |d, cx| d.step(false, Word, true, cx),
            SelectAll => |d, cx| d.select_all(cx),
            Home => |d, cx| d.by_line(To::LineStart, false, cx),
            End => |d, cx| d.by_line(To::LineEnd, false, cx),
            SelectHome => |d, cx| d.by_line(To::LineStart, true, cx),
            SelectEnd => |d, cx| d.by_line(To::LineEnd, true, cx),
            Up => |d, cx| d.by_line(To::Above, false, cx),
            Down => |d, cx| d.by_line(To::Below, false, cx),
            TextStart => |d, cx| d.ends(true, false, cx),
            TextEnd => |d, cx| d.ends(false, false, cx),
            SelectTextStart => |d, cx| d.ends(true, true, cx),
            SelectTextEnd => |d, cx| d.ends(false, true, cx),
            Copy => |d, cx| if let Some(words) = d.copied() { select::copy(words, cx) },
            Cut => |d, cx| d.cut(cx),
            Paste => |d, cx| d.paste(cx),
            Enter => |d, cx| d.change(cx, |on, at, next| on.entered(at, next).into_iter().collect()),
            ShiftEnter => |d, cx| d.change(cx, |on, at, next| on.broken(at, next).into_iter().collect()),
            Tab => |d, cx| d.tab(false, cx),
            TabBack => |d, cx| d.tab(true, cx),
            Undo => |d, cx| d.undo(true, cx),
            Redo => |d, cx| d.undo(false, cx),
        )
    }
}

/// A caret at `i` in a text that has its place, in the window.
fn caret_in(layout: &TextLayout, i: usize, upper: bool) -> Option<Bounds<Pixels>> {
    let origin = layout.placed_bounds()?.origin;
    let rows = rows(layout);
    let row = row_at(&rows, i, upper)?;
    let at = origin + point(row.x(i), row.top);
    Some(Bounds::new(at, size(CARET, layout.line_height())))
}

impl EntityInputHandler for Document {
    fn text_for_range(
        &mut self,
        r: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let (text, whole) = self.typing.text_for_range(&r);
        actual.replace(whole);
        Some(text)
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.typing.range_to16(&self.typing.selected),
            reversed: self.typing.reversed,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.typing
            .marked
            .as_ref()
            .map(|r| self.typing.range_to16(r))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.typing.marked.take().is_some() {
            cx.emit(DocumentEvent::Changed);
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let composing = self.typing.marked.is_some();
        let line = self.begin_line();
        let r = self.typed_over(r.filter(|_| line.is_none()));
        let was = self.typing.text.clone();
        self.change(cx, |on, _, next| match text.contains(['\n', '\r']) {
            true => on.pasted(&r, text).into_iter().collect(),
            false => {
                let step = match composing {
                    true => TextEdit::Join,
                    false => on.typing(&r, text),
                };
                on.typed(&r, text, next, step)
            }
        });
        self.typing.marked = None;
        self.end_line(line);
        // What stays as it was composed was not told of yet.
        if composing && self.typing.text == was {
            cx.emit(DocumentEvent::Changed);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let step = match self.typing.marked.is_some() {
            true => TextEdit::Join,
            false => TextEdit::Whole,
        };
        let line = self.begin_line();
        let r = self.typed_over(r.filter(|_| line.is_none()));
        self.compose(&r, text, selected, step, cx);
        self.end_line(line);
    }

    fn bounds_for_range(
        &mut self,
        r: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let r = self.typing.range_from16(&r);
        self.drawn_bounds(r.start, false)
    }

    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.typing.to_utf16(self.place_at(p)?))
    }
}

impl Document {
    /// The bytes that what is typed stands in place of.
    fn typed_over(&self, r: Option<Range<usize>>) -> Range<usize> {
        r.map(|r| self.typing.range_from16(&r))
            .or(self.typing.marked.clone())
            .unwrap_or(self.typing.selected.clone())
    }

    /// Shows what an input method composes, in place of the text's bytes.
    fn compose(
        &mut self,
        r: &Range<usize>,
        text: &str,
        selected: Option<Range<usize>>,
        step: TextEdit,
        cx: &mut Context<Self>,
    ) {
        let styles = self.next.clone();
        let edit = self.on(|on| on.composed(r, text, styles.as_deref(), step));
        let Some(edit) = edit else {
            return;
        };
        let was = self.typing.text.clone();
        let marked = edit.selected.clone();
        (self.typing).replace_ranges(&edit.changes, marked.end..marked.end, edit.step);
        self.typing.marked = (!marked.is_empty()).then_some(marked.clone());
        if let Some(s) = selected.filter(|_| !marked.is_empty()) {
            let start = self.typing.to_utf16(marked.start);
            let within = |at: usize| start + at.min(text.encode_utf16().count());
            let s = self.typing.range_from16(&(within(s.start)..within(s.end)));
            self.typing.selected = s.start.min(marked.end)..s.end.min(marked.end);
        }
        // What is composed next in its place is styled as this was.
        self.next = styles.or(edit.next);
        self.show(&was, edit.blocks, cx);
        self.after(cx);
        if self.typing.marked.is_none() {
            cx.emit(DocumentEvent::Changed);
        }
    }
}
