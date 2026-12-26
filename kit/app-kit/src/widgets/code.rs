//! A file's text with line numbers: read, selected and copied, and edited
//! when asked. CHROTE's editor rules: Tab inserts two spaces, Ctrl+S saves,
//! Escape asks (the owner decides what it means). Only the lines in view
//! are shaped, so a long file costs what a screenful does. Code is
//! coloured by its language ([`super::syntax`]). Any page may make one
//! (`cx.new(Code::new)`) and hear its [`CodeEvent`]s.
//!
//! Its typing is its own and not the core the text field has: here a word is
//! a run of letters, digits and `_`, a step is one character and not one
//! letter, a new line is a step of its own to undo, and composed text is
//! noted for undo when it is finished, not when it begins.

use super::merge::{line_puts, word_puts};
use super::pane;
use super::syntax::{self, Carry, Lang, Token};
use super::typing;
use super::undo::{Forgotten, TextEdit, TextHistory, TextState, put_at, starts_word};
use crate::theme::{FAMILY, Theme, alpha, size, theme};
use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId, Hsla, KeyDownEvent,
    LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, ScrollEvent, ShapedLine,
    SharedString, Style, TextRun, UTF16Selection, Window, div, fill, point, prelude::*, px,
    relative, size as sz,
};
use std::ops::Range;
use std::time::Instant;

/// In its key context while it is edited, not only read.
pub const EDITING: &str = "Editing";

/// A tab shows as this many spaces.
const TAB_SHOWN: usize = 4;
/// Tab inserts this (CHROTE Editor.tsx).
const INDENT: &str = "  ";
/// Lines kept in view above a line gone to.
const GO_TO_CONTEXT: usize = 3;
/// A change mark's width beside the line numbers, and the wash a new
/// line's text lies on.
const MARK_W: f32 = 3.;
const MARK_WASH: f32 = 0.07;
/// The ruler at the right edge: the whole file's changes and finds at a
/// glance and a click away, beside the scroll thumb.
const RULER_W: f32 = 10.;
/// A found stretch's wash, in the terminal's yellow as finds are elsewhere.
pub(super) const FOUND_WASH: f32 = 0.22;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeEvent {
    Changed,
    Save,
    /// Escape: the owner asks or closes.
    Escape,
    /// Another line is at the top of the view, or the caret moved to
    /// another line: what follows the place read (an outline) looks again.
    Moved,
}

/// Where a reader was in the text: the row at the top and what was
/// selected, to come back to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place {
    pub top: f32,
    pub selected: Range<usize>,
}

/// What changed at a line since the last commit, marked beside its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// The line is new or changed.
    New,
    /// Lines were taken out just before this one.
    Gone,
}

impl Mark {
    pub fn colour(self, t: &Theme) -> Hsla {
        match self {
            Mark::New => t.done,
            Mark::Gone => t.error,
        }
    }
}

/// Where each run of changes starts: the first line of a run of marked
/// lines, in order. A change in view is a run's start, not its every line.
pub fn change_starts(marks: &[(usize, Mark)]) -> Vec<usize> {
    let mut out: Vec<usize> = vec![];
    let mut last: Option<usize> = None;
    for &(line, _) in marks {
        if last.is_none_or(|l| line > l + 1) {
            out.push(line);
        }
        last = Some(line);
    }
    out.dedup();
    out
}

pub struct Code {
    focus: FocusHandle,
    /// Lines changed since the last commit, by line (0-based), in order.
    marks: Vec<(usize, Mark)>,
    text: String,
    /// Where each line starts.
    starts: Vec<usize>,
    /// The language it is coloured as, and what each line starts inside;
    /// none past `syntax::MAX_BYTES`.
    lang: Option<&'static Lang>,
    carries: Vec<Carry>,
    pub editable: bool,
    selected: Range<usize>,
    reversed: bool,
    marked: Option<Range<usize>>,
    /// The first row in view, fractional, and the horizontal offset. A row
    /// is a line, or with `wrap` one stretch of a long line.
    top: f32,
    left: Pixels,
    history: TextHistory,
    typed_in: usize,
    selecting: bool,
    /// Show the last lines once the view knows how many it holds.
    end_pending: bool,
    /// Where the text (after the gutter) was last drawn, and its metrics.
    area: Option<Bounds<Pixels>>,
    /// Where the ruler was drawn, to take a click.
    ruler: Option<Bounds<Pixels>>,
    char_w: Pixels,
    /// Long lines go on in rows under them instead of past the edge.
    wrap: bool,
    /// Letters a wrapped row holds, as last drawn; none before.
    cols: usize,
    /// The first row of each line, and the count of rows after the last.
    row_starts: Vec<usize>,
    /// What a new width last kept at the top: the `top` it made, the line,
    /// the letter of it and how far into the row. Until something else
    /// scrolls, the next width is found from the same letter, so an edge
    /// dragged through many widths does not creep.
    kept: Option<(f32, usize, usize, f32)>,
    /// Stretches a find found, washed in the text and marked on the ruler.
    found: Vec<Range<usize>>,
    /// The line at the top and the caret's line as last told (`Moved`).
    told: (usize, usize),
    /// The text's size in pixels: `size::TEXT` unless the view zooms it.
    text_px: f32,
    /// Written as prose, not code: no line numbers and no band on the
    /// caret's line.
    prose: bool,
}

impl EventEmitter<CodeEvent> for Code {}

impl Focusable for Code {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn line_height(text_px: f32) -> Pixels {
    px((text_px * 1.55).round())
}

/// Letters a wrapped line's later rows stand in by, under its own indent
/// as an editor's do; none when the indent would leave a row too little.
fn hang_of(shown: &str, cols: usize) -> usize {
    let indent = shown.chars().take_while(|c| *c == ' ').count();
    if cols == 0 || indent + HANG_ROOM > cols {
        0
    } else {
        indent
    }
}

/// The fewest letters a hanging row keeps beside its indent.
const HANG_ROOM: usize = 16;

/// A shown line cut into rows of at most `cols` letters (none: one row),
/// in bytes: after the last space that fits, or mid-word when a word is
/// longer than a row. Rows after the first hold their indent fewer.
fn segments_of(shown: &str, cols: usize) -> Vec<Range<usize>> {
    if cols == 0 {
        return vec![0..shown.len()];
    }
    let hang = hang_of(shown, cols);
    let chars: Vec<(usize, char)> = shown.char_indices().collect();
    let byte = |k: usize| chars.get(k).map_or(shown.len(), |c| c.0);
    let mut out = vec![];
    let mut start = 0;
    loop {
        // The first row holds its indent; later rows stand under it.
        let (room, lead) = if out.is_empty() {
            (cols, hang)
        } else {
            (cols - hang, 0)
        };
        if chars.len() - start <= room {
            break;
        }
        let end = start + room;
        let cut = (start + lead + 1..=end)
            .rev()
            .find(|&k| chars[k - 1].1 == ' ')
            .unwrap_or(end);
        out.push(byte(start)..byte(cut));
        start = cut;
    }
    out.push(byte(start)..shown.len());
    out
}

/// Line starts of `text`.
fn starts_of(text: &str) -> Vec<usize> {
    std::iter::once(0)
        .chain(text.match_indices('\n').map(|(i, _)| i + 1))
        .collect()
}

/// Where `pos` stands once `cut` bytes at `at` are taken out.
fn shift_back(pos: usize, at: usize, cut: usize) -> usize {
    if pos >= at + cut {
        pos - cut
    } else if pos > at {
        at
    } else {
        pos
    }
}

/// A line as shown (tabs as spaces), and how a byte in it maps to a shown
/// byte.
fn expand(line: &str) -> String {
    line.replace('\t', &" ".repeat(TAB_SHOWN))
}

fn to_shown(line: &str, at: usize) -> usize {
    at + line[..at.min(line.len())].matches('\t').count() * (TAB_SHOWN - 1)
}

fn from_shown(line: &str, shown: usize) -> usize {
    let mut s = 0;
    for (i, c) in line.char_indices() {
        let w = if c == '\t' { TAB_SHOWN } else { c.len_utf8() };
        if s + w > shown {
            return if shown - s > w / 2 && c == '\t' {
                i + 1
            } else {
                i
            };
        }
        s += w;
    }
    line.len()
}

impl Code {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle().tab_stop(true),
            marks: vec![],
            text: String::new(),
            starts: vec![0],
            lang: None,
            carries: vec![],
            editable: false,
            selected: 0..0,
            reversed: false,
            marked: None,
            top: 0.,
            left: px(0.),
            history: TextHistory::default(),
            typed_in: 0,
            selecting: false,
            end_pending: false,
            area: None,
            char_w: px(8.),
            wrap: false,
            cols: 0,
            row_starts: vec![0, 1],
            kept: None,
            found: vec![],
            text_px: size::TEXT,
            told: (0, 0),
            ruler: None,
            prose: false,
        }
    }

    /// Where the reader is: to come back to with [`Code::set_place`].
    pub fn place(&self) -> Place {
        Place {
            top: self.top,
            selected: self.selected.clone(),
        }
    }

    /// Back where the reader was, as far as the text still reaches.
    pub fn set_place(&mut self, place: &Place, cx: &mut Context<Self>) {
        let len = self.text.len();
        let s = self.text.floor_char_boundary(place.selected.start.min(len));
        let e = self.text.floor_char_boundary(place.selected.end.min(len));
        self.selected = s..e;
        self.reversed = false;
        self.top = place
            .top
            .clamp(0., self.rows_total().saturating_sub(1) as f32);
        cx.notify();
    }

    /// The line the caret is on (0-based).
    pub fn cursor_line(&self) -> usize {
        self.line_of(self.cursor())
    }

    /// What is selected, as text.
    pub fn selected_text(&self) -> &str {
        &self.text[self.selected.clone()]
    }

    pub fn selection(&self) -> Range<usize> {
        self.selected.clone()
    }

    /// Where the caret was last drawn, in the window: for what the owner
    /// shows beside it (a completion). None before it is drawn.
    pub fn caret_bounds(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let at = self.to_utf16(self.cursor());
        self.bounds_for_range(at..at, Bounds::default(), window, cx)
    }

    /// Washes the stretches a find found (in order, apart), none to clear.
    pub fn set_found(&mut self, found: Vec<Range<usize>>, cx: &mut Context<Self>) {
        if self.found != found {
            self.found = found;
            cx.notify();
        }
    }

    /// Selects `r` and brings it into view, a few lines above it.
    pub fn select(&mut self, r: Range<usize>, cx: &mut Context<Self>) {
        let len = self.text.len();
        self.selected = self.text.floor_char_boundary(r.start.min(len))
            ..self.text.floor_char_boundary(r.end.min(len));
        self.reversed = false;
        let n = self.line_of(self.selected.start);
        let row = self.row_starts[n] as f32;
        let rows = self.rows_in_view() as f32;
        // Out of view, or on the top row with nothing seen above it: shown
        // with whole lines before it (counted in lines, so wrapping keeps
        // them).
        if (row <= self.top && n > 0) || row >= self.top + rows - 1. {
            self.top = self.row_starts[n.saturating_sub(GO_TO_CONTEXT)] as f32;
        }
        self.reveal();
        self.tell_moved(cx);
        cx.notify();
    }

    /// Puts `with` in place of each of `ranges` (in order, apart) as one
    /// step to undo. Only while editing.
    pub fn replace_all(&mut self, ranges: &[Range<usize>], with: &str, cx: &mut Context<Self>) {
        if !self.editable || ranges.is_empty() {
            return;
        }
        self.snapshot(TextEdit::Whole);
        for r in ranges.iter().rev() {
            if r.end <= self.text.len() {
                self.text.replace_range(r.clone(), with);
            }
        }
        let at = ranges[0].start + with.len();
        self.after_change(at..at, cx);
    }

    /// Makes the text `text` beside the steps to undo, as
    /// [`Document::amend`](super::document::Document::amend) does.
    pub fn amend(&mut self, text: &str, cx: &mut Context<Self>) {
        self.put_beside(text, false, cx);
    }

    /// Makes the text `text`, which has what somebody else wrote besides, as
    /// [`Document::join`](super::document::Document::join) does.
    pub fn join(&mut self, text: &str, cx: &mut Context<Self>) -> Forgotten {
        self.put_beside(text, true, cx)
    }

    /// Makes the text `text` as one step to undo, the selection where it was
    /// in the words. It is the page's own doing, so also where nobody types.
    pub fn change_to(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.text == text {
            return;
        }
        let puts = line_puts(&self.text, text);
        let place = |at| put_at(&puts, at);
        let chosen = place(self.selected.start)..place(self.selected.end);
        self.snapshot(TextEdit::Whole);
        self.text = text.to_owned();
        self.after_change(chosen, cx);
    }

    fn put_beside(&mut self, text: &str, stays: bool, cx: &mut Context<Self>) -> Forgotten {
        if self.text == text {
            return Forgotten::default();
        }
        let puts = word_puts(&self.text, text);
        let forgotten = self.history.put(&self.text, &puts, stays);
        for r in [&mut self.selected].into_iter().chain(&mut self.marked) {
            *r = put_at(&puts, r.start)..put_at(&puts, r.end);
        }
        self.text = text.to_owned();
        self.reindex();
        cx.notify();
        forgotten
    }

    /// The text was changed in place: find its lines again, select `sel`.
    fn after_change(&mut self, sel: Range<usize>, cx: &mut Context<Self>) {
        self.reindex();
        let len = self.text.len();
        self.selected = sel.start.min(len)..sel.end.min(len);
        self.reversed = false;
        // Where text was being composed is no longer there.
        self.marked = None;
        self.history.seal();
        self.reveal();
        cx.emit(CodeEvent::Changed);
        cx.notify();
    }

    /// The lines the selection touches (or the caret's line), 0-based.
    fn touched_lines(&self) -> Range<usize> {
        let first = self.line_of(self.selected.start);
        let mut last = self.line_of(self.selected.end);
        if last > first && self.starts[last] == self.selected.end {
            last -= 1;
        }
        first..last + 1
    }

    /// Indents the touched lines by one step, or takes one step out.
    fn indent_lines(&mut self, out: bool, cx: &mut Context<Self>) {
        let lines = self.touched_lines();
        let caret = self.selected.is_empty();
        self.snapshot(TextEdit::Whole);
        let (mut start, mut end) = (self.selected.start, self.selected.end);
        // From the last line up, so the earlier lines' starts still hold.
        for n in lines.rev() {
            let at = self.starts[n];
            let line = &self.text[self.line_range(n)];
            if out {
                let cut = if line.starts_with('\t') {
                    1
                } else {
                    (line.len() - line.trim_start_matches(' ').len()).min(INDENT.len())
                };
                if cut == 0 {
                    continue;
                }
                self.text.replace_range(at..at + cut, "");
                start = shift_back(start, at, cut);
                end = shift_back(end, at, cut);
            } else {
                if line.is_empty() && !caret {
                    continue;
                }
                self.text.insert_str(at, INDENT);
                if start > at || (start == at && caret) {
                    start += INDENT.len();
                }
                if end > at || (end == at && caret) {
                    end += INDENT.len();
                }
            }
        }
        self.after_change(start..end, cx);
    }

    /// Comments the touched lines out with the language's line comment, or
    /// back in when every one of them is commented.
    fn toggle_comment(&mut self, cx: &mut Context<Self>) {
        let Some(mark) = self.lang.and_then(|l| l.comment()) else {
            return;
        };
        let lines = self.touched_lines();
        let filled: Vec<usize> = lines
            .clone()
            .filter(|&n| !self.text[self.line_range(n)].trim().is_empty())
            .collect();
        if filled.is_empty() {
            return;
        }
        let commented = filled
            .iter()
            .all(|&n| self.text[self.line_range(n)].trim_start().starts_with(mark));
        // Comments go in at the least indent, so a block stays lined up.
        let indent = filled
            .iter()
            .map(|&n| {
                let l = &self.text[self.line_range(n)];
                l.len() - l.trim_start().len()
            })
            .min()
            .unwrap_or(0);
        self.snapshot(TextEdit::Whole);
        let (mut start, mut end) = (self.selected.start, self.selected.end);
        for &n in filled.iter().rev() {
            let r = self.line_range(n);
            if commented {
                let line = &self.text[r.clone()];
                let at = r.start + (line.len() - line.trim_start().len());
                let mut cut = mark.len();
                if self.text[at + cut..].starts_with(' ') {
                    cut += 1;
                }
                self.text.replace_range(at..at + cut, "");
                start = shift_back(start, at, cut);
                end = shift_back(end, at, cut);
            } else {
                let at = r.start + indent;
                let put = format!("{mark} ");
                self.text.insert_str(at, &put);
                if start > at {
                    start += put.len();
                }
                if end >= at {
                    end += put.len();
                }
            }
        }
        self.after_change(start..end, cx);
    }

    /// Tells the owner when another line is at the top or holds the caret.
    fn tell_moved(&mut self, cx: &mut Context<Self>) {
        let now = (self.top_line(), self.cursor_line());
        if now != self.told {
            self.told = now;
            cx.emit(CodeEvent::Moved);
        }
    }

    /// Wraps long lines, or lets them run past the edge to scroll to.
    pub fn set_wrap(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.wrap != on {
            let (line, _) = self.line_at_row(self.top);
            self.wrap = on;
            self.left = px(0.);
            self.rows_again();
            self.top = self.row_starts[line] as f32;
            cx.notify();
        }
    }

    pub fn wraps(&self) -> bool {
        self.wrap
    }

    /// Shows the text as prose, as a note is written: no line numbers and
    /// no band on the caret's line.
    pub fn set_prose(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.prose != on {
            self.prose = on;
            cx.notify();
        }
    }

    /// Draws the text at `text_px` pixels (a zoom), keeping the line at the
    /// top in view.
    pub fn set_text_size(&mut self, text_px: f32, cx: &mut Context<Self>) {
        if self.text_px != text_px {
            self.text_px = text_px;
            cx.notify();
        }
    }

    pub fn text_size(&self) -> f32 {
        self.text_px
    }

    /// Letters line `n` shows, tabs as spaces.
    fn shown_len(&self, n: usize) -> usize {
        let line = &self.text[self.line_range(n)];
        line.chars().count() + line.matches('\t').count() * (TAB_SHOWN - 1)
    }

    /// Finds the rows again, after the text or the width changed.
    fn rows_again(&mut self) {
        let lines = self.starts.len();
        let cols = if self.wrap { self.cols } else { 0 };
        let mut starts = Vec::with_capacity(lines + 1);
        let mut row = 0;
        for n in 0..lines {
            starts.push(row);
            row += if cols == 0 || self.shown_len(n) <= cols {
                1
            } else {
                let r = self.line_range(n);
                segments_of(&expand(&self.text[r]), cols).len()
            };
        }
        starts.push(row);
        self.row_starts = starts;
        self.kept = None;
    }

    /// The rows the text takes, wrapped as last drawn.
    pub fn rows(&self) -> usize {
        self.rows_total()
    }

    fn rows_total(&self) -> usize {
        *self.row_starts.last().unwrap_or(&1)
    }

    /// The line row `row` is in, and which of its rows it is.
    fn line_at_row(&self, row: f32) -> (usize, usize) {
        let row = (row.max(0.) as usize).min(self.rows_total().saturating_sub(1));
        let n = match self.row_starts.binary_search(&row) {
            Ok(i) => i,
            Err(i) => i - 1,
        }
        .min(self.starts.len() - 1);
        (n, row - self.row_starts[n])
    }

    /// The stretches of a shown line each row draws, in bytes of it.
    fn segments(&self, shown: &str) -> Vec<Range<usize>> {
        segments_of(shown, if self.wrap { self.cols } else { 0 })
    }

    /// How far right row `k` of a shown line starts: a later row of a
    /// wrapped line stands under the line's indent.
    fn row_x(&self, shown: &str, k: usize, char_w: Pixels) -> Pixels {
        match (self.wrap, k) {
            (true, 1..) => char_w * hang_of(shown, self.cols) as f32,
            _ => px(0.),
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Colours the text as `lang`, or not at all.
    /// The language its text is coloured as, when any.
    pub fn lang(&self) -> Option<&'static Lang> {
        self.lang
    }

    pub fn set_lang(&mut self, lang: Option<&'static Lang>, cx: &mut Context<Self>) {
        self.lang = lang;
        self.reindex();
        cx.notify();
    }

    /// Finds the lines again after the text changed.
    fn reindex(&mut self) {
        self.starts = starts_of(&self.text);
        self.rows_again();
        self.carries = match self.lang {
            Some(lang) if !lang.is_json() && self.text.len() <= syntax::MAX_BYTES => {
                syntax::carries(lang, &self.text)
            }
            _ => vec![],
        };
    }

    /// Line `n`'s coloured stretches, in bytes of the line.
    fn tokens(&self, n: usize) -> Vec<(Range<usize>, Token)> {
        match (self.lang, self.carries.get(n)) {
            (Some(lang), _) if lang.is_json() => {
                syntax::spans(lang, &self.text[self.line_range(n)], Carry::Nothing).0
            }
            (Some(lang), Some(carry)) => {
                syntax::spans(lang, &self.text[self.line_range(n)], *carry).0
            }
            _ => vec![],
        }
    }

    /// Shows new text from its first line, nothing selected.
    pub fn set(&mut self, text: &str, cx: &mut Context<Self>) {
        self.text = text.to_string();
        self.reindex();
        self.selected = 0..0;
        self.reversed = false;
        self.marked = None;
        self.found.clear();
        self.top = 0.;
        self.left = px(0.);
        self.end_pending = false;
        self.history.clear();
        self.typed_in = 0;
        cx.notify();
    }

    /// Shows new text where the reader was: the same first line, or still
    /// the end while the end was in view, so a log being written follows.
    pub fn reload(&mut self, text: &str, cx: &mut Context<Self>) {
        let (follow, top, left) = (self.at_end(), self.top, self.left);
        self.set(text, cx);
        if follow {
            self.show_end(cx);
        } else {
            self.top = top.min(self.rows_total().saturating_sub(1) as f32);
            self.left = left;
        }
    }

    /// Whether the last line is in view.
    pub fn at_end(&self) -> bool {
        self.top.max(0.) as usize + self.rows_in_view() >= self.rows_total()
    }

    /// Scrolls so the last lines fill the view.
    pub fn show_end(&mut self, cx: &mut Context<Self>) {
        self.top = self.end_top();
        self.end_pending = self.area.is_none();
        cx.notify();
    }

    fn end_top(&self) -> f32 {
        self.rows_total().saturating_sub(self.rows_in_view()) as f32
    }

    /// Gives the view the keyboard.
    pub fn focus(this: &Entity<Code>, window: &mut Window, cx: &mut App) {
        let handle = this.read(cx).focus.clone();
        window.focus(&handle, cx);
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    /// The first line in view (0-based).
    pub fn top_line(&self) -> usize {
        self.line_at_row(self.top).0
    }

    /// Whether it may be typed in, the caret and the keyboard left alone.
    pub fn set_editable(&mut self, on: bool, cx: &mut Context<Self>) {
        self.editable = on;
        cx.notify();
    }

    /// Turns editing on or off. On, the caret lands at the start of the
    /// line being read, and the keyboard comes here.
    pub fn edit(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.editable = on;
        if on {
            let at = self.starts[self.top_line().min(self.starts.len() - 1)];
            self.selected = at..at;
            self.reversed = false;
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    /// Scrolls so line `n` (0-based) is the first in view.
    pub fn show_line(&mut self, n: usize, cx: &mut Context<Self>) {
        self.top = self.row_starts[n.min(self.starts.len().saturating_sub(1))] as f32;
        self.tell_moved(cx);
        cx.notify();
    }

    /// Marks the lines changed since the last commit (0-based, in order).
    pub fn set_marks(&mut self, mut marks: Vec<(usize, Mark)>, cx: &mut Context<Self>) {
        marks.sort_by_key(|m| m.0);
        if self.marks != marks {
            self.marks = marks;
            cx.notify();
        }
    }

    pub fn marks(&self) -> &[(usize, Mark)] {
        &self.marks
    }

    /// Scrolls to the next change below the lines in view's top (or the one
    /// above it), a few lines of what is around it above. False when there
    /// is none that way.
    pub fn step_change(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        let starts = change_starts(&self.marks);
        // The change shown now stands GO_TO_CONTEXT lines under the top.
        let here = self.top_line() + GO_TO_CONTEXT;
        let next = if forward {
            starts.into_iter().find(|&s| s > here)
        } else {
            starts.into_iter().rev().find(|&s| s < here)
        };
        match next {
            Some(line) => {
                self.show_line(line.saturating_sub(GO_TO_CONTEXT), cx);
                true
            }
            None => false,
        }
    }

    /// Goes to line `n` (0-based): it is selected, with a few lines above
    /// it in view.
    pub fn go_to_line(&mut self, n: usize, cx: &mut Context<Self>) {
        let n = n.min(self.starts.len().saturating_sub(1));
        self.selected = self.line_range(n);
        self.reversed = false;
        self.show_line(n.saturating_sub(GO_TO_CONTEXT), cx);
    }

    /// Goes to column `column` (0-based, in characters) of line `n`
    /// (0-based), where a compiler or agent points: the word starting
    /// there is selected, or the one character where no word starts, with
    /// a few lines above it in view. A column past the line's end goes to
    /// the line.
    pub fn go_to_column(&mut self, n: usize, column: usize, cx: &mut Context<Self>) {
        let n = n.min(self.starts.len().saturating_sub(1));
        let line = self.line_range(n);
        let text = &self.text[line.clone()];
        let Some((at, c)) = text.char_indices().nth(column) else {
            return self.go_to_line(n, cx);
        };
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let end = if word(c) {
            text[at..]
                .char_indices()
                .find(|(_, c)| !word(*c))
                .map_or(text.len(), |(i, _)| at + i)
        } else {
            at + c.len_utf8()
        };
        self.selected = line.start + at..line.start + end;
        self.reversed = false;
        self.show_line(n.saturating_sub(GO_TO_CONTEXT), cx);
    }

    /// The first and last line (1-based) the selection covers, or none
    /// while nothing is selected. A selection ending where a line starts
    /// does not cover that line.
    pub fn selected_lines(&self) -> Option<(usize, usize)> {
        if self.selected.is_empty() {
            return None;
        }
        let first = self.line_of(self.selected.start);
        let mut last = self.line_of(self.selected.end);
        if last > first && self.starts[last] == self.selected.end {
            last -= 1;
        }
        Some((first + 1, last + 1))
    }

    fn line_of(&self, at: usize) -> usize {
        match self.starts.binary_search(&at) {
            Ok(i) => i,
            Err(i) => i - 1,
        }
    }

    fn line_range(&self, n: usize) -> Range<usize> {
        let start = self.starts[n];
        let end = self
            .starts
            .get(n + 1)
            .map(|s| s - 1)
            .unwrap_or(self.text.len());
        start..end
    }

    fn cursor(&self) -> usize {
        if self.reversed {
            self.selected.start
        } else {
            self.selected.end
        }
    }

    fn rows_in_view(&self) -> usize {
        self.area
            .map(|b| (b.size.height / line_height(self.text_px)).floor() as usize)
            .unwrap_or(20)
            .max(1)
    }

    fn reveal(&mut self) {
        let n = self.line_of(self.cursor());
        let r = self.line_range(n);
        let col = to_shown(&self.text[r.clone()], self.cursor() - r.start);
        let mut line = self.row_starts[n] as f32;
        if self.wrap && self.cols > 0 {
            let segs = self.segments(&expand(&self.text[r.clone()]));
            line += segs.iter().rposition(|s| s.start <= col).unwrap_or(0) as f32;
        }
        let rows = self.rows_in_view() as f32;
        if line < self.top {
            self.top = line;
        } else if line >= self.top + rows {
            self.top = line - rows + 1.;
        }
        if let Some(b) = self.area
            && !self.wrap
        {
            let x = self.char_w * col as f32;
            if x < self.left {
                self.left = (x - self.char_w * 8.).max(px(0.));
            } else if x > self.left + b.size.width - self.char_w * 2. {
                self.left = x - b.size.width + self.char_w * 8.;
            }
        }
    }

    fn move_to(&mut self, at: usize, select: bool, cx: &mut Context<Self>) {
        let at = self.text.floor_char_boundary(at.min(self.text.len()));
        if select {
            if self.reversed {
                self.selected.start = at;
            } else {
                self.selected.end = at;
            }
            if self.selected.end < self.selected.start {
                self.reversed = !self.reversed;
                self.selected = self.selected.end..self.selected.start;
            }
        } else {
            self.selected = at..at;
            self.reversed = false;
        }
        self.reveal();
        cx.notify();
    }

    fn previous(&self, at: usize) -> usize {
        self.text[..at]
            .char_indices()
            .next_back()
            .map(|(i, _)| i)
            .unwrap_or(0)
    }

    fn next(&self, at: usize) -> usize {
        self.text[at..]
            .chars()
            .next()
            .map(|c| at + c.len_utf8())
            .unwrap_or(at)
    }

    fn word_left(&self, at: usize) -> usize {
        let before = &self.text[..at];
        let trimmed = before.trim_end_matches(|c: char| !c.is_alphanumeric() && c != '_');
        trimmed
            .rfind(|c: char| !c.is_alphanumeric() && c != '_')
            .map(|i| i + trimmed[i..].chars().next().map_or(1, char::len_utf8))
            .unwrap_or(0)
    }

    fn word_right(&self, at: usize) -> usize {
        let after = &self.text[at..];
        let skip = after.len()
            - after
                .trim_start_matches(|c: char| !c.is_alphanumeric() && c != '_')
                .len();
        let rest = &after[skip..];
        at + skip
            + rest
                .find(|c: char| !c.is_alphanumeric() && c != '_')
                .unwrap_or(rest.len())
    }

    /// The position `rows` lines away at the same shown column.
    fn vertical(&self, rows: isize) -> usize {
        let n = self.line_of(self.cursor());
        let r = self.line_range(n);
        let col = to_shown(&self.text[r.clone()], self.cursor() - r.start);
        let m = (n as isize + rows).clamp(0, self.starts.len() as isize - 1) as usize;
        if m == n {
            return if rows < 0 { 0 } else { self.text.len() };
        }
        let r = self.line_range(m);
        r.start + from_shown(&self.text[r.clone()], col)
    }

    /// Which of the page's own texts it is typed in, by a number the page
    /// gave with [`set_typed_in`](Self::set_typed_in): undoing a step takes
    /// it back to the one of the text that comes back.
    pub fn typed_in(&self) -> usize {
        self.typed_in
    }

    pub fn set_typed_in(&mut self, n: usize) {
        self.typed_in = n;
    }

    /// The text as it stands, for the steps to undo.
    fn text_state(&self) -> TextState {
        TextState {
            text: self.text.clone(),
            selected: self.selected.clone(),
            reversed: self.reversed,
            upper: false,
            typed_in: self.typed_in,
        }
    }

    /// Notes the text as it stands before `edit` changes it.
    fn snapshot(&mut self, edit: TextEdit) {
        self.history.record(self.text_state(), edit, Instant::now());
    }

    fn replace(&mut self, r: Range<usize>, s: &str, cx: &mut Context<Self>) {
        self.text.replace_range(r.clone(), s);
        self.reindex();
        let at = r.start + s.len();
        self.selected = at..at;
        self.reversed = false;
        self.reveal();
        cx.emit(CodeEvent::Changed);
        cx.notify();
    }

    fn insert(&mut self, s: &str, cx: &mut Context<Self>) {
        if !self.editable {
            return;
        }
        if let Some(r) = self.marked.take() {
            // Composing noted the step when it began.
            return self.replace(r, s, cx);
        }
        let r = self.selected.clone();
        self.snapshot(if s.chars().count() == 1 && s != "\n" {
            TextEdit::Type {
                caret: r.start + s.len(),
                starts_word: starts_word(&self.text, r.start, s),
            }
        } else {
            TextEdit::Whole
        });
        self.replace(r, s, cx);
    }

    fn erase(&mut self, to: usize, cx: &mut Context<Self>) {
        if !self.editable {
            return;
        }
        let r = if self.selected.is_empty() {
            let c = self.cursor();
            c.min(to)..c.max(to)
        } else {
            self.selected.clone()
        };
        if r.is_empty() {
            return;
        }
        // One key's character joins the keys typed; a word or a selection
        // is a step of its own.
        self.snapshot(if self.text[r.clone()].chars().count() == 1 {
            TextEdit::Erase { caret: r.start }
        } else {
            TextEdit::Whole
        });
        self.replace(r, "", cx);
    }

    fn restore(&mut self, back: bool, cx: &mut Context<Self>) {
        let now = self.text_state();
        let restored = if back {
            self.history.undo(now)
        } else {
            self.history.redo(now)
        };
        let Some(state) = restored else { return };
        self.text = state.text;
        self.selected = state.selected;
        self.reversed = state.reversed;
        self.typed_in = state.typed_in;
        self.marked = None;
        self.reindex();
        self.reveal();
        cx.emit(CodeEvent::Changed);
        cx.notify();
    }

    fn copy(&self, cx: &mut Context<Self>) {
        if !self.selected.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.text[self.selected.clone()].to_string(),
            ));
        }
    }

    /// The keys the text owns. Printable keys come through the input
    /// handler, so an input method works.
    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let m = k.modifiers;
        let ctrl = m.control || m.platform;
        let shift = m.shift;
        let c = self.cursor();
        let handled = match (k.key.as_str(), ctrl, m.alt) {
            ("s", true, false) => {
                cx.emit(CodeEvent::Save);
                true
            }
            ("escape", false, false) => {
                cx.emit(CodeEvent::Escape);
                true
            }
            ("c", true, false) | ("insert", true, false) => {
                self.copy(cx);
                true
            }
            ("a", true, false) => {
                self.selected = 0..self.text.len();
                self.reversed = false;
                cx.notify();
                true
            }
            ("x", true, false) if self.editable => {
                self.copy(cx);
                self.erase(c, cx);
                true
            }
            ("v", true, false) if self.editable => {
                if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    self.snapshot(TextEdit::Whole);
                    let r = self.selected.clone();
                    self.replace(r, &t.replace("\r\n", "\n"), cx);
                }
                true
            }
            ("insert", false, false) if shift && self.editable => {
                if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    self.snapshot(TextEdit::Whole);
                    let r = self.selected.clone();
                    self.replace(r, &t.replace("\r\n", "\n"), cx);
                }
                true
            }
            ("z", true, false) => {
                self.restore(!shift, cx);
                true
            }
            ("y", true, false) => {
                self.restore(false, cx);
                true
            }
            ("tab", false, false) if self.editable && shift => {
                self.indent_lines(true, cx);
                true
            }
            ("tab", false, false) if self.editable && self.touched_lines().len() > 1 => {
                self.indent_lines(false, cx);
                true
            }
            ("tab", false, false) if self.editable => {
                self.insert(INDENT, cx);
                true
            }
            ("]", true, false) if self.editable => {
                self.indent_lines(false, cx);
                true
            }
            ("[", true, false) if self.editable => {
                self.indent_lines(true, cx);
                true
            }
            ("/", true, false) if self.editable => {
                self.toggle_comment(cx);
                true
            }
            ("enter", false, false) if self.editable && !shift => {
                // A new line starts where the one before it did.
                let r = self.line_range(self.line_of(self.selected.start));
                let line = &self.text[r.start..self.selected.start.max(r.start)];
                let indent = &line[..line.len() - line.trim_start().len()];
                self.insert(&format!("\n{indent}"), cx);
                true
            }
            ("backspace", _, false) => {
                let to = if ctrl {
                    self.word_left(c)
                } else {
                    self.previous(c)
                };
                self.erase(to, cx);
                true
            }
            ("delete", _, false) => {
                let to = if ctrl {
                    self.word_right(c)
                } else {
                    self.next(c)
                };
                self.erase(to, cx);
                true
            }
            ("left", _, false) => {
                let at = if !shift && !self.selected.is_empty() {
                    self.selected.start
                } else if ctrl {
                    self.word_left(c)
                } else {
                    self.previous(c)
                };
                self.move_to(at, shift, cx);
                true
            }
            ("right", _, false) => {
                let at = if !shift && !self.selected.is_empty() {
                    self.selected.end
                } else if ctrl {
                    self.word_right(c)
                } else {
                    self.next(c)
                };
                self.move_to(at, shift, cx);
                true
            }
            ("up", false, false) | ("down", false, false) if !self.editable && !shift => {
                let by = if k.key == "up" { -1. } else { 1. };
                self.scroll_lines(by, cx);
                true
            }
            ("up", false, false) => {
                let at = self.vertical(-1);
                self.move_to(at, shift, cx);
                true
            }
            ("down", false, false) => {
                let at = self.vertical(1);
                self.move_to(at, shift, cx);
                true
            }
            ("pageup", false, false) | ("pagedown", false, false) => {
                let rows = self.rows_in_view().saturating_sub(1).max(1) as isize;
                let rows = if k.key == "pageup" { -rows } else { rows };
                if self.editable {
                    let at = self.vertical(rows);
                    self.move_to(at, shift, cx);
                } else {
                    self.scroll_lines(rows as f32, cx);
                }
                true
            }
            ("home", _, false) => {
                let at = if ctrl {
                    0
                } else {
                    let r = self.line_range(self.line_of(c));
                    // First Home goes to the indent, the next to the edge.
                    let indent = r.start
                        + (self.text[r.clone()].len() - self.text[r.clone()].trim_start().len());
                    if c == indent { r.start } else { indent }
                };
                if !self.editable && ctrl {
                    self.top = 0.;
                }
                self.move_to(at, shift, cx);
                true
            }
            ("end", _, false) => {
                let at = if ctrl {
                    self.text.len()
                } else {
                    self.line_range(self.line_of(c)).end
                };
                self.move_to(at, shift, cx);
                true
            }
            _ => false,
        };
        if handled {
            cx.stop_propagation();
            window.prevent_default();
            self.tell_moved(cx);
        }
    }

    fn scroll_lines(&mut self, by: f32, cx: &mut Context<Self>) {
        let max = (self.rows_total() as f32 - self.rows_in_view() as f32).max(0.);
        self.top = (self.top + by).clamp(0., max);
        self.tell_moved(cx);
        cx.notify();
    }

    fn wheel(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let d = e.delta.pixel_delta(line_height(self.text_px));
        let (dx, dy) = if e.modifiers.shift && d.x == px(0.) {
            (d.y, px(0.))
        } else {
            (d.x, d.y)
        };
        self.scroll_lines(-(dy / line_height(self.text_px)), cx);
        if !self.wrap {
            self.left = (self.left - dx).max(px(0.));
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn index_at(&self, p: Point<Pixels>, window: &mut Window) -> usize {
        let Some(b) = self.area else { return 0 };
        let row = ((p.y - b.origin.y) / line_height(self.text_px) + self.top).floor();
        let (n, k) = self.line_at_row(row);
        let r = self.line_range(n);
        let line = &self.text[r.clone()];
        let shown = expand(line);
        let segs = self.segments(&shown);
        let seg = segs[k.min(segs.len() - 1)].clone();
        let shaped = shape(window, self.text_px, &shown[seg.clone()], MEASURE, &[]);
        let lead = self.row_x(&shown, k.min(segs.len() - 1), self.char_w);
        let x = (p.x - b.origin.x + self.left - lead).max(px(0.));
        r.start + from_shown(line, seg.start + shaped.closest_index_for_x(x))
    }

    fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if let Some(r) = self.ruler.filter(|r| r.contains(&e.position)) {
            let at = ((e.position.y - r.origin.y) / r.size.height).clamp(0., 1.);
            let rows = self.rows_in_view() as f32;
            let max = (self.rows_total() as f32 - rows).max(0.);
            self.top = (at * self.rows_total() as f32 - rows / 2.).clamp(0., max);
            self.tell_moved(cx);
            cx.notify();
            return;
        }
        let at = self.index_at(e.position, window);
        if e.click_count >= 2 {
            let s = self.word_left(self.next(at));
            let end = self.word_right(at);
            self.selected = s.min(end)..end;
            self.reversed = false;
            cx.notify();
            return;
        }
        self.selecting = true;
        self.move_to(at, e.modifiers.shift, cx);
        self.tell_moved(cx);
    }

    fn mouse_move(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.selecting && e.pressed_button == Some(MouseButton::Left) {
            let at = self.index_at(e.position, window);
            self.move_to(at, true, cx);
        }
    }

    fn utf16_to(&self, o: usize) -> usize {
        typing::from_utf16(&self.text, o)
    }

    fn to_utf16(&self, o: usize) -> usize {
        typing::to_utf16(&self.text, o)
    }
}

/// Shaping only to measure: the colour is never drawn.
const MEASURE: gpui::Hsla = gpui::Hsla {
    h: 0.,
    s: 0.,
    l: 1.,
    a: 1.,
};

/// Shapes `text` in `color`, its `coloured` stretches (in order, apart) in
/// theirs.
fn shape(
    window: &mut Window,
    text_px: f32,
    text: &str,
    color: Hsla,
    coloured: &[(Range<usize>, Hsla)],
) -> ShapedLine {
    let text: SharedString = if text.is_empty() {
        " ".into()
    } else {
        text.to_string().into()
    };
    let run = |len: usize, color: Hsla| TextRun {
        len,
        font: gpui::font(FAMILY),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let mut runs = vec![];
    let mut at = 0;
    for (r, c) in coloured {
        if r.is_empty() || r.start < at || r.end > text.len() {
            continue;
        }
        if r.start > at {
            runs.push(run(r.start - at, color));
        }
        runs.push(run(r.len(), *c));
        at = r.end;
    }
    if at < text.len() || runs.is_empty() {
        runs.push(run(text.len() - at, color));
    }
    window
        .text_system()
        .shape_line(text, px(text_px), &runs, None)
}

impl EntityInputHandler for Code {
    fn text_for_range(
        &mut self,
        r: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let r = self.utf16_to(r.start)..self.utf16_to(r.end);
        actual.replace(self.to_utf16(r.start)..self.to_utf16(r.end));
        Some(self.text[r].to_string())
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.to_utf16(self.selected.start)..self.to_utf16(self.selected.end),
            reversed: self.reversed,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked
            .as_ref()
            .map(|r| self.to_utf16(r.start)..self.to_utf16(r.end))
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }
    fn replace_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.editable {
            return;
        }
        if let Some(r) = r {
            let r = self.utf16_to(r.start)..self.utf16_to(r.end);
            // What is being composed ends as this text.
            if self.marked.is_some() {
                self.marked = Some(r);
            } else {
                self.selected = r;
            }
        }
        let text = if text == "\r" { "\n" } else { text };
        self.insert(text, cx);
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        text: &str,
        _sel: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.editable {
            return;
        }
        // Composing starts a step: undo goes back to before it.
        if self.marked.is_none() {
            self.snapshot(TextEdit::Whole);
        }
        let r = r
            .map(|r| self.utf16_to(r.start)..self.utf16_to(r.end))
            .or(self.marked.clone())
            .unwrap_or(self.selected.clone());
        self.text.replace_range(r.clone(), text);
        self.reindex();
        self.marked = (!text.is_empty()).then(|| r.start..r.start + text.len());
        let at = r.start + text.len();
        self.selected = at..at;
        cx.notify();
    }
    fn bounds_for_range(
        &mut self,
        r: Range<usize>,
        _: Bounds<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let b = self.area?;
        let at = self.utf16_to(r.start);
        let n = self.line_of(at);
        let lr = self.line_range(n);
        let line = &self.text[lr.clone()];
        let shown = expand(line);
        let at_shown = to_shown(line, at - lr.start);
        let segs = self.segments(&shown);
        let k = segs
            .iter()
            .position(|s| at_shown < s.end)
            .unwrap_or(segs.len() - 1);
        let shaped = shape(window, self.text_px, &shown[segs[k].clone()], MEASURE, &[]);
        let x = shaped.x_for_index(at_shown - segs[k].start) + self.row_x(&shown, k, self.char_w);
        let y = ((self.row_starts[n] + k) as f32 - self.top) * line_height(self.text_px);
        Some(Bounds::new(
            point(b.origin.x + x - self.left, b.origin.y + y),
            sz(px(2.), line_height(self.text_px)),
        ))
    }
    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let i = self.index_at(p, window);
        Some(self.to_utf16(i))
    }
}

/// Code counts wrapped rows, the shared thumb counts pixels.
#[derive(Clone)]
struct CodeScroll(Entity<Code>);

impl pane::Scrolled for CodeScroll {
    fn view(&self, cx: &App) -> Bounds<Pixels> {
        let code = self.0.read(cx);
        let mut view = code.area.unwrap_or_default();
        view.size.width += px(2. * RULER_W);
        view
    }

    fn most(&self, cx: &App) -> Point<Pixels> {
        let code = self.0.read(cx);
        point(px(0.), code.end_top() * line_height(code.text_px))
    }

    fn offset(&self, cx: &App) -> Point<Pixels> {
        let code = self.0.read(cx);
        point(px(0.), -code.top * line_height(code.text_px))
    }

    fn set_offset(&self, offset: Point<Pixels>, cx: &mut App) {
        self.0.update(cx, |code, cx| {
            code.top = (-offset.y / line_height(code.text_px)).clamp(0., code.end_top());
            code.tell_moved(cx);
            cx.notify();
        });
    }
}

struct CodeElement {
    code: Entity<Code>,
}

struct Painted {
    gutter: Vec<(Point<Pixels>, ShapedLine)>,
    /// The change marks beside the line numbers.
    bars: Vec<gpui::PaintQuad>,
    lines: Vec<(Point<Pixels>, ShapedLine)>,
    quads: Vec<gpui::PaintQuad>,
    caret: Option<gpui::PaintQuad>,
    /// The ruler at the right edge and what it marks.
    ruler: Vec<gpui::PaintQuad>,
    area: Bounds<Pixels>,
}

impl IntoElement for CodeElement {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for CodeElement {
    type RequestLayoutState = ();
    type PrepaintState = Painted;
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Painted {
        let t = theme(cx).clone();
        let c = self.code.read(cx);
        let tp = c.text_px;
        let lh = line_height(tp);
        let digits = c.starts.len().to_string().len().max(3);
        let char_w = shape(window, tp, "0", t.text, &[]).width;
        let gutter_w = if c.prose {
            px(0.)
        } else {
            char_w * digits as f32 + px(24.)
        };
        // A search result or change mark arriving must not rewrap the
        // line being read. Reserve both the ruler and the thumb strip.
        let ruler_w = px(RULER_W);
        let area = Bounds::new(
            point(bounds.left() + gutter_w, bounds.top()),
            sz(
                (bounds.size.width - gutter_w - ruler_w * 2.).max(px(0.)),
                bounds.size.height,
            ),
        );
        let ruler = Bounds::new(
            point(area.right(), area.top()),
            sz(ruler_w, area.size.height),
        );
        // Wrap before both the visible rows and the thumb read this frame.
        self.code.update(cx, |c, _| {
            // What was at the top, or the end, as last drawn.
            let sized = c.area.is_some_and(|a| a.size != area.size);
            let kept = c.kept.filter(|k| k.0 == c.top);
            c.kept = kept;
            let follow = kept.is_none() && c.area.is_some() && c.end_top() > 0. && c.at_end();
            c.area = Some(area);
            c.ruler = Some(ruler);
            c.char_w = char_w;
            let cols = ((area.size.width - char_w) / char_w).floor().max(8.) as usize;
            let rewrap = c.wrap && c.cols != cols;
            if rewrap {
                // The row at the top, by the letter it starts with, so a
                // long line keeps its place too.
                let (line, letter, past) = match kept {
                    Some((_, line, letter, past)) => (line, letter, past),
                    None => {
                        let (line, k) = c.line_at_row(c.top);
                        let shown = expand(&c.text[c.line_range(line)]);
                        let letter = c.segments(&shown).get(k).map_or(0, |s| s.start);
                        (line, letter, c.top.fract())
                    }
                };
                let shown = expand(&c.text[c.line_range(line)]);
                c.cols = cols;
                c.rows_again();
                let k = c.segments(&shown).iter().rposition(|s| s.start <= letter);
                c.top = (c.row_starts[line] + k.unwrap_or(0)) as f32 + past;
                // A top in view, or the end, holds by itself.
                if !follow && c.top > 0. {
                    c.kept = Some((c.top, line, letter, past));
                }
            }
            if rewrap || sized {
                let end = c.end_top();
                c.top = if follow { end } else { c.top.min(end) };
                if let Some(kept) = &mut c.kept {
                    kept.0 = c.top;
                }
            }
            if std::mem::take(&mut c.end_pending) {
                c.top = c.end_top();
            }
        });
        let c = self.code.read(cx);
        let mut marks = Vec::new();
        if c.end_top() > 0. || !c.marks.is_empty() || !c.found.is_empty() {
            let r = ruler;
            let all = c.rows_total().max(1) as f32;
            let h = r.size.height;
            let y_of = |row: usize| r.origin.y + h * (row as f32 / all);
            let tall = (h / all).max(px(2.));
            marks.push(fill(r, t.surface));
            for &(n, mark) in &c.marks {
                let y = y_of(c.row_starts[n.min(c.starts.len() - 1)]);
                marks.push(fill(
                    Bounds::new(point(r.origin.x, y), sz(ruler_w / 2., tall)),
                    mark.colour(&t),
                ));
            }
            let mut last = None;
            for f in &c.found {
                let n = c.line_of(f.start);
                if last == Some(n) {
                    continue;
                }
                last = Some(n);
                marks.push(fill(
                    Bounds::new(
                        point(r.origin.x + ruler_w / 2., y_of(c.row_starts[n])),
                        sz(ruler_w / 2., tall),
                    ),
                    t.accent,
                ));
            }
        }
        let first = c.top.max(0.) as usize;
        let offset = (c.top - first as f32) * lh;
        let rows = (bounds.size.height / lh).ceil() as usize + 1;
        let caret_at = c.cursor();
        let mut gutter = vec![];
        let mut lines = vec![];
        let mut quads = vec![];
        let mut bars = vec![];
        let bar_x = area.origin.x - px(8.) - px(MARK_W);
        let mut caret = None;
        let caret_line = c.line_of(caret_at);
        let x0 = area.origin.x - c.left;
        let (mut n, mut k) = c.line_at_row(first as f32);
        let mut drawn = 0;
        while drawn < rows && n < c.starts.len() {
            let r = c.line_range(n);
            let line = &c.text[r.clone()];
            let shown = expand(line);
            let segs = c.segments(&shown);
            // Token ranges are ordered. Account for expanded tabs in one pass.
            let mut previous = 0;
            let mut extra = 0;
            let mut shown_offset = |at: usize| {
                extra += line[previous..at].matches('\t').count() * (TAB_SHOWN - 1);
                previous = at;
                at + extra
            };
            let coloured: Vec<_> = c
                .tokens(n)
                .into_iter()
                .map(|(s, token)| {
                    (
                        shown_offset(s.start)..shown_offset(s.end),
                        syntax::colour(&t, token),
                    )
                })
                .collect();
            // The selection and the caret, in bytes of the shown line.
            let selected =
                (!c.selected.is_empty() && c.selected.start <= r.end && c.selected.end >= r.start)
                    .then(|| {
                        let s = c.selected.start.max(r.start);
                        let e = c.selected.end.min(r.end);
                        (to_shown(line, s - r.start), to_shown(line, e - r.start))
                    });
            let caret_shown =
                (c.editable && n == caret_line).then(|| to_shown(line, caret_at - r.start));
            while k < segs.len() && drawn < rows {
                let seg = segs[k].clone();
                let last = k + 1 == segs.len();
                let y = bounds.origin.y + lh * drawn as f32 - offset;
                let x0 = x0 + c.row_x(&shown, k, char_w);
                let part: Vec<_> = coloured
                    .iter()
                    .filter(|(cr, _)| cr.end > seg.start && cr.start < seg.end)
                    .map(|(cr, colour)| {
                        (
                            cr.start.max(seg.start) - seg.start..cr.end.min(seg.end) - seg.start,
                            *colour,
                        )
                    })
                    .collect();
                let shaped = shape(window, tp, &shown[seg.clone()], t.text, &part);
                let mark = c
                    .marks
                    .binary_search_by_key(&n, |m| m.0)
                    .ok()
                    .map(|i| c.marks[i].1);
                match mark {
                    Some(Mark::New) => {
                        bars.push(fill(
                            Bounds::new(point(bar_x, y), sz(px(MARK_W), lh)),
                            Mark::New.colour(&t),
                        ));
                        quads.insert(
                            0,
                            fill(
                                Bounds::new(point(area.origin.x, y), sz(area.size.width, lh)),
                                alpha(Mark::New.colour(&t), MARK_WASH),
                            ),
                        );
                    }
                    Some(Mark::Gone) if k == 0 => bars.push(fill(
                        Bounds::new(
                            point(bar_x, y - px(MARK_W)),
                            sz(px(MARK_W * 2.), px(MARK_W * 2.)),
                        ),
                        Mark::Gone.colour(&t),
                    )),
                    _ => {}
                }
                if k == 0 && !c.prose {
                    let num = shape(
                        window,
                        tp,
                        &format!("{:>digits$}", n + 1),
                        if n == caret_line && c.editable {
                            t.text2
                        } else {
                            t.dim
                        },
                        &[],
                    );
                    gutter.push((point(bounds.origin.x + px(10.), y), num));
                }
                if let Some((ss, se)) = selected
                    && ss <= seg.end
                    && se >= seg.start
                    && (ss < seg.end || last)
                {
                    let xs = shaped.x_for_index(ss.max(seg.start) - seg.start);
                    let mut xe = shaped.x_for_index(se.min(seg.end) - seg.start);
                    if (c.selected.end > r.end && last) || se > seg.end {
                        xe += char_w;
                    }
                    quads.push(fill(
                        Bounds::new(point(x0 + xs, y), sz((xe - xs).max(px(2.)), lh)),
                        alpha(t.accent, 0.3),
                    ));
                }
                let lo = c.found.partition_point(|f| f.end <= r.start);
                for f in c.found[lo..].iter().take_while(|f| f.start <= r.end) {
                    let fs = to_shown(line, f.start.max(r.start) - r.start);
                    let fe = to_shown(line, f.end.min(r.end) - r.start);
                    if fe <= seg.start || fs >= seg.end {
                        continue;
                    }
                    let xs = shaped.x_for_index(fs.max(seg.start) - seg.start);
                    let xe = shaped.x_for_index(fe.min(seg.end) - seg.start);
                    quads.insert(
                        0,
                        fill(
                            Bounds::new(point(x0 + xs, y), sz((xe - xs).max(px(2.)), lh)),
                            alpha(t.accent, FOUND_WASH),
                        ),
                    );
                }
                if let Some(cs) = caret_shown {
                    if cs >= seg.start && (cs < seg.end || last) {
                        let x = shaped.x_for_index(cs - seg.start);
                        caret = Some(fill(
                            Bounds::new(point(x0 + x, y + px(2.)), sz(px(1.5), lh - px(4.))),
                            t.accent,
                        ));
                    }
                    if !c.prose {
                        quads.insert(
                            0,
                            fill(
                                Bounds::new(point(bounds.origin.x, y), sz(bounds.size.width, lh)),
                                alpha(t.text, 0.04),
                            ),
                        );
                    }
                }
                lines.push((point(x0, y), shaped));
                drawn += 1;
                k += 1;
            }
            n += 1;
            k = 0;
        }
        Painted {
            gutter,
            bars,
            lines,
            quads,
            caret,
            ruler: marks,
            area,
        }
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        p: &mut Painted,
        window: &mut Window,
        cx: &mut App,
    ) {
        let t = theme(cx).clone();
        let (focus, tp) = {
            let c = self.code.read(cx);
            (c.focus.clone(), c.text_px)
        };
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.code.clone()),
            cx,
        );
        let lh = line_height(tp);
        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
            // The line numbers' band; prose has none.
            if p.area.origin.x > bounds.origin.x {
                window.paint_quad(fill(
                    Bounds::new(
                        bounds.origin,
                        sz(
                            p.area.origin.x - bounds.origin.x - px(8.),
                            bounds.size.height,
                        ),
                    ),
                    t.surface,
                ));
            }
            for (o, l) in &p.gutter {
                let _ = l.paint(*o, lh, gpui::TextAlign::Left, None, window, cx);
            }
            for q in p.bars.drain(..) {
                window.paint_quad(q);
            }
            window.with_content_mask(Some(gpui::ContentMask { bounds: p.area }), |window| {
                for q in p.quads.drain(..) {
                    window.paint_quad(q);
                }
                for (o, l) in &p.lines {
                    let _ = l.paint(*o, lh, gpui::TextAlign::Left, None, window, cx);
                }
                if focus.is_focused(window)
                    && let Some(c) = p.caret.take()
                {
                    window.paint_quad(c);
                }
            });
            for q in p.ruler.drain(..) {
                window.paint_quad(q);
            }
        });
    }
}

impl Render for Code {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        div()
            .id("code")
            .debug_selector(|| "code".into())
            .key_context(if self.editable {
                "Code Editing"
            } else {
                "Code"
            })
            .track_focus(&self.focus)
            .size_full()
            .bg(t.bg)
            .cursor(CursorStyle::IBeam)
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|c, _, _, _| c.selecting = false),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|c, _, _, _| c.selecting = false),
            )
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_scroll(cx.listener(Self::wheel))
            .child(CodeElement { code: cx.entity() })
            .child(pane::scroll_thumb(
                CodeScroll(cx.entity()),
                ("code-thumb", cx.entity_id()),
                window,
                cx,
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_of_changed_lines_is_one_change() {
        let marks = [
            (2, Mark::New),
            (3, Mark::New),
            (4, Mark::New),
            (9, Mark::Gone),
            (12, Mark::New),
            (13, Mark::New),
        ];
        assert_eq!(change_starts(&marks), vec![2, 9, 12]);
        assert!(change_starts(&[]).is_empty());
    }

    #[test]
    fn a_wrapped_line_goes_on_under_its_own_indent() {
        // Four spaces of indent: later rows hold four letters fewer, and
        // the first row is not cut inside its indent.
        let line = "    Self { name, kind, path }";
        assert_eq!(hang_of(line, 20), 4);
        let rows = segments_of(line, 20);
        assert_eq!(
            rows,
            vec![0..17, 17..29],
            "the first row ends after \"name, \""
        );
        assert!(rows[1..].iter().all(|r| r.len() <= 16));
        // An indent that would leave a row too little does not hang.
        assert_eq!(hang_of(&" ".repeat(10), 20), 0);
        assert_eq!(hang_of("    x", 0), 0);
    }

    #[test]
    fn a_long_line_wraps_into_rows_of_whole_letters() {
        // After the last space that fits; a longer word is cut.
        assert_eq!(
            segments_of("the lake shore", 9),
            vec![0..9, 9..14],
            "\"the lake \" then \"shore\""
        );
        assert_eq!(segments_of("ab abcdefgh", 4), vec![0..3, 3..7, 7..11]);
        assert_eq!(segments_of("abcdefg", 3), vec![0..3, 3..6, 6..7]);
        assert_eq!(segments_of("abcdef", 3), vec![0..3, 3..6]);
        assert_eq!(segments_of("", 3), vec![0..0]);
        assert_eq!(segments_of("äöåx", 2), vec![0..4, 4..7]);
        assert_eq!(segments_of("abcdefg", 0), vec![0..7]);
    }

    #[test]
    fn tabs_show_as_spaces_and_map_back() {
        let line = "\tab\tc";
        assert_eq!(expand(line), "    ab    c");
        assert_eq!(to_shown(line, 1), 4);
        assert_eq!(to_shown(line, 4), 10);
        assert_eq!(from_shown(line, 4), 1);
        assert_eq!(from_shown(line, 10), 4);
        assert_eq!(from_shown(line, 99), line.len());
        assert_eq!(starts_of("a\nbc\n"), vec![0, 2, 5]);
    }

    #[gpui::test]
    fn going_to_a_line_selects_it_with_lines_above_in_view(cx: &mut gpui::TestAppContext) {
        let code = cx.new(Code::new);
        code.update(cx, |c, cx| {
            c.set(
                &(1..=20).map(|n| format!("line {n}\n")).collect::<String>(),
                cx,
            );
            c.go_to_line(9, cx);
            assert_eq!(c.selected_lines(), Some((10, 10)));
            assert_eq!(c.top_line(), 9 - GO_TO_CONTEXT);
            c.go_to_line(1, cx);
            assert_eq!((c.selected_lines(), c.top_line()), (Some((2, 2)), 0));
        });
    }

    #[gpui::test]
    fn going_to_a_column_selects_the_word_there(cx: &mut gpui::TestAppContext) {
        let code = cx.new(Code::new);
        code.update(cx, |c, cx| {
            let text: String = (1..=30)
                .map(|n| format!("    let päivä_{n} = (x);\n"))
                .collect();
            c.set(&text, cx);
            // `main.rs:20:9` names the word at column 9 of line 20.
            c.go_to_column(19, 8, cx);
            assert_eq!(c.selected_text(), "päivä_20");
            assert_eq!(c.top_line(), 19 - GO_TO_CONTEXT);
            // Where no word starts, the one character; past the end, the line.
            c.go_to_column(0, 18, cx);
            assert_eq!(c.selected_text(), "(");
            c.go_to_column(2, 80, cx);
            assert_eq!(c.selected_lines(), Some((3, 3)));
        });
    }

    #[gpui::test]
    fn a_found_word_shows_with_lines_above_it(cx: &mut gpui::TestAppContext) {
        let code = cx.new(Code::new);
        code.update(cx, |c, cx| {
            let text: String = (0..60).map(|n| format!("line {n:02}\n")).collect();
            c.set(&text, cx);
            let at = |n: usize| n * 8..n * 8 + 7;
            c.select(at(40), cx);
            assert_eq!(c.top_line(), 40 - GO_TO_CONTEXT, "out of view: lines above");
            // Found on the top row: not left under whatever is above the
            // view, but shown with lines above it too.
            c.select(at(37), cx);
            assert_eq!(c.top_line(), 37 - GO_TO_CONTEXT);
            c.select(at(38), cx);
            assert_eq!(c.top_line(), 37 - GO_TO_CONTEXT, "in view: stays");
        });
    }

    #[gpui::test]
    fn selected_lines_count_from_one(cx: &mut gpui::TestAppContext) {
        let code = cx.new(Code::new);
        code.update(cx, |c, cx| {
            c.set("one\ntwo\nthree", cx);
            assert_eq!(c.selected_lines(), None);
            c.selected = 4..5;
            assert_eq!(c.selected_lines(), Some((2, 2)));
            c.selected = 0..8;
            assert_eq!(c.selected_lines(), Some((1, 2)));
            c.selected = 2..10;
            assert_eq!(c.selected_lines(), Some((1, 3)));
        });
    }

    #[gpui::test]
    fn wrapped_code_drags_after_resize(cx: &mut gpui::TestAppContext) {
        use gpui::Modifiers;
        cx.update(|cx| cx.set_global(Theme::default()));
        let (code, cx) = cx.add_window_view(|_, cx| Code::new(cx));
        cx.simulate_resize(sz(px(800.), px(600.)));
        code.update(cx, |c, cx| {
            c.set_wrap(true, cx);
            c.set(
                &"a line long enough to wrap across several rows when narrow\n".repeat(100),
                cx,
            );
            c.selected = 2..6;
        });
        cx.run_until_parked();
        let before = code.read_with(cx, |c, _| c.rows());
        cx.simulate_resize(sz(px(300.), px(400.)));
        cx.run_until_parked();
        assert!(code.read_with(cx, |c, _| c.rows()) > before);
        let grab = point(px(296.), px(5.));
        let end = point(px(220.), px(396.));
        cx.simulate_mouse_down(grab, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        code.read_with(cx, |c, _| {
            assert!(c.at_end(), "dragging off the track reached the last row");
            assert_eq!(c.selected_text(), "line");
        });
        cx.simulate_click(point(px(296.), px(50.)), Modifiers::none());
        cx.run_until_parked();
        code.read_with(cx, |c, _| {
            assert!(
                !c.at_end() && c.top > c.end_top() / 2.,
                "track pages up rather than jumping"
            );
            assert_eq!(c.selected_text(), "line");
        });
    }

    /// Made another size, the code keeps the letters at its top there, also
    /// deep inside one long line, and its end if that was in view
    /// (ahjo-nwcx.3).
    #[gpui::test]
    fn resized_code_keeps_the_readers_place(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::default()));
        let (code, cx) = cx.add_window_view(|_, cx| Code::new(cx));
        cx.simulate_resize(sz(px(600.), px(400.)));
        let long = (0..2000).map(|n| format!("w{n} ")).collect::<String>();
        code.update(cx, |c, cx| {
            c.set_wrap(true, cx);
            c.set(&format!("first\n{long}\n{}", "short\n".repeat(50)), cx);
        });
        cx.run_until_parked();
        // The stretch of the long line the top row shows.
        let top = |c: &Code| {
            let (n, k) = c.line_at_row(c.top);
            assert_eq!(n, 1, "in the long line");
            c.segments(&expand(&c.text[c.line_range(n)]))[k].clone()
        };
        code.update(cx, |c, cx| c.scroll_lines(60.5, cx));
        cx.run_until_parked();
        let letter = code.read_with(cx, |c, _| top(c).start);
        cx.simulate_resize(sz(px(300.), px(400.)));
        cx.run_until_parked();
        code.read_with(cx, |c, _| {
            assert!(top(c).contains(&letter), "the same letters at the top");
            assert_eq!(c.top.fract(), 0.5, "as far into the row");
        });
        // Through many widths and back, as an edge is dragged: no creep.
        let row = code.read_with(cx, |c, _| c.top);
        for w in (200..600).step_by(7).chain([300]) {
            cx.simulate_resize(sz(px(w as f32), px(400.)));
            cx.run_until_parked();
        }
        assert_eq!(code.read_with(cx, |c, _| c.top), row, "no creep");
        cx.simulate_resize(sz(px(300.), px(250.)));
        cx.run_until_parked();
        assert_eq!(code.read_with(cx, |c, _| c.top), row, "shorter");
        code.update(cx, |c, cx| c.show_end(cx));
        cx.run_until_parked();
        for (w, h) in [(300., 150.), (600., 150.), (600., 400.)] {
            cx.simulate_resize(sz(px(w), px(h)));
            cx.run_until_parked();
            code.read_with(cx, |c, _| assert_eq!(c.top, c.end_top(), "at {w}x{h}"));
        }
        // All in view, then not: its top stays, which was in view too.
        code.update(cx, |c, cx| c.set(&"a few words here ".repeat(12), cx));
        cx.run_until_parked();
        assert_eq!(code.read_with(cx, |c, _| c.end_top()), 0.);
        cx.simulate_resize(sz(px(200.), px(60.)));
        cx.run_until_parked();
        code.read_with(cx, |c, _| {
            assert!(c.end_top() > 0., "no longer all in view");
            assert_eq!(c.top, 0.);
        });
    }

    #[gpui::test]
    fn finding_inside_a_wrapped_line_keeps_the_row_and_ruler_jump(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::default()));
        let (code, cx) = cx.add_window_view(|_, cx| Code::new(cx));
        cx.simulate_resize(sz(px(300.), px(400.)));
        code.update(cx, |c, cx| {
            c.set_wrap(true, cx);
            c.set(&"word ".repeat(2000), cx);
        });
        cx.run_until_parked();
        code.update(cx, |c, cx| {
            c.scroll_lines(40., cx);
            c.set_found(vec![1000..1004, 2000..2004], cx);
        });
        cx.run_until_parked();
        assert_eq!(code.read_with(cx, |c, _| c.top), 40.);
        cx.simulate_click(point(px(285.), px(200.)), gpui::Modifiers::none());
        cx.run_until_parked();
        code.read_with(cx, |c, _| assert!((c.top - c.end_top() / 2.).abs() < 1.));
    }

    #[gpui::test]
    fn editing_by_keyboard(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(crate::theme::Theme::default()));
        let code = cx.new(Code::new);
        code.update(cx, |c, cx| {
            c.set("one\ntwo\nthree", cx);
            c.top = 1.;
            c.editable = true;
            let at = c.starts[c.top_line()];
            c.selected = at..at;
            c.insert(INDENT, cx);
            assert_eq!(c.text(), "one\n  two\nthree");
            c.history.seal();
            c.move_to(c.vertical(1), false, cx);
            assert_eq!(c.line_of(c.cursor()), 2);
            c.erase(c.previous(c.cursor()), cx);
            c.insert("x", cx);
            c.restore(true, cx);
            assert_eq!(c.text(), "one\n  two\nthree", "typing undoes as a group");
            c.restore(true, cx);
            assert_eq!(c.text(), "one\ntwo\nthree");
            c.restore(false, cx);
            assert_eq!(c.text(), "one\n  two\nthree");
            c.editable = false;
            c.insert("y", cx);
            assert_eq!(c.text(), "one\n  two\nthree", "reading does not type");
        });
    }

    /// Small edits as an editor makes them: a block in and out, comments
    /// toggled, a new line keeping its indent, every find replaced as one
    /// undo, and the place kept.
    #[gpui::test]
    fn block_edits_each_undo_as_one(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(crate::theme::Theme::default()));
        let (code, cx) = cx.add_window_view(|_, cx| Code::new(cx));
        cx.update(|window, cx| {
            code.update(cx, |c, cx| {
                c.set("fn a() {\n    one();\n\n    two();\n}", cx);
                c.set_lang(syntax::lang("a.rs"), cx);
                c.edit(true, window, cx);
                c.selected = 9..30;
            });
            Code::focus(&code, window, cx);
        });
        let text =
            |cx: &mut gpui::VisualTestContext| code.read_with(cx, |c, _| c.text().to_owned());
        cx.simulate_keystrokes("tab");
        assert_eq!(text(cx), "fn a() {\n      one();\n\n      two();\n}");
        cx.simulate_keystrokes("shift-tab shift-tab");
        assert_eq!(text(cx), "fn a() {\n  one();\n\n  two();\n}");
        cx.simulate_keystrokes("ctrl-/");
        assert_eq!(text(cx), "fn a() {\n  // one();\n\n  // two();\n}");
        cx.simulate_keystrokes("ctrl-/");
        assert_eq!(text(cx), "fn a() {\n  one();\n\n  two();\n}");
        cx.simulate_keystrokes("ctrl-z ctrl-z ctrl-z");
        assert_eq!(text(cx), "fn a() {\n    one();\n\n    two();\n}");
        code.update(cx, |c, cx| {
            let at = c.text().find("one();").unwrap() + "one();".len();
            c.selected = at..at;
            let found: Vec<_> = c
                .text()
                .match_indices("()")
                .map(|(i, m)| i..i + m.len())
                .collect();
            c.set_found(found.clone(), cx);
            c.replace_all(&found, "(x)", cx);
        });
        assert_eq!(text(cx), "fn a(x) {\n    one(x);\n\n    two(x);\n}");
        cx.simulate_keystrokes("ctrl-z");
        assert_eq!(text(cx), "fn a() {\n    one();\n\n    two();\n}");
        code.update(cx, |c, cx| {
            let at = c.text().find("one();").unwrap() + "one();".len();
            c.selected = at..at;
            c.top = 1.;
            let place = c.place();
            let again = c.text().to_owned();
            c.set(&again, cx);
            c.set_place(&place, cx);
            assert_eq!((c.top, c.selected.clone()), (1., at..at));
        });
        cx.simulate_keystrokes("enter");
        assert_eq!(text(cx), "fn a() {\n    one();\n    \n\n    two();\n}");
    }

    /// What a page that owns an editor hears: an edit, a save, an Escape.
    #[gpui::test]
    fn its_owner_hears_edits_saves_and_escape(cx: &mut gpui::TestAppContext) {
        use std::{cell::RefCell, rc::Rc};
        cx.update(|cx| cx.set_global(crate::theme::Theme::default()));
        let (code, cx) = cx.add_window_view(|_, cx| Code::new(cx));
        let heard = Rc::new(RefCell::new(vec![]));
        let keep = heard.clone();
        cx.update(|window, cx| {
            cx.subscribe(&code, move |_, e: &CodeEvent, _| keep.borrow_mut().push(*e))
                .detach();
            code.update(cx, |c, cx| {
                c.set("draft", cx);
                c.edit(true, window, cx);
            });
            Code::focus(&code, window, cx);
        });
        cx.run_until_parked();
        cx.simulate_input("!");
        cx.simulate_keystrokes("ctrl-s escape");
        assert_eq!(code.read_with(cx, |c, _| c.text().to_string()), "!draft");
        assert_eq!(
            *heard.borrow(),
            [CodeEvent::Changed, CodeEvent::Save, CodeEvent::Escape]
        );
    }

    /// Undo goes back to before composing began, never to the letters half
    /// composed, whether or not the input method names the range (ahjo-txkp).
    #[gpui::test]
    fn undoing_never_takes_out_what_somebody_else_wrote(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(crate::theme::Theme::default()));
        let (code, cx) = cx.add_window_view(|_, cx| Code::new(cx));
        cx.update(|window, cx| {
            code.update(cx, |c, cx| {
                c.set("one\ntwo\n", cx);
                c.edit(true, window, cx);
                c.select(7..7, cx);
                c.insert(" mine", cx);
                c.join("one\ntheirs\ntwo mine\n", cx);
                assert_eq!(c.selection(), 19..19);
                c.restore(true, cx);
                assert_eq!(c.text(), "one\ntheirs\ntwo\n");
                c.restore(false, cx);
                assert_eq!(c.text(), "one\ntheirs\ntwo mine\n");
            });
        });
    }

    #[gpui::test]
    fn a_composed_word_undoes_whole(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(crate::theme::Theme::default()));
        let (code, cx) = cx.add_window_view(|_, cx| Code::new(cx));
        for named in [None, Some(3..5)] {
            cx.update(|window, cx| {
                code.update(cx, |c, cx| {
                    c.set("sää tuuli", cx);
                    c.edit(true, window, cx);
                    // The space and the word after it are written over.
                    c.selected = 5..c.text.len();
                    c.replace_and_mark_text_in_range(None, "n", None, window, cx);
                    c.replace_and_mark_text_in_range(None, "ni", None, window, cx);
                    c.replace_text_in_range(named, "日本", window, cx);
                    assert_eq!((c.text.as_str(), c.marked.clone()), ("sää日本", None));
                    c.restore(true, cx);
                    assert_eq!((c.text.as_str(), c.selected.clone()), ("sää tuuli", 5..11));
                    c.restore(false, cx);
                    assert_eq!(c.text, "sää日本");
                });
            });
        }
    }

    #[gpui::test]
    fn large_jsonl_colours_nested_fields_on_visible_lines(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(crate::theme::Theme::default()));
        let code = cx.new(Code::new);
        code.update(cx, |c, cx| {
            let record = r#"{"event":{"say\":what" : "read: this","ok":true,"n":2}}"#;
            let body = format!("{record}\n").repeat(syntax::MAX_BYTES / record.len() + 1);
            c.set_lang(syntax::lang("events.jsonl"), cx);
            c.set(&body, cx);
            let actual: Vec<_> = c
                .tokens(c.starts.len() - 2)
                .into_iter()
                .map(|(range, token)| (&record[range], token))
                .collect();
            assert_eq!(
                actual,
                [
                    (r#""event""#, Token::Keyword),
                    (r#""say\":what""#, Token::Keyword),
                    (r#""read: this""#, Token::String),
                    (r#""ok""#, Token::Keyword),
                    ("true", Token::Keyword),
                    (r#""n""#, Token::Keyword),
                    ("2", Token::Number),
                ]
            );
        });
    }

    #[gpui::test]
    fn colours_follow_edits_across_lines(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(crate::theme::Theme::default()));
        let code = cx.new(Code::new);
        code.update(cx, |c, cx| {
            c.set_lang(syntax::lang("main.rs"), cx);
            c.set("/* a\nfn b */ fn", cx);
            assert_eq!(
                c.tokens(1),
                vec![(0..7, Token::Comment), (8..10, Token::Keyword)]
            );
            c.editable = true;
            c.selected = 0..2;
            c.insert("", cx);
            assert_eq!(
                c.tokens(1),
                vec![(0..2, Token::Keyword), (8..10, Token::Keyword)],
                "with the comment's opener gone, the next line is code"
            );
            c.set_lang(None, cx);
            assert!(c.tokens(1).is_empty(), "a file of no language is plain");
        });
    }
}
