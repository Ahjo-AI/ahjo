//! The undo ring a text widget keeps: what the text was before each step,
//! with its selection, and the steps undone since the last edit. Keys
//! typed in a run make one step until a pause, a move of the caret, or a
//! new word; anything larger (a paste, a cut, a word deleted, a block
//! indented) is a step of its own.
//!
//! Only the newest step holds its whole text. An older one keeps what
//! differs from the step after it, so a long page's ring is not hundreds of
//! copies of the page.

use std::collections::VecDeque;
use std::ops::Range;
use std::time::{Duration, Instant};

/// Keys typed within this long of the last one undo together.
pub const UNDO_PAUSE: Duration = Duration::from_millis(700);
/// The oldest steps fall off past this many.
pub const UNDO_DEPTH: usize = 200;

/// A text as it stood, and where its selection was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextState {
    pub text: String,
    pub selected: Range<usize>,
    pub reversed: bool,
    /// The caret stood at the end of a row, not at the start of the next,
    /// where the text wraps between the two.
    pub upper: bool,
    /// Which of its owner's texts it was typed in, by a number of the
    /// owner's own: it comes back with the text.
    pub typed_in: usize,
}

/// What an edit is, for whether it joins the step before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextEdit {
    /// One key's character typed, leaving the caret at `caret`;
    /// `starts_word` when it begins a word, which begins a step.
    Type { caret: usize, starts_word: bool },
    /// One key's backspace or delete, leaving the caret at `caret`.
    Erase { caret: usize },
    /// Anything else: always a step of its own.
    Whole,
    /// Goes on with the step before it, whatever that was: composing, which
    /// changes the text many times and is undone once.
    Join,
}

/// How many bytes two texts begin with alike, and end with after those,
/// each a whole number of letters.
pub fn same_ends(a: &str, b: &str) -> (usize, usize) {
    let (x, y) = (a.as_bytes(), b.as_bytes());
    let mut head = x.iter().zip(y).take_while(|(x, y)| x == y).count();
    while !a.is_char_boundary(head) || !b.is_char_boundary(head) {
        head -= 1;
    }
    let ends = x[head..].iter().rev().zip(y[head..].iter().rev());
    let mut tail = ends.take_while(|(x, y)| x == y).count();
    while !a.is_char_boundary(a.len() - tail) || !b.is_char_boundary(b.len() - tail) {
        tail -= 1;
    }
    (head, tail)
}

/// A text put in place of a stretch of another.
pub type Put = (Range<usize>, String);

/// `text` with `puts` made in it, which are in order and apart.
pub fn with_puts(text: &str, puts: &[Put]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for (at, with) in puts {
        out.push_str(&text[from..at.start]);
        out.push_str(with);
        from = at.end;
    }
    out + &text[from..]
}

/// Where the caret at `i` stands once `puts` are made. Lines put in where it
/// stands come before it, but for those that begin after its own line.
pub fn put_at(puts: &[Put], i: usize) -> usize {
    let (mut was, mut now) = (0, 0);
    for (at, with) in puts {
        let is_after = at.is_empty() && with.starts_with(['\n', '\r']);
        if i < at.start || i == at.start && (is_after || !at.is_empty()) {
            break;
        }
        now += at.start - was;
        if i < at.end {
            let mut on = (i - at.start).min(with.len());
            while !with.is_char_boundary(on) {
                on -= 1;
            }
            return now + on;
        }
        now += with.len();
        was = at.end;
    }
    now + i - was
}

/// Texts as they stood, the newest whole.
#[derive(Default)]
struct Stack {
    top: Option<TextState>,
    /// The older ones, the oldest first.
    below: VecDeque<Older>,
}

/// A text by how it differs from the one after it.
struct Older {
    /// Where the text after it holds something else, and what stood there.
    at: Range<usize>,
    was: String,
    selected: Range<usize>,
    reversed: bool,
    upper: bool,
    typed_in: usize,
}

impl Older {
    fn new(state: TextState, after: &str) -> Older {
        let (head, tail) = same_ends(&state.text, after);
        Older {
            at: head..after.len() - tail,
            was: state.text[head..state.text.len() - tail].to_string(),
            selected: state.selected,
            reversed: state.reversed,
            upper: state.upper,
            typed_in: state.typed_in,
        }
    }
}

impl Stack {
    fn push(&mut self, state: TextState) {
        if let Some(top) = self.top.take() {
            self.below.push_back(Older::new(top, &state.text));
            if self.below.len() == UNDO_DEPTH {
                self.below.pop_front();
            }
        }
        self.top = Some(state);
    }

    fn pop(&mut self) -> Option<TextState> {
        let state = self.top.take()?;
        self.top = self.below.pop_back().map(|older| {
            let mut text = state.text.clone();
            text.replace_range(older.at, &older.was);
            TextState {
                text,
                selected: older.selected,
                reversed: older.reversed,
                upper: older.upper,
                typed_in: older.typed_in,
            }
        });
        Some(state)
    }

    fn is_empty(&self) -> bool {
        self.top.is_none()
    }

    /// Makes `puts`, made in the text `now` the newest of these leads to,
    /// in all of them too.
    fn put(&mut self, now: &str, puts: &[Put], stays: bool) {
        let (mut after, mut puts) = (now.to_string(), puts.to_vec());
        let mut states = vec![];
        while let Some(mut state) = self.pop() {
            let (head, tail) = same_ends(&state.text, &after);
            let step = head..after.len() - tail;
            let mut its = vec![];
            for (at, with) in puts {
                if at.end <= step.start {
                    its.push((at, with));
                } else if at.start >= step.end {
                    let place = |i: usize| i + state.text.len() - after.len();
                    its.push((place(at.start)..place(at.end), with));
                } else if stays {
                    *self = Self::default();
                    return self.push_all(states);
                }
            }
            puts = its;
            state.selected = put_at(&puts, state.selected.start)..put_at(&puts, state.selected.end);
            after = std::mem::take(&mut state.text);
            state.text = with_puts(&after, &puts);
            states.push(state);
        }
        self.push_all(states);
    }

    fn push_all(&mut self, newest_first: Vec<TextState>) {
        for state in newest_first.into_iter().rev() {
            self.push(state);
        }
    }

    fn clear(&mut self) {
        *self = Self::default();
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.below.len() + usize::from(self.top.is_some())
    }
}

#[derive(Default)]
pub struct TextHistory {
    undo: Stack,
    redo: Stack,
    /// When the last key edit was made and where it left the caret, while
    /// another key edit there would join its step.
    open: Option<(Instant, usize)>,
}

impl TextHistory {
    /// Notes `before`, the state an edit is about to change, unless the
    /// edit joins the step still open.
    pub fn record(&mut self, before: TextState, edit: TextEdit, now: Instant) {
        let (caret, starts_word) = match edit {
            TextEdit::Type { caret, starts_word } => (Some(caret), starts_word),
            TextEdit::Erase { caret } => (Some(caret), false),
            TextEdit::Whole | TextEdit::Join => (None, true),
        };
        let goes_on = !starts_word
            && self.open.is_some_and(|(at, left)| {
                now.saturating_duration_since(at) <= UNDO_PAUSE && before.selected == (left..left)
            });
        let joins = edit == TextEdit::Join && self.can_undo() && !self.can_redo();
        if !(goes_on || joins) {
            self.undo.push(before);
            self.redo.clear();
        }
        self.open = caret.map(|c| (now, c));
    }

    /// Ends the open step, so the next key edit starts one.
    pub fn seal(&mut self) {
        self.open = None;
    }

    /// Forgets every step: the text was replaced, not edited.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// `puts` were made in the text `now` beside the steps: undoing and
    /// redoing keep them. In a step that wrote over the same place they go
    /// with it, or where they must `stay`, that step and those past it are
    /// forgotten.
    pub fn put(&mut self, now: &str, puts: &[Put], stays: bool) {
        self.undo.put(now, puts, stays);
        self.redo.put(now, puts, stays);
        self.open = None;
    }

    /// Whether there is a step to undo, or to redo.
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// The state before the last step, given the one now; `None` with
    /// nothing to undo.
    pub fn undo(&mut self, now: TextState) -> Option<TextState> {
        Self::step(&mut self.undo, &mut self.redo, now, &mut self.open)
    }

    /// The state the last undo left, given the one now; `None` with
    /// nothing to redo.
    pub fn redo(&mut self, now: TextState) -> Option<TextState> {
        Self::step(&mut self.redo, &mut self.undo, now, &mut self.open)
    }

    fn step(
        from: &mut Stack,
        to: &mut Stack,
        now: TextState,
        open: &mut Option<(Instant, usize)>,
    ) -> Option<TextState> {
        let back = from.pop()?;
        to.push(now);
        *open = None;
        Some(back)
    }
}

/// Whether `typed` at `at` in `text` begins a word: a word character after
/// anything that is not one.
pub fn starts_word(text: &str, at: usize, typed: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    typed.chars().next().is_some_and(word) && !text[..at].chars().next_back().is_some_and(word)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Types `keys` into `text` one by one, `gap` apart, as a field does.
    fn typed(h: &mut TextHistory, text: &mut String, keys: &str, start: Instant, gap: Duration) {
        for (n, c) in keys.chars().enumerate() {
            let at = text.len();
            let before = TextState {
                text: text.clone(),
                selected: at..at,
                reversed: false,
                upper: false,
                typed_in: 0,
            };
            let s = c.to_string();
            let edit = TextEdit::Type {
                caret: at + s.len(),
                starts_word: starts_word(text, at, &s),
            };
            h.record(before, edit, start + gap * n as u32);
            text.push(c);
        }
    }

    fn state(text: &str) -> TextState {
        TextState {
            text: text.into(),
            selected: text.len()..text.len(),
            reversed: false,
            upper: false,
            typed_in: 0,
        }
    }

    #[test]
    fn typing_undoes_a_word_at_a_time() {
        let mut h = TextHistory::default();
        let mut text = String::new();
        typed(
            &mut h,
            &mut text,
            "hello, brave world",
            Instant::now(),
            Duration::ZERO,
        );
        let mut seen = vec![];
        let mut now = state(&text);
        while let Some(back) = h.undo(now.clone()) {
            seen.push(back.text.clone());
            now = back;
        }
        assert_eq!(seen, ["hello, brave ", "hello, ", ""]);
        let mut again = vec![];
        while let Some(on) = h.redo(now.clone()) {
            again.push(on.text.clone());
            now = on;
        }
        assert_eq!(again, ["hello, ", "hello, brave ", "hello, brave world"]);
    }

    #[test]
    fn a_pause_or_a_move_of_the_caret_starts_a_step() {
        let start = Instant::now();
        let mut h = TextHistory::default();
        let mut text = String::new();
        typed(&mut h, &mut text, "abcd", start, UNDO_PAUSE * 2);
        assert_eq!(h.undo.len(), 4, "each key after a pause is a step");

        let mut h = TextHistory::default();
        h.record(
            state(""),
            TextEdit::Type {
                caret: 1,
                starts_word: true,
            },
            start,
        );
        // The caret went back to the start before the next key.
        let moved = TextState {
            text: "a".into(),
            selected: 0..0,
            reversed: false,
            upper: false,
            typed_in: 0,
        };
        h.record(
            moved,
            TextEdit::Type {
                caret: 1,
                starts_word: false,
            },
            start,
        );
        assert_eq!(h.undo.len(), 2);
    }

    #[test]
    fn keys_erased_join_the_word_but_a_whole_edit_stands_alone() {
        let start = Instant::now();
        let mut h = TextHistory::default();
        let mut text = String::new();
        typed(&mut h, &mut text, "helo", start, Duration::ZERO);
        h.record(state("helo"), TextEdit::Erase { caret: 3 }, start);
        text.pop();
        typed(&mut h, &mut text, "lo", start, Duration::ZERO);
        assert_eq!(h.undo.len(), 1, "a typo fixed is still the one word");
        h.record(state("hello"), TextEdit::Whole, start);
        h.record(state("hello there"), TextEdit::Whole, start);
        let typing = TextEdit::Type {
            caret: 12,
            starts_word: false,
        };
        h.record(state("hello there!"), typing, start);
        assert_eq!(h.undo.len(), 4, "a whole edit never joins, nor is joined");
    }

    /// What somebody else put in the text beside the steps is in every one
    /// of them, back and on again.
    #[test]
    fn what_is_put_in_beside_the_steps_stays_in_all_of_them() {
        let texts = ["a\nz\n", "a b\nz\n", "a b\nz y\n", "a b\nz y x\n"];
        let ring = || {
            let mut h = TextHistory::default();
            for text in &texts[..3] {
                h.record(state(text), TextEdit::Whole, Instant::now());
            }
            let now = h.undo(state(texts[3])).unwrap();
            assert_eq!(now.text, texts[2]);
            h
        };
        let mut h = ring();
        let puts = [(0..0, "New\n".to_string()), (4..4, "Mid\n".to_string())];
        h.put(texts[2], &puts, true);
        let mut now = state(&with_puts(texts[2], &puts));
        assert_eq!(now.text, "New\na b\nMid\nz y\n");
        for was in ["New\na b\nMid\nz\n", "New\na\nMid\nz\n"] {
            now = h.undo(now).unwrap();
            assert_eq!(now.text, was);
        }
        assert!(!h.can_undo());
        for on in ["a b\nMid\nz\n", "a b\nMid\nz y\n", "a b\nMid\nz y x\n"] {
            now = h.redo(now).unwrap();
            assert_eq!(now.text, format!("New\n{on}"));
        }

        // Where a step wrote over the same place, it goes no further back;
        // what the page itself put there goes with the step.
        let puts = [(1..3, " c".to_string())];
        let mut h = ring();
        h.put(texts[2], &puts, true);
        let now = h.undo(state("a c\nz y\n")).unwrap();
        assert_eq!(now.text, "a c\nz\n");
        assert!(!h.can_undo());
        let mut h = ring();
        h.put(texts[2], &puts, false);
        let now = h.undo(state("a c\nz y\n")).unwrap();
        assert_eq!(h.undo(now).unwrap().text, texts[0]);
    }

    #[test]
    fn a_step_comes_back_with_what_it_was_typed_in() {
        let of = |text: &str, typed_in| TextState {
            typed_in,
            ..state(text)
        };
        let all = [of("a", 0), of("ab", 0), of("abc", 1), of("ab", 2)];
        let mut h = TextHistory::default();
        for state in &all[..3] {
            h.record(state.clone(), TextEdit::Whole, Instant::now());
        }
        let mut now = all[3].clone();
        for state in all[..3].iter().rev() {
            now = h.undo(now).unwrap();
            assert_eq!(now, *state);
        }
        h.put("a", &[(0..0, "new ".into())], true);
        now = of("new a", 0);
        for state in &all[1..] {
            now = h.redo(now).unwrap();
            assert_eq!(now.typed_in, state.typed_in);
        }
    }

    #[test]
    fn a_caret_keeps_its_line_as_lines_are_put_in() {
        let put = |at: Range<usize>, with: &str| [(at, with.to_string())];
        assert_eq!(put_at(&put(2..2, "new\n"), 2), 6);
        assert_eq!(put_at(&put(2..2, "\nnew"), 2), 2);
        assert_eq!(put_at(&put(2..5, "é"), 2), 2);
        assert_eq!(put_at(&put(2..5, "é"), 3), 2);
        assert_eq!(put_at(&put(2..5, "é"), 5), 4);
        assert_eq!(put_at(&put(2..5, "é"), 9), 8);
    }

    #[test]
    fn an_edit_after_undo_drops_the_redo_and_the_ring_keeps_its_depth() {
        let start = Instant::now();
        let mut h = TextHistory::default();
        for n in 0..UNDO_DEPTH + 5 {
            h.record(state(&n.to_string()), TextEdit::Whole, start);
        }
        assert_eq!(h.undo.len(), UNDO_DEPTH);
        let mut oldest = state("now");
        while let Some(back) = h.undo(oldest.clone()) {
            oldest = back;
        }
        assert_eq!(oldest.text, "5", "the oldest fell off");
        while h.redo(state("now")).is_some() {}
        let back = h.undo(state("now")).unwrap();
        assert!(h.redo(back.clone()).is_some());
        let back = h.undo(state("now")).unwrap();
        h.record(back, TextEdit::Whole, start);
        assert_eq!(h.redo(state("x")), None);
    }

    /// Whatever two texts have in common, down to halves of a letter, each
    /// comes back as it was, forwards and back.
    #[test]
    fn every_step_comes_back_as_it_stood() {
        let texts = [
            "", "a", "aa", "aaa", "ä", "ö", "aäa", "aöa", "日本", "日木", "aa", "", "ää", "ä",
            "aéa", "a©a",
        ];
        let start = Instant::now();
        let mut h = TextHistory::default();
        for t in &texts[..texts.len() - 1] {
            h.record(state(t), TextEdit::Whole, start);
        }
        let mut now = state(texts[texts.len() - 1]);
        for _ in 0..2 {
            for t in texts.iter().rev().skip(1) {
                now = h.undo(now).unwrap();
                assert_eq!(now, state(t));
            }
            for t in &texts[1..] {
                now = h.redo(now).unwrap();
                assert_eq!(now, state(t));
            }
        }
    }

    #[test]
    fn a_long_texts_steps_keep_only_what_changed() {
        let mut h = TextHistory::default();
        let mut text = "Words of a page. ".repeat(12_000);
        for _ in 0..UNDO_DEPTH {
            h.record(state(&text), TextEdit::Whole, Instant::now());
            text.insert_str(100_000, "more ");
        }
        let kept: usize = h.undo.below.iter().map(|o| o.was.len()).sum();
        assert_eq!(h.undo.len(), UNDO_DEPTH);
        assert!(kept < 10_000, "{kept} bytes kept beside the text itself");
    }

    #[test]
    fn what_joins_goes_on_with_the_step_before_it() {
        let start = Instant::now();
        let mut h = TextHistory::default();
        h.record(state("a"), TextEdit::Join, start);
        assert_eq!(h.undo.len(), 1, "with none before it, it is a step");
        h.record(state("ab"), TextEdit::Join, start);
        assert_eq!(h.undo.len(), 1);
        // After an undo the step before it is not its own.
        h.record(state("abc"), TextEdit::Whole, start);
        assert_eq!(h.undo(state("abcd")), Some(state("abc")));
        h.record(state("abc"), TextEdit::Join, start);
        assert_eq!((h.undo.len(), h.can_redo()), (2, false));
    }
}
