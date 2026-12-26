//! The typing core: a text being written, with its selection, the stretch an
//! input method is composing and its undo ring. It draws nothing and tells
//! nobody: what may change the text says by its return value whether it did,
//! and the widget that owns it draws, scrolls and emits. For the kit's own
//! widgets ([`super::field`]), not for pages, which take the widget.
//!
//! Places are bytes of the text; an input method counts in UTF-16, and the
//! functions that take or give such a range say so. The moves by letter,
//! word and line answer where a move leads and move nothing. An owner whose
//! letters are not the text's own (marks it does not draw) moves over the
//! words it draws with [`previous`], [`next`], [`word_left`] and
//! [`word_right`], works out the bytes itself, and edits with
//! [`Typing::replace_ranges`].

use super::undo::{
    Forgotten, Put, TextEdit, TextHistory, TextState, put_at, starts_word, with_puts,
};
use std::ops::Range;
use std::time::Instant;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Default)]
pub struct Typing {
    pub text: String,
    pub(super) selected: Range<usize>,
    /// The selection's start is the end that moves, and holds the caret.
    pub(super) reversed: bool,
    /// The caret stands at the end of a row, not at the start of the next,
    /// where the text wraps between the two. For an owner that tells them
    /// apart; every move and edit puts it back to the next row's start.
    pub(super) upper: bool,
    /// The stretch being composed.
    pub(super) marked: Option<Range<usize>>,
    /// Which of its owner's texts it is typed in, as
    /// [`TextState::typed_in`] has it.
    pub(super) typed_in: usize,
    history: TextHistory,
}

impl Typing {
    /// Starts over with `text`, the caret at its end or all of it selected.
    /// Undo never brings back what was there before.
    pub(super) fn set(&mut self, text: &str, select: bool) {
        let end = text.len();
        *self = Self {
            text: text.to_string(),
            selected: if select { 0..end } else { end..end },
            ..Self::default()
        };
    }

    /// Where the caret stands: the end of the selection that moves.
    pub(super) fn cursor(&self) -> usize {
        if self.reversed {
            self.selected.start
        } else {
            self.selected.end
        }
    }

    pub(super) fn selected_text(&self) -> &str {
        &self.text[self.selected.clone()]
    }

    pub(super) fn move_to(&mut self, at: usize) {
        self.selected = at..at;
        self.reversed = false;
        self.upper = false;
    }

    /// Moves the caret's end of the selection to `at`, past the other end
    /// too.
    pub(super) fn select_to(&mut self, at: usize) {
        self.upper = false;
        if self.reversed {
            self.selected.start = at;
        } else {
            self.selected.end = at;
        }
        if self.selected.end < self.selected.start {
            self.reversed = !self.reversed;
            self.selected = self.selected.end..self.selected.start;
        }
    }

    pub(super) fn select_all(&mut self) {
        self.selected = 0..self.text.len();
        self.reversed = false;
        self.upper = false;
    }

    pub(super) fn previous(&self, at: usize) -> usize {
        previous(&self.text, at)
    }

    pub(super) fn next(&self, at: usize) -> usize {
        next(&self.text, at)
    }

    pub(super) fn word_left(&self, at: usize) -> usize {
        word_left(&self.text, at)
    }

    pub(super) fn word_right(&self, at: usize) -> usize {
        word_right(&self.text, at)
    }

    /// The word a double click at `at` selects.
    pub(super) fn word_at(&self, at: usize) -> Range<usize> {
        self.word_left(self.next(at))..self.word_right(at)
    }

    pub(super) fn line_start(&self, at: usize) -> usize {
        self.text[..at].rfind('\n').map_or(0, |i| i + 1)
    }

    pub(super) fn line_end(&self, at: usize) -> usize {
        self.text[at..]
            .find('\n')
            .map_or(self.text.len(), |i| at + i)
    }

    /// The place as far into the text's line above; none on its first.
    pub(super) fn line_above(&self, at: usize) -> Option<usize> {
        let start = self.line_start(at);
        let end = start.checked_sub(1)?;
        let to = (self.line_start(end) + at - start).min(end);
        Some(self.text.floor_char_boundary(to))
    }

    /// The place as far into the text's line below; none on its last.
    pub(super) fn line_below(&self, at: usize) -> Option<usize> {
        let next = self.line_end(at) + 1;
        if next > self.text.len() {
            return None;
        }
        let to = (next + at - self.line_start(at)).min(self.line_end(next));
        Some(self.text.floor_char_boundary(to))
    }

    fn state(&self) -> TextState {
        TextState {
            text: self.text.clone(),
            selected: self.selected.clone(),
            reversed: self.reversed,
            upper: self.upper,
            typed_in: self.typed_in,
        }
    }

    /// Notes the text as it stands before `edit` changes it.
    fn note(&mut self, edit: TextEdit) {
        self.history.record(self.state(), edit, Instant::now());
    }

    /// Puts `with` in place of the bytes `r` and selects `selected` of the
    /// text that makes, as the one step `edit` to undo. Ends composing.
    ///
    /// `r` lies within the text as it is, `selected` within the text as it
    /// becomes; each runs forward and starts and ends on a character's
    /// edge. An owner deleting whole letters names whole letters
    /// ([`Typing::previous`], [`Typing::next`]): that is not checked.
    pub(super) fn replace_range(
        &mut self,
        r: Range<usize>,
        with: &str,
        selected: Range<usize>,
        edit: TextEdit,
    ) {
        debug_assert!(
            r.start <= r.end && self.text.is_char_boundary(r.start),
            "{r:?} starts on no edge of the text"
        );
        debug_assert!(
            self.text.is_char_boundary(r.end),
            "{r:?} ends on no edge of the text"
        );
        debug_assert!(
            selected.start <= selected.end
                && self.is_edge_after(&r, with, selected.start)
                && self.is_edge_after(&r, with, selected.end),
            "{selected:?} is no selection of the text made"
        );
        self.note(edit);
        self.put(r, with, selected);
    }

    /// Puts texts in place of several stretches at once, as the one step
    /// `edit` to undo, and selects `selected` of the text that makes. Ends
    /// composing.
    ///
    /// The stretches are of the text as it is, in order and apart, each on
    /// characters' edges; `selected` is as in [`Typing::replace_range`].
    pub(super) fn replace_ranges(
        &mut self,
        changes: &[(Range<usize>, String)],
        selected: Range<usize>,
        edit: TextEdit,
    ) {
        debug_assert!(
            changes.windows(2).all(|c| c[0].0.end <= c[1].0.start),
            "{changes:?} are not in order and apart"
        );
        self.note(edit);
        for (r, with) in changes.iter().rev() {
            self.text.replace_range(r.clone(), with);
        }
        debug_assert!(
            self.text.get(selected.clone()).is_some(),
            "{selected:?} is no selection of the text made"
        );
        self.put(0..0, "", selected);
    }

    /// Whether `at` is a character's edge once `with` stands in place of `r`.
    fn is_edge_after(&self, r: &Range<usize>, with: &str, at: usize) -> bool {
        let end = r.start + with.len();
        if at <= r.start {
            self.text.is_char_boundary(at)
        } else if at <= end {
            with.is_char_boundary(at - r.start)
        } else {
            self.text.is_char_boundary(at - end + r.end)
        }
    }

    fn put(&mut self, r: Range<usize>, with: &str, selected: Range<usize>) {
        self.text.replace_range(r, with);
        self.selected = selected;
        self.reversed = false;
        self.upper = false;
        self.marked = None;
    }

    /// Puts `s` in place of the selection, or of the text being composed,
    /// which finishes it. A key's one character joins the word being
    /// typed in the undo ring; anything else, or a `whole` edit (a paste),
    /// is a step of its own.
    pub(super) fn insert(&mut self, s: &str, whole: bool) {
        if let Some(r) = self.marked.take() {
            // Composing noted the step when it began.
            let at = r.start + s.len();
            return self.put(r, s, at..at);
        }
        let r = self.selected.clone();
        let at = r.start + s.len();
        let edit = if whole || s.graphemes(true).count() != 1 {
            TextEdit::Whole
        } else {
            TextEdit::Type {
                caret: at,
                starts_word: starts_word(&self.text, r.start, s),
            }
        };
        self.replace_range(r, s, at..at, edit);
    }

    /// Deletes the selection, or from the caret to `to`; false with nothing
    /// to delete. One key's character joins the keys typed in the undo
    /// ring; a selection or a `whole` edit (a word, a cut) is a step of its
    /// own.
    #[must_use]
    pub(super) fn erase(&mut self, to: usize, whole: bool) -> bool {
        let chosen = !self.selected.is_empty();
        let r = if chosen {
            self.selected.clone()
        } else {
            let c = self.cursor();
            c.min(to)..c.max(to)
        };
        if r.is_empty() {
            return false;
        }
        let at = r.start;
        let edit = if whole || chosen {
            TextEdit::Whole
        } else {
            TextEdit::Erase { caret: at }
        };
        self.replace_range(r, "", at..at, edit);
        true
    }

    /// Makes `puts`, in order and apart, beside the steps to undo; `stays`
    /// as [`TextHistory::put`] has it. What is chosen or composed stays so.
    pub(super) fn put_beside(&mut self, puts: &[Put], stays: bool) -> Forgotten {
        let forgotten = self.history.put(&self.text, puts, stays);
        for r in [&mut self.selected].into_iter().chain(&mut self.marked) {
            *r = put_at(puts, r.start)..put_at(puts, r.end);
        }
        self.text = with_puts(&self.text, puts);
        forgotten
    }

    pub(super) fn can_undo(&self) -> bool {
        self.history.can_undo()
    }
    pub(super) fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    /// Back to the text as it was before the last step, its selection with
    /// it; false with no step to take back.
    #[must_use]
    pub(super) fn undo(&mut self) -> bool {
        let back = self.history.undo(self.state());
        self.restore(back)
    }

    /// The step last undone, made again; false with none.
    #[must_use]
    pub(super) fn redo(&mut self) -> bool {
        let on = self.history.redo(self.state());
        self.restore(on)
    }

    fn restore(&mut self, state: Option<TextState>) -> bool {
        let Some(state) = state else { return false };
        self.text = state.text;
        self.selected = state.selected;
        self.reversed = state.reversed;
        self.upper = state.upper;
        self.typed_in = state.typed_in;
        self.marked = None;
        true
    }

    pub(super) fn to_utf16(&self, at: usize) -> usize {
        to_utf16(&self.text, at)
    }
    pub(super) fn range_from16(&self, r: &Range<usize>) -> Range<usize> {
        from_utf16(&self.text, r.start)..from_utf16(&self.text, r.end)
    }
    pub(super) fn range_to16(&self, r: &Range<usize>) -> Range<usize> {
        self.to_utf16(r.start)..self.to_utf16(r.end)
    }

    /// The text of a UTF-16 range, and the range of whole characters it is.
    pub(super) fn text_for_range(&self, r: &Range<usize>) -> (String, Range<usize>) {
        let r = self.range_from16(r);
        (self.text[r.clone()].to_string(), self.range_to16(&r))
    }

    /// Text from the keyboard or an input method, over a UTF-16 range or
    /// where typing goes. What is being composed ends as this text;
    /// anything else typed over a range is an edit like a key's.
    pub(super) fn replace_text_in_range(&mut self, r: Option<Range<usize>>, text: &str) {
        if let Some(r) = r {
            let r = self.range_from16(&r);
            if self.marked.is_some() {
                self.marked = Some(r);
            } else {
                self.selected = r;
            }
        }
        self.insert(text, false);
    }

    /// Text still being composed, over a UTF-16 range or what was composed
    /// so far, with `selected` (UTF-16, within `text`) selected. Composing
    /// starts a step: undo goes back to before it.
    pub(super) fn replace_and_mark_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
    ) {
        if self.marked.is_none() {
            self.note(TextEdit::Whole);
        }
        let r = r
            .map(|r| self.range_from16(&r))
            .or(self.marked.clone())
            .unwrap_or(self.selected.clone());
        let (start, end) = (r.start, r.start + text.len());
        self.put(r, text, end..end);
        self.marked = (!text.is_empty()).then_some(start..end);
        if let Some(s) = selected {
            let start16 = self.to_utf16(start);
            let len16 = text.encode_utf16().count();
            self.selected =
                self.range_from16(&(start16 + s.start.min(len16)..start16 + s.end.min(len16)));
        }
    }
}

/// The start of the letter before `at` in `text`: a letter is what a reader
/// takes for one, however many characters it is written with.
pub(super) fn previous(text: &str, at: usize) -> usize {
    text.grapheme_indices(true)
        .rev()
        .find_map(|(i, _)| (i < at).then_some(i))
        .unwrap_or(0)
}

/// The start of the letter after the one at `at`.
pub(super) fn next(text: &str, at: usize) -> usize {
    text.grapheme_indices(true)
        .find_map(|(i, _)| (i > at).then_some(i))
        .unwrap_or(text.len())
}

/// The start of the word before `at`, or of the one `at` is inside.
pub(super) fn word_left(text: &str, at: usize) -> usize {
    let mut last = 0;
    for (i, w) in text.split_word_bound_indices() {
        if i >= at {
            break;
        }
        if !w.trim().is_empty() {
            last = i;
        }
    }
    last
}

/// The end of the word after `at`, or of the one `at` is inside.
pub(super) fn word_right(text: &str, at: usize) -> usize {
    for (i, w) in text.split_word_bound_indices() {
        let end = i + w.len();
        if end > at && !w.trim().is_empty() {
            return end;
        }
    }
    text.len()
}

/// The byte of `text` where its UTF-16 unit `at` is; inside a character,
/// the byte after it.
pub(super) fn from_utf16(text: &str, at: usize) -> usize {
    let mut u8i = 0;
    let mut u16i = 0;
    for c in text.chars() {
        if u16i >= at {
            break;
        }
        u16i += c.len_utf16();
        u8i += c.len_utf8();
    }
    u8i
}

/// The UTF-16 unit of `text` where its byte `at` is.
pub(super) fn to_utf16(text: &str, at: usize) -> usize {
    text[..at.min(text.len())].encode_utf16().count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typing(text: &str) -> Typing {
        let mut t = Typing::default();
        t.set(text, false);
        t
    }

    /// Two women and a girl: five characters with their joiners, 18 bytes.
    const FAMILY: &str = "👩\u{200d}👩\u{200d}👧";

    #[test]
    fn a_move_by_word_stops_at_words_and_not_at_spaces() {
        let t = typing("hei, äiti ja isä");
        assert_eq!(t.word_left(t.text.len()), 14);
        assert_eq!(t.word_left(14), 11);
        assert_eq!(t.word_left(11), 5, "over the space, to the ä");
        assert_eq!(t.word_left(5), 3, "a comma is a stop of its own");
        assert_eq!(t.word_right(0), 3);
        assert_eq!(t.word_right(4), 10);
        assert_eq!(t.word_right(18), 18);
        assert_eq!(&t.text[t.word_at(7)], "äiti");
    }

    #[test]
    fn a_letter_of_several_bytes_is_one_step_and_one_erase() {
        let mut t = typing(&format!("aä{FAMILY}b"));
        assert_eq!((t.next(1), t.previous(3)), (3, 1), "ä");
        assert_eq!((t.next(3), t.previous(21)), (21, 3), "the family");
        assert_eq!(typing("a\u{308}b").next(0), 3, "ä written as two");
        // An input method counts the same places in UTF-16.
        assert_eq!(t.range_to16(&(3..21)), 2..10);
        assert_eq!(t.range_from16(&(2..10)), 3..21);
        t.move_to(21);
        assert!(t.erase(t.previous(21), false));
        assert_eq!((t.text.as_str(), t.cursor()), ("aäb", 3));
        assert!(t.undo());
        assert_eq!((t.text.len(), t.cursor()), (22, 21));
        t.move_to(0);
        assert!(!t.erase(t.previous(0), false), "nothing before the start");
    }

    #[test]
    fn a_move_by_line_keeps_to_whole_letters() {
        let t = typing("pitkä\nab\nöö");
        assert_eq!((t.line_start(8), t.line_end(7)), (7, 9));
        assert_eq!(t.line_below(6), Some(9), "a shorter line: its end");
        assert_eq!(t.line_below(8), Some(10), "not inside the ö");
        assert_eq!(t.line_above(14), Some(9));
        assert_eq!((t.line_above(3), t.line_below(14)), (None, None));
    }

    #[test]
    fn a_selection_turns_over_when_its_caret_passes_the_other_end() {
        let mut t = typing("one two three");
        t.move_to(5);
        t.select_to(2);
        assert_eq!((t.selected.clone(), t.cursor()), (2..5, 2));
        t.select_to(8);
        assert_eq!((t.selected.clone(), t.cursor()), (5..8, 8));
    }

    #[test]
    fn composed_text_is_one_step_to_undo() {
        let mut t = typing("sää ");
        t.replace_and_mark_text_in_range(None, "ni", None);
        t.replace_and_mark_text_in_range(None, "日本", Some(1..1));
        assert_eq!(t.text, "sää 日本", "what was composed so far is replaced");
        assert_eq!(t.marked, Some(6..12));
        assert_eq!(t.selected, 9..9, "the caret where the method put it");
        t.replace_text_in_range(None, "日本");
        assert_eq!((t.text.as_str(), t.cursor()), ("sää 日本", 12));
        assert_eq!(t.marked, None);
        assert!(t.undo());
        assert_eq!((t.text.as_str(), t.cursor()), ("sää ", 6));
        assert!(!t.undo(), "composing was the only step");
        assert!(t.redo());
        assert_eq!(t.text, "sää 日本");

        // Undone before it was finished, nothing is being composed.
        let mut t = typing("");
        t.replace_and_mark_text_in_range(None, "ni", None);
        assert!(t.undo());
        assert_eq!((t.text.as_str(), t.marked), ("", None));
    }

    #[test]
    fn an_input_method_names_a_range_while_not_composing() {
        let mut t = typing("sää yö");
        t.replace_text_in_range(Some(4..6), "on");
        assert_eq!((t.text.as_str(), t.cursor()), ("sää on", 8));
        assert_eq!(t.marked, None);
        assert!(t.undo(), "an edit like a key's, with its own step");
        assert_eq!(t.text, "sää yö");
    }

    #[test]
    fn an_input_method_names_a_range_while_composing() {
        let mut t = typing("sää yö");
        t.replace_and_mark_text_in_range(Some(4..6), "ni", None);
        assert_eq!((t.text.as_str(), t.marked.clone()), ("sää ni", Some(6..8)));
        // Only a part of what was composed so far.
        t.replace_and_mark_text_in_range(Some(4..5), "kä", Some(1..1));
        assert_eq!((t.text.as_str(), t.marked.clone()), ("sää käi", Some(6..9)));
        assert_eq!(t.selected, 7..7);
        // It ends over the range named, not over what is marked.
        t.replace_text_in_range(Some(4..7), "kissa");
        assert_eq!((t.text.as_str(), t.cursor()), ("sää kissa", 11));
        assert_eq!(t.marked, None);
        assert!(t.undo());
        assert_eq!(t.text, "sää yö");
        assert!(!t.undo(), "composing was the only step");
    }

    #[test]
    fn a_range_its_owner_names_is_replaced_as_one_step() {
        let mut t = typing("see **bold** here");
        t.move_to(10);
        t.select_to(6);
        // The drawn word goes, and the marks around it with it.
        t.replace_range(4..13, "", 0..3, TextEdit::Whole);
        assert_eq!((t.text.as_str(), t.selected_text()), ("see here", "see"));
        assert_eq!(t.cursor(), 3);
        assert!(t.undo());
        assert_eq!(t.text, "see **bold** here");
        assert_eq!((t.selected.clone(), t.cursor()), (6..10, 6));
        assert!(!t.undo(), "text and selection were one step");
        assert!(t.redo());
        assert_eq!((t.text.as_str(), t.selected.clone()), ("see here", 0..3));
    }

    /// A closing mark written, and the numbers after it: several stretches
    /// are one step, which may go on with the composing before it.
    #[test]
    fn several_ranges_are_one_step() {
        let mut t = typing("1. ä\n2. b\n3. c");
        t.move_to(5);
        t.upper = true;
        let numbers = [
            (5..5, "\n2. ".to_string()),
            (6..7, "3".to_string()),
            (11..12, "4".to_string()),
        ];
        t.replace_ranges(&numbers, 9..9, TextEdit::Whole);
        assert_eq!(t.text, "1. ä\n2. \n3. b\n4. c");
        assert_eq!((t.cursor(), t.upper), (9, false));
        assert!(t.undo());
        assert_eq!(t.text, "1. ä\n2. b\n3. c");
        assert_eq!((t.cursor(), t.upper), (5, true), "the caret on its row");
        assert!(!t.undo(), "one step");

        let mut t = typing("**");
        t.replace_and_mark_text_in_range(None, "日", None);
        t.replace_ranges(&[(2..5, "日本".into())], 8..8, TextEdit::Join);
        t.replace_ranges(&[(8..8, "**".into())], 10..10, TextEdit::Join);
        assert_eq!(t.text, "**日本**");
        assert!(t.undo());
        assert_eq!(t.text, "**");
        assert!(!t.undo(), "all of it was one step");
    }
}
