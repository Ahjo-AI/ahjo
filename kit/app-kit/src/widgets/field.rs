//! The one text field: single line or a wrapping note, with IME, the
//! clipboard, word moves and undo. It owns its text and reports what
//! happened; what Enter or Up means is its owner's business.

use super::undo::{TextEdit, TextHistory, TextState, starts_word};
use crate::theme::{FAMILY, alpha, size, theme};
use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, ElementId, ElementInputHandler,
    Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId, Hsla,
    KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad,
    Pixels, Point, SharedString, Style, TextRun, UTF16Selection, UnderlineStyle, Window,
    WrappedLine, actions, div, fill, point, prelude::*, px, relative, size as sz,
};
use std::ops::Range;
use std::time::Instant;
use unicode_segmentation::UnicodeSegmentation;

actions!(
    field,
    [
        Backspace,
        BackspaceWord,
        Delete,
        Left,
        Right,
        WordLeft,
        WordRight,
        SelectLeft,
        SelectRight,
        SelectWordLeft,
        SelectWordRight,
        SelectAll,
        Home,
        End,
        SelectHome,
        SelectEnd,
        TextStart,
        TextEnd,
        SelectTextStart,
        SelectTextEnd,
        Paste,
        Cut,
        Copy,
        Enter,
        ShiftEnter,
        CtrlEnter,
        Up,
        Down,
        Tab,
        TabBack,
        Undo,
        Redo,
    ]
);

pub const CONTEXT: &str = "Field";

/// The room left and right of the text inside a field's box.
const PAD_X: f32 = 8.;

pub fn bind_keys(cx: &mut App) {
    let c = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, c),
        KeyBinding::new("shift-backspace", Backspace, c),
        KeyBinding::new("ctrl-backspace", BackspaceWord, c),
        KeyBinding::new("ctrl-w", BackspaceWord, c),
        KeyBinding::new("delete", Delete, c),
        KeyBinding::new("left", Left, c),
        KeyBinding::new("right", Right, c),
        KeyBinding::new("ctrl-left", WordLeft, c),
        KeyBinding::new("ctrl-right", WordRight, c),
        KeyBinding::new("shift-left", SelectLeft, c),
        KeyBinding::new("shift-right", SelectRight, c),
        KeyBinding::new("ctrl-shift-left", SelectWordLeft, c),
        KeyBinding::new("ctrl-shift-right", SelectWordRight, c),
        KeyBinding::new("ctrl-a", SelectAll, c),
        KeyBinding::new("home", Home, c),
        KeyBinding::new("end", End, c),
        KeyBinding::new("shift-home", SelectHome, c),
        KeyBinding::new("shift-end", SelectEnd, c),
        KeyBinding::new("ctrl-home", TextStart, c),
        KeyBinding::new("ctrl-end", TextEnd, c),
        KeyBinding::new("ctrl-shift-home", SelectTextStart, c),
        KeyBinding::new("ctrl-shift-end", SelectTextEnd, c),
        KeyBinding::new("ctrl-v", Paste, c),
        KeyBinding::new("shift-insert", Paste, c),
        KeyBinding::new("ctrl-x", Cut, c),
        KeyBinding::new("ctrl-c", Copy, c),
        KeyBinding::new("enter", Enter, c),
        KeyBinding::new("shift-enter", ShiftEnter, c),
        KeyBinding::new("ctrl-enter", CtrlEnter, c),
        KeyBinding::new("up", Up, c),
        KeyBinding::new("down", Down, c),
        KeyBinding::new("tab", Tab, c),
        KeyBinding::new("shift-tab", TabBack, c),
        KeyBinding::new("ctrl-z", Undo, c),
        KeyBinding::new("ctrl-shift-z", Redo, c),
        KeyBinding::new("ctrl-y", Redo, c),
    ]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldEvent {
    Changed,
    /// Enter.
    Submit,
    /// Ctrl+Enter.
    SubmitAlt,
    Up,
    Down,
    Tab,
    /// Shift+Tab: the field before.
    TabBack,
    Focused,
    /// Its caret stands somewhere new or it is another height, and it has
    /// been drawn so: what scrolls it reads `caret` and keeps it in sight.
    Moved,
}

/// An attachment pasted into a field configured to accept one.
pub struct AttachmentEvent(pub ClipboardItem);

pub struct TextField {
    focus: FocusHandle,
    pub text: String,
    placeholder: SharedString,
    selected: Range<usize>,
    reversed: bool,
    marked: Option<Range<usize>>,
    multiline: bool,
    /// Written in the theme's reading face, for prose, not the mono face.
    reading: bool,
    attachments: bool,
    /// Enter starts a new line, as in a text area, instead of submitting.
    prose: bool,
    /// Written in this face and ink instead of the theme's (a hand on a
    /// paper, say).
    face: Option<(&'static str, Hsla)>,
    /// A mono, smaller field for paths and flags looks like the rest.
    text_size: f32,
    /// A text area at least this many lines high, empty or not: three
    /// unless told, so there is room to draft in. A single line ignores it.
    min_lines: usize,
    lines: Vec<(usize, WrappedLine)>,
    bounds: Option<Bounds<Pixels>>,
    /// How far a single line is scrolled left so the caret stays in view.
    scroll: Pixels,
    /// A text area at most this many lines high: past it, the text scrolls
    /// inside the field, which keeps the caret in view as it moves.
    max_lines: Option<usize>,
    /// A text area as high as the room its column leaves it, at least
    /// `min_lines`: past it, the text scrolls inside, as past `max_lines`.
    fill: bool,
    /// How far a capped text area is scrolled up, how high its text is,
    /// and the caret and length it was last kept in view for.
    scroll_y: Pixels,
    content_h: Pixels,
    followed: (usize, usize),
    /// The place a resize last kept and the scroll it made: until something
    /// else scrolls the text, the next size is found from the same place,
    /// so an edge dragged through many sizes does not creep.
    kept: Option<(Pixels, Place)>,
    /// The caret, length and height it was last drawn with.
    drawn: (usize, usize, Pixels),
    /// Where Up and Down aim across rows of different lengths.
    goal_x: Option<Pixels>,
    selecting: bool,
    was_focused: bool,
    /// Drawn without its own box: what holds it draws the edge and the
    /// focus, as a composer card does.
    bare: bool,
    history: TextHistory,
}

impl EventEmitter<FieldEvent> for TextField {}
impl EventEmitter<AttachmentEvent> for TextField {}

impl Focusable for TextField {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TextField {
    pub fn new(cx: &mut Context<Self>, placeholder: &str) -> Self {
        Self {
            focus: cx.focus_handle().tab_stop(true),
            text: String::new(),
            placeholder: placeholder.to_string().into(),
            selected: 0..0,
            reversed: false,
            marked: None,
            multiline: false,
            reading: false,
            attachments: false,
            prose: false,
            face: None,
            text_size: size::TEXT,
            min_lines: 3,
            lines: vec![],
            bounds: None,
            scroll: px(0.),
            max_lines: None,
            fill: false,
            scroll_y: px(0.),
            drawn: (0, 0, px(0.)),
            content_h: px(0.),
            followed: (0, 0),
            kept: None,
            goal_x: None,
            selecting: false,
            was_focused: false,
            bare: false,
            history: TextHistory::default(),
        }
    }

    /// Without its own border, ground and padding: the card it stands in
    /// draws them, and shows its focus.
    pub fn bare(mut self) -> Self {
        self.bare = true;
        self
    }

    pub fn attachments(mut self) -> Self {
        self.attachments = true;
        self
    }

    pub fn multiline(mut self) -> Self {
        self.multiline = true;
        self
    }

    /// A text area: multiline, and Enter starts a new line.
    pub fn prose(mut self) -> Self {
        self.multiline = true;
        self.prose = true;
        self
    }

    /// A text area that stands at least `lines` lines high (three unless
    /// told): one for a field that grows from a single line as it is
    /// written in, more for room to draft in before anything is written.
    pub fn min_lines(mut self, lines: usize) -> Self {
        self.min_lines = lines.max(1);
        self
    }

    /// A text area that grows with its text up to `lines` lines, then
    /// scrolls inside itself, always showing the caret: what is being typed
    /// is never out of sight.
    pub fn max_lines(mut self, lines: usize) -> Self {
        self.max_lines = Some(lines.max(1));
        self
    }

    /// A text area that takes the room its column leaves it (it grows in
    /// a flex column), at least `min_lines` high, its text scrolling inside
    /// once it is taller: a message composed beside the work.
    pub fn fill(mut self) -> Self {
        self.multiline = true;
        self.fill = true;
        self
    }

    /// Its text scrolls inside it, past a cap or the room it fills.
    fn scrolls_inside(&self) -> bool {
        self.max_lines.is_some() || self.fill
    }

    /// Changes the cap on a field already made, as the window's height
    /// changes; it takes effect at the next draw.
    pub fn set_max_lines(&mut self, lines: usize) {
        self.max_lines = Some(lines.max(1));
    }

    /// Changes the text's size on a field already made, as a theme whose
    /// reading face wants another size is worn; it takes effect at the
    /// next draw.
    pub fn set_text_size(&mut self, size: f32) {
        self.text_size = size;
    }

    /// Prose in the theme's reading face rather than the mono face.
    pub fn reading(mut self) -> Self {
        self.reading = true;
        self
    }

    /// Written in `family` and `ink`, whatever the theme's faces are.
    pub fn face(mut self, family: &'static str, ink: Hsla) -> Self {
        self.face = Some((family, ink));
        self
    }

    /// Text at `size` rather than the kit's body size.
    pub fn text_size(mut self, size: f32) -> Self {
        self.text_size = size;
        self
    }

    /// Where the field was last drawn, in window coordinates.
    pub fn bounds(&self) -> Option<Bounds<Pixels>> {
        self.bounds
    }

    /// The byte of the text the caret stands at.
    pub fn caret_index(&self) -> usize {
        self.cursor()
    }

    /// Where the caret was last drawn, in window coordinates.
    pub fn caret(&self) -> Option<Bounds<Pixels>> {
        let lh = line_height(self.text_size);
        self.position_of(self.cursor(), lh)
            .map(|p| Bounds::new(p, sz(CARET, lh)))
    }

    /// A right click on the field: the field takes the keyboard and its
    /// [`TextField::edit_rows`] open as a menu at the point pressed in the
    /// text (a point, not a thing to stand against), in
    /// every app, so the menu gives the keyboard back to it. What the
    /// field stands in offers nothing of its own over it.
    fn edit_menu(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(frame) = crate::frame::of(window, cx) else {
            return;
        };
        cx.stop_propagation();
        window.focus(&self.focus, cx);
        // Its rows read the field, which is busy hearing the press.
        let (field, at) = (cx.entity(), e.position);
        window.defer(cx, move |_, cx| {
            let rows = Self::edit_rows(&field, cx);
            let spot = crate::popup::Spot::point(at);
            frame.update(cx, |f, cx| f.menu_on("field", rows, spot, false, cx));
        });
    }

    /// What a right click on the field offers: Cut, Copy and Paste,
    /// Select all, Undo and Redo, each refused with its reason when it
    /// would do nothing ([`TextField::edit_menu`]).
    fn edit_rows(field: &Entity<TextField>, cx: &App) -> Vec<crate::menu::MenuRow> {
        use crate::menu::MenuRow;
        let f = field.read(cx);
        let chosen = !f.selected.is_empty();
        let row =
            |label: &str,
             letter: &str,
             chord: &str,
             run: fn(&mut TextField, &mut Window, &mut Context<TextField>)| {
                let field = field.clone();
                MenuRow::new(label, move |window, cx| {
                    field.update(cx, |f, cx| {
                        window.focus(&f.focus, cx);
                        run(f, window, cx);
                    });
                })
                .key(letter)
                .chord(chord)
            };
        let need = |r: MenuRow, ok: bool, why: &str| if ok { r } else { r.refused(why) };
        vec![
            need(
                row("Cut", "t", "Ctrl X", |f, w, cx| f.cut(&Cut, w, cx)),
                chosen,
                "Nothing is selected",
            ),
            need(
                row("Copy", "c", "Ctrl C", |f, w, cx| f.copy(&Copy, w, cx)),
                chosen,
                "Nothing is selected",
            ),
            row("Paste", "p", "Ctrl V", |f, w, cx| f.paste(&Paste, w, cx)),
            need(
                row("Select all", "a", "Ctrl A", |f, w, cx| {
                    f.select_all(&SelectAll, w, cx)
                }),
                !f.text.is_empty(),
                "The field is empty",
            ),
            MenuRow::rule(),
            need(
                row("Undo", "u", "Ctrl Z", |f, w, cx| f.undo(&Undo, w, cx)),
                f.history.can_undo(),
                "Nothing to undo",
            ),
            need(
                row("Redo", "r", "Ctrl Y", |f, w, cx| f.redo(&Redo, w, cx)),
                f.history.can_redo(),
                "Nothing to redo",
            ),
        ]
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    pub fn set_placeholder(&mut self, placeholder: &str) {
        self.placeholder = placeholder.to_string().into();
    }

    /// Replaces the text, cursor at the end, all of it selected if asked.
    /// The field starts a new history: what it held before is another
    /// draft (another card's title, a message already sent), and undo
    /// never brings it back.
    pub fn set(&mut self, text: &str, select: bool, cx: &mut Context<Self>) {
        self.history.clear();
        self.text = text.to_string();
        self.selected = if select {
            0..self.text.len()
        } else {
            self.text.len()..self.text.len()
        };
        self.reversed = false;
        self.marked = None;
        cx.notify();
    }

    /// Puts `text` in place of what is written, as one step to undo, the
    /// caret before its byte `at`: the same draft goes on (somebody else's
    /// change put into it).
    pub fn replace(&mut self, text: &str, at: usize, cx: &mut Context<Self>) {
        if self.text == text {
            return;
        }
        self.history
            .record(self.state(), TextEdit::Whole, Instant::now());
        self.text = text.to_string();
        let at = self.text.floor_char_boundary(at);
        self.selected = at..at;
        self.reversed = false;
        self.marked = None;
        self.goal_x = None;
        self.changed(cx);
    }

    /// Selects all of the text, ending any selection the mouse is making,
    /// so the next key typed replaces it.
    pub fn select_everything(&mut self, cx: &mut Context<Self>) {
        self.selected = 0..self.text.len();
        self.reversed = false;
        self.selecting = false;
        cx.notify();
    }

    /// Puts the caret after the text, as a press on the empty room under it
    /// does.
    pub fn caret_to_end(&mut self, cx: &mut Context<Self>) {
        self.move_to(self.text.len(), cx);
    }

    /// Puts the caret before the byte `at` of the text, or the character
    /// holding it.
    pub fn caret_to(&mut self, at: usize, cx: &mut Context<Self>) {
        self.move_to(self.text.floor_char_boundary(at), cx);
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(FieldEvent::Changed);
        cx.notify();
    }

    fn cursor(&self) -> usize {
        if self.reversed {
            self.selected.start
        } else {
            self.selected.end
        }
    }

    fn move_to(&mut self, at: usize, cx: &mut Context<Self>) {
        self.selected = at..at;
        self.reversed = false;
        self.goal_x = None;
        cx.notify();
    }

    fn select_to(&mut self, at: usize, cx: &mut Context<Self>) {
        if self.reversed {
            self.selected.start = at;
        } else {
            self.selected.end = at;
        }
        if self.selected.end < self.selected.start {
            self.reversed = !self.reversed;
            self.selected = self.selected.end..self.selected.start;
        }
        cx.notify();
    }

    fn previous(&self, at: usize) -> usize {
        self.text
            .grapheme_indices(true)
            .rev()
            .find_map(|(i, _)| (i < at).then_some(i))
            .unwrap_or(0)
    }

    fn next(&self, at: usize) -> usize {
        self.text
            .grapheme_indices(true)
            .find_map(|(i, _)| (i > at).then_some(i))
            .unwrap_or(self.text.len())
    }

    fn word_left(&self, at: usize) -> usize {
        let mut last = 0;
        for (i, w) in self.text.split_word_bound_indices() {
            if i >= at {
                break;
            }
            if !w.trim().is_empty() {
                last = i;
            }
        }
        last
    }

    fn word_right(&self, at: usize) -> usize {
        for (i, w) in self.text.split_word_bound_indices() {
            let end = i + w.len();
            if end > at && !w.trim().is_empty() {
                return end;
            }
        }
        self.text.len()
    }

    fn line_start(&self, at: usize) -> usize {
        if !self.multiline {
            return 0;
        }
        self.text[..at].rfind('\n').map(|i| i + 1).unwrap_or(0)
    }

    fn line_end(&self, at: usize) -> usize {
        if !self.multiline {
            return self.text.len();
        }
        self.text[at..]
            .find('\n')
            .map(|i| at + i)
            .unwrap_or(self.text.len())
    }

    fn state(&self) -> TextState {
        TextState {
            text: self.text.clone(),
            selected: self.selected.clone(),
            reversed: self.reversed,
        }
    }

    /// Puts `s` in place of the selection, or of the text being composed,
    /// which finishes it. A key's one character joins the word being
    /// typed in the undo ring; anything else, or a `whole` edit (a paste),
    /// is a step of its own.
    fn insert(&mut self, s: &str, whole: bool, cx: &mut Context<Self>) {
        let composed = self.marked.take();
        let r = composed.clone().unwrap_or(self.selected.clone());
        let at = r.start + s.len();
        // Composing noted the step when it began.
        if composed.is_none() {
            let edit = if whole || s.graphemes(true).count() != 1 {
                TextEdit::Whole
            } else {
                TextEdit::Type {
                    caret: at,
                    starts_word: starts_word(&self.text, r.start, s),
                }
            };
            self.history.record(self.state(), edit, Instant::now());
        }
        self.text.replace_range(r, s);
        self.selected = at..at;
        self.reversed = false;
        self.goal_x = None;
        self.changed(cx);
    }

    /// Deletes the selection, or from the caret to `to`. One key's
    /// character joins the keys typed in the undo ring; a selection or a
    /// `whole` edit (a word, a cut) is a step of its own.
    fn erase(&mut self, to: usize, whole: bool, cx: &mut Context<Self>) {
        let r = if self.selected.is_empty() {
            let c = self.cursor();
            c.min(to)..c.max(to)
        } else {
            self.selected.clone()
        };
        if r.is_empty() {
            return;
        }
        let edit = if whole || !self.selected.is_empty() {
            TextEdit::Whole
        } else {
            TextEdit::Erase { caret: r.start }
        };
        self.history.record(self.state(), edit, Instant::now());
        self.marked = None;
        self.text.replace_range(r.clone(), "");
        self.selected = r.start..r.start;
        self.reversed = false;
        self.goal_x = None;
        self.changed(cx);
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        let to = self.previous(self.cursor());
        self.erase(to, false, cx);
    }
    fn backspace_word(&mut self, _: &BackspaceWord, _: &mut Window, cx: &mut Context<Self>) {
        let to = self.word_left(self.cursor());
        self.erase(to, true, cx);
    }
    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        let to = self.next(self.cursor());
        self.erase(to, false, cx);
    }

    /// Back to the text as it was before the last step, its selection
    /// with it. With no step to take back the key is the page's.
    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if !self.history.can_undo() {
            return cx.propagate();
        }
        let back = self.history.undo(self.state());
        self.restore(back, cx);
    }
    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        let on = self.history.redo(self.state());
        self.restore(on, cx);
    }
    fn restore(&mut self, state: Option<TextState>, cx: &mut Context<Self>) {
        let Some(state) = state else { return };
        self.text = state.text;
        self.selected = state.selected;
        self.reversed = state.reversed;
        self.marked = None;
        self.goal_x = None;
        self.changed(cx);
    }
    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        let at = if self.selected.is_empty() {
            self.previous(self.cursor())
        } else {
            self.selected.start
        };
        self.move_to(at, cx);
    }
    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        let at = if self.selected.is_empty() {
            self.next(self.cursor())
        } else {
            self.selected.end
        };
        self.move_to(at, cx);
    }
    fn word_left_a(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
        let at = self.word_left(self.cursor());
        self.move_to(at, cx);
    }
    fn word_right_a(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        let at = self.word_right(self.cursor());
        self.move_to(at, cx);
    }
    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        let at = self.previous(self.cursor());
        self.select_to(at, cx);
    }
    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        let at = self.next(self.cursor());
        self.select_to(at, cx);
    }
    fn select_word_left(&mut self, _: &SelectWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        let at = self.word_left(self.cursor());
        self.select_to(at, cx);
    }
    fn select_word_right(&mut self, _: &SelectWordRight, _: &mut Window, cx: &mut Context<Self>) {
        let at = self.word_right(self.cursor());
        self.select_to(at, cx);
    }
    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.selected = 0..self.text.len();
        self.reversed = false;
        cx.notify();
    }
    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        let at = self.line_start(self.cursor());
        self.move_to(at, cx);
    }
    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        let at = self.line_end(self.cursor());
        self.move_to(at, cx);
    }
    fn select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        let at = self.line_start(self.cursor());
        self.select_to(at, cx);
    }
    fn select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        let at = self.line_end(self.cursor());
        self.select_to(at, cx);
    }
    fn text_start(&mut self, _: &TextStart, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
    }
    fn text_end(&mut self, _: &TextEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.text.len(), cx);
    }
    fn select_text_start(&mut self, _: &SelectTextStart, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(0, cx);
    }
    fn select_text_end(&mut self, _: &SelectTextEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.text.len(), cx);
    }
    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        self.paste_clipboard(cx);
    }

    /// Pastes the clipboard at the caret, as Ctrl+V in the field does: its
    /// text, or, in a field that takes attachments, its files or picture as
    /// an [`AttachmentEvent`]. For a paste made elsewhere that belongs here.
    pub fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        if self.attachments
            && item.entries().iter().any(|e| {
                matches!(
                    e,
                    gpui::ClipboardEntry::Image(_) | gpui::ClipboardEntry::ExternalPaths(_)
                )
            })
        {
            cx.emit(AttachmentEvent(item));
        } else if let Some(t) = item.text() {
            let t = if self.multiline {
                t.replace("\r\n", "\n")
            } else {
                t.replace(['\r', '\n'], " ")
            };
            self.insert(&t, true, cx);
        }
    }
    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.text[self.selected.clone()].to_string(),
            ));
        }
    }
    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.text[self.selected.clone()].to_string(),
            ));
            self.erase(self.cursor(), true, cx);
        }
    }
    fn enter(&mut self, _: &Enter, _: &mut Window, cx: &mut Context<Self>) {
        if self.prose {
            return self.insert("\n", false, cx);
        }
        cx.emit(FieldEvent::Submit);
    }
    fn shift_enter(&mut self, _: &ShiftEnter, _: &mut Window, cx: &mut Context<Self>) {
        if self.multiline {
            self.insert("\n", false, cx);
        } else {
            cx.emit(FieldEvent::Submit);
        }
    }
    fn ctrl_enter(&mut self, _: &CtrlEnter, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(FieldEvent::SubmitAlt);
    }
    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        self.step_row(-1, cx);
    }
    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        self.step_row(1, cx);
    }

    /// Up or Down in a text area: to the row above or below as it is drawn
    /// (wrapped rows too), keeping the column it aimed at. Past the first
    /// or last row, reach the text's start or end before handing the key to
    /// the owner. Single-line fields hand it over immediately.
    fn step_row(&mut self, dir: i32, cx: &mut Context<Self>) {
        let event = if dir < 0 {
            FieldEvent::Up
        } else {
            FieldEvent::Down
        };
        if !self.multiline {
            return cx.emit(event);
        }
        let lh = line_height(self.text_size);
        let at = self.cursor();
        let Some(p) = self.position_of(at, lh).filter(|_| !self.text.is_empty()) else {
            return self.step_logical(dir, event, cx);
        };
        let top = self.origin().map_or(p.y, |o| o.y);
        let x = self.goal_x.unwrap_or(p.x);
        // An offset where a row wraps is drawn at the end of the row above
        // and is the start of the next: a step that lands where it was
        // goes a row further.
        for rows in 1..=2 {
            let y = p.y + lh * (dir * rows) as f32 + lh / 2.;
            if y < top || y >= top + self.content_h.max(lh) {
                break;
            }
            let to = self.index_at(point(x, y), lh);
            if to != at {
                self.move_to(to, cx);
                self.goal_x = Some(x);
                return;
            }
        }
        self.step_edge(dir, event, cx);
    }

    fn step_edge(&mut self, dir: i32, event: FieldEvent, cx: &mut Context<Self>) {
        let edge = if dir < 0 { 0 } else { self.text.len() };
        if self.cursor() != edge {
            return self.move_to(edge, cx);
        }
        cx.emit(event);
    }

    /// Up or Down by the text's own lines, before it has been drawn.
    fn step_logical(&mut self, dir: i32, event: FieldEvent, cx: &mut Context<Self>) {
        let at = self.cursor();
        if dir < 0 && self.text[..at].contains('\n') {
            let start = self.line_start(at);
            let col = at - start;
            let prev = self.line_start(start - 1);
            let to = (prev + col).min(start - 1);
            return self.move_to(self.text.floor_char_boundary(to), cx);
        }
        if dir > 0 && self.text[at..].contains('\n') {
            let col = at - self.line_start(at);
            let next = self.line_end(at) + 1;
            let to = (next + col).min(self.line_end(next));
            return self.move_to(self.text.floor_char_boundary(to), cx);
        }
        self.step_edge(dir, event, cx);
    }
    fn tab(&mut self, _: &Tab, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(FieldEvent::Tab);
    }
    fn tab_back(&mut self, _: &TabBack, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(FieldEvent::TabBack);
    }

    /// Where a text area scrolled inside was, as last drawn; none when its
    /// top is in view, which stays without help.
    fn place(&self, lh: Pixels) -> Option<Place> {
        let room = self.content_h - self.bounds?.size.height;
        if !self.scrolls_inside() || self.scroll_y <= px(0.) || room <= px(0.5) {
            return None;
        }
        if let Some((at, place)) = self.kept
            && at == self.scroll_y
        {
            return Some(place);
        }
        if self.scroll_y >= room - px(0.5) {
            return Some(Place::End);
        }
        let mut top = px(0.);
        for (start, line) in &self.lines {
            let h = line.size(lh).height.max(lh);
            if self.scroll_y < top + h {
                let row = ((self.scroll_y - top) / lh).floor() * lh;
                let first = match line.closest_index_for_position(point(px(0.), row + lh / 2.), lh)
                {
                    Ok(i) | Err(i) => i,
                };
                // One letter in: a row's first letter is also where the row
                // before it ends, and reads as standing there.
                let next = line.text[first..].chars().next().map_or(0, char::len_utf8);
                return Some(Place::Letter {
                    at: start + first + next,
                    past: self.scroll_y - top - row,
                });
            }
            top += h;
        }
        None
    }

    /// Whether the caret was in view, as last drawn.
    fn caret_seen(&self, lh: Pixels) -> bool {
        let Some(b) = self.bounds else { return false };
        let y = row_of(&self.lines, self.cursor(), lh) - self.scroll_y;
        y >= px(-0.5) && y + lh <= b.size.height + px(0.5)
    }

    /// Where the text starts drawing: the box, less the scroll.
    fn origin(&self) -> Option<Point<Pixels>> {
        self.bounds
            .map(|b| point(b.origin.x - self.scroll, b.origin.y - self.scroll_y))
    }

    /// The wheel over a text area taller than its box scrolls its text;
    /// the caret is left where it is.
    fn wheel(&mut self, e: &gpui::ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = self.bounds else { return };
        let room = (self.content_h - b.size.height).max(px(0.));
        if room <= px(0.) {
            return;
        }
        let dy = e.delta.pixel_delta(line_height(self.text_size)).y;
        let to = (self.scroll_y - dy).clamp(px(0.), room);
        if to != self.scroll_y {
            self.scroll_y = to;
            cx.stop_propagation();
            cx.notify();
        }
        let _ = window;
    }

    fn index_at(&self, p: Point<Pixels>, line_height: Pixels) -> usize {
        let Some(o) = self.origin() else { return 0 };
        let mut y = o.y;
        for (start, line) in &self.lines {
            let h = line.size(line_height).height.max(line_height);
            if p.y < y + h || std::ptr::eq(line, &self.lines.last().unwrap().1) {
                let local = point(p.x - o.x, (p.y - y).max(px(0.)));
                let i = line
                    .closest_index_for_position(local, line_height)
                    .unwrap_or_else(|i| i);
                return (start + i).min(self.text.len());
            }
            y += h;
        }
        self.text.len()
    }

    fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.selecting = true;
        let at = self.index_at(e.position, line_height(self.text_size));
        if e.click_count >= 2 {
            self.selected = self.word_left(self.next(at).min(self.text.len()))..self.word_right(at);
            self.reversed = false;
            cx.notify();
        } else if e.modifiers.shift {
            self.select_to(at, cx);
        } else {
            self.move_to(at, cx);
        }
    }
    fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.selecting = false;
    }
    fn mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.selecting && e.pressed_button == Some(MouseButton::Left) {
            let at = self.index_at(e.position, line_height(self.text_size));
            self.select_to(at, cx);
        }
    }

    fn utf16_to(&self, o: usize) -> usize {
        let mut u8i = 0;
        let mut u16i = 0;
        for c in self.text.chars() {
            if u16i >= o {
                break;
            }
            u16i += c.len_utf16();
            u8i += c.len_utf8();
        }
        u8i
    }
    fn to_utf16(&self, o: usize) -> usize {
        self.text[..o.min(self.text.len())].encode_utf16().count()
    }
    fn range_from16(&self, r: &Range<usize>) -> Range<usize> {
        self.utf16_to(r.start)..self.utf16_to(r.end)
    }
    fn range_to16(&self, r: &Range<usize>) -> Range<usize> {
        self.to_utf16(r.start)..self.to_utf16(r.end)
    }

    fn position_of(&self, at: usize, line_height: Pixels) -> Option<Point<Pixels>> {
        let o = self.origin()?;
        let mut y = o.y;
        for (start, line) in &self.lines {
            let end = start + line.len();
            if at >= *start && at <= end {
                let p = line.position_for_index(at - start, line_height)?;
                return Some(point(o.x + p.x, y + p.y));
            }
            y += line.size(line_height).height.max(line_height);
        }
        None
    }
}

/// A line of a field's text at `text`: what stands beside a field to match
/// it line for line sets its own lines at this.
pub fn line_height(text: f32) -> Pixels {
    px((text * 1.5).round())
}

const CARET: Pixels = px(1.5);

/// Where the text of a scrolled text area was, to find again at another
/// size.
#[derive(Clone, Copy)]
enum Place {
    /// Its end was in view.
    End,
    /// The row at the top holds the letter before `at`, and starts `past`
    /// above the top.
    Letter { at: usize, past: Pixels },
}

/// How far down the text the row with `at` in it starts.
fn row_of(lines: &[(usize, WrappedLine)], at: usize, lh: Pixels) -> Pixels {
    let mut y = px(0.);
    for (start, line) in lines {
        if at >= *start && at <= start + line.len() {
            return y + line
                .position_for_index(at - start, lh)
                .map_or(px(0.), |p| p.y);
        }
        y += line.size(lh).height.max(lh);
    }
    y
}

/// The sideways scroll that keeps a single line's caret in its box: it moves
/// only as far as the caret left the box, and never shows empty space past
/// the text's end while there is text before the box.
fn keep_in_view(scroll: Pixels, caret: Pixels, text: Pixels, width: Pixels) -> Pixels {
    let room = (width - CARET).max(px(0.));
    let mut s = scroll;
    if caret - s > room {
        s = caret - room;
    }
    if caret < s {
        s = caret;
    }
    s.min((text + CARET - width).max(px(0.))).max(px(0.))
}

impl EntityInputHandler for TextField {
    fn text_for_range(
        &mut self,
        r: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let r = self.range_from16(&r);
        actual.replace(self.range_to16(&r));
        Some(self.text[r].to_string())
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to16(&self.selected),
            reversed: self.reversed,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|r| self.range_to16(r))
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
        if !self.multiline && (text == "\n" || text == "\r") {
            return;
        }
        if let Some(r) = r {
            let r = self.range_from16(&r);
            // What is being composed ends as this text; anything else
            // typed over a range is an edit like a key's.
            if self.marked.is_some() {
                self.marked = Some(r);
            } else {
                self.selected = r;
            }
        }
        self.insert(text, false, cx);
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        text: &str,
        sel: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.marked.is_none() {
            // Composing starts a step: undo goes back to before it.
            self.history
                .record(self.state(), TextEdit::Whole, Instant::now());
        }
        let r = r
            .map(|r| self.range_from16(&r))
            .or(self.marked.clone())
            .unwrap_or(self.selected.clone());
        self.text.replace_range(r.clone(), text);
        self.marked = (!text.is_empty()).then(|| r.start..r.start + text.len());
        let start16 = self.to_utf16(r.start);
        let len16 = text.encode_utf16().count();
        self.selected = sel
            .map(|s| self.range_from16(&(start16 + s.start.min(len16)..start16 + s.end.min(len16))))
            .unwrap_or(r.start + text.len()..r.start + text.len());
        self.reversed = false;
        cx.notify();
    }
    fn bounds_for_range(
        &mut self,
        r: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let r = self.range_from16(&r);
        let lh = line_height(self.text_size);
        let p = self.position_of(r.start, lh)?;
        Some(Bounds::new(p, sz(px(2.), lh)))
    }
    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let i = self.index_at(p, line_height(self.text_size));
        Some(self.to_utf16(i))
    }
}

struct TextElement {
    field: Entity<TextField>,
}

struct Prepaint {
    lines: Vec<(usize, WrappedLine)>,
    quads: Vec<PaintQuad>,
    cursor: Option<PaintQuad>,
    /// Its width changed since the last frame.
    resized: bool,
}

impl IntoElement for TextElement {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl TextElement {
    fn shape(
        &self,
        width: Option<Pixels>,
        window: &mut Window,
        cx: &App,
    ) -> Vec<(usize, WrappedLine)> {
        let f = self.field.read(cx);
        let t = theme(cx);
        let (text, color) = if f.text.is_empty() && f.marked.is_none() {
            (f.placeholder.to_string(), t.dim)
        } else {
            (f.text.clone(), f.face.map_or(t.text, |(_, ink)| ink))
        };
        let family = match f.face {
            Some((family, _)) => family,
            None if f.reading => t.ty.reading,
            None => FAMILY,
        };
        let font = gpui::font(family);
        let mut runs = vec![];
        let base = TextRun {
            len: 0,
            font,
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        match &f.marked {
            Some(m) if !f.text.is_empty() => {
                runs.push(TextRun {
                    len: m.start,
                    ..base.clone()
                });
                runs.push(TextRun {
                    len: m.end - m.start,
                    underline: Some(UnderlineStyle {
                        color: Some(color),
                        thickness: px(1.),
                        wavy: false,
                    }),
                    ..base.clone()
                });
                runs.push(TextRun {
                    len: text.len() - m.end,
                    ..base
                });
            }
            _ => runs.push(TextRun {
                len: text.len(),
                ..base
            }),
        }
        runs.retain(|r| r.len > 0);
        let shown = if text.is_empty() {
            " ".to_string()
        } else {
            text.clone()
        };
        if runs.is_empty() {
            runs.push(TextRun {
                len: 1,
                font: gpui::font(family),
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            });
        }
        let wrap = if f.multiline { width } else { None };
        let shaped = window
            .text_system()
            .shape_text(shown.clone().into(), px(f.text_size), &runs, wrap, None)
            .unwrap_or_default();
        let mut start = 0;
        let mut out = vec![];
        for line in shaped {
            let len = line.len();
            out.push((start, line));
            start += len + 1;
        }
        // A placeholder has no offsets in the text.
        if f.text.is_empty() {
            for (s, _) in &mut out {
                *s = 0;
            }
        }
        out
    }
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;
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
        let f = self.field.read(cx);
        let lh = line_height(f.text_size);
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        if f.multiline {
            // Height follows the text: measured against the last known width.
            let width = f.bounds.map(|b| b.size.width);
            let lines = self.shape(width, window, cx);
            let h: Pixels = lines
                .iter()
                .map(|(_, l)| l.size(lh).height.max(lh))
                .fold(px(0.), |a, b| a + b);
            let h = h.max(lh * f.min_lines as f32);
            if f.fill {
                style.flex_grow = 1.;
                style.min_size.height = (lh * f.min_lines as f32).into();
            } else {
                style.size.height = match f.max_lines {
                    Some(n) => h.min(lh * n as f32),
                    None => h,
                }
                .into();
            }
        } else {
            style.size.height = lh.into();
        }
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
    ) -> Prepaint {
        let lines = self.shape(Some(bounds.size.width), window, cx);
        let scroll = self.field.update(cx, |f, _| {
            f.scroll = match lines.first() {
                Some((_, line)) if !f.multiline && !f.text.is_empty() => {
                    let lh = line_height(f.text_size);
                    let caret = line
                        .position_for_index(f.cursor(), lh)
                        .map_or(line.width(), |p| p.x);
                    keep_in_view(f.scroll, caret, line.width(), bounds.size.width)
                }
                _ => px(0.),
            };
            f.scroll
        });
        let lh = line_height(self.field.read(cx).text_size);
        let content_h: Pixels = lines
            .iter()
            .map(|(_, l)| l.size(lh).height.max(lh))
            .fold(px(0.), |a, b| a + b);
        // Its box is known from here on in this frame, so what reads it
        // later in the frame, such as its thumb placing where a press
        // takes it, reads where it is now, not where it was last frame.
        let (resized, place, caret_seen) = self.field.update(cx, |f, _| {
            let resized = f.bounds.map(|b| b.size.width) != Some(bounds.size.width);
            let sized = f.bounds.is_some_and(|b| b.size != bounds.size);
            // Read off the last drawing, before this one replaces it.
            let place = sized.then(|| f.place(lh)).flatten();
            let caret_seen = sized && f.caret_seen(lh);
            f.bounds = Some(bounds);
            (resized, place, caret_seen)
        });
        // A capped text area keeps its caret in view as it moves or the
        // text changes; the wheel moves it otherwise. Made another size,
        // it keeps what was at its top, or its end, and a caret that was
        // in view (ahjo-nwcx.3).
        let scroll_y = self.field.update(cx, |f, _| {
            f.content_h = content_h;
            // A place is one in the text it was read in.
            let same = f.lines.len() == lines.len()
                && (f.lines.iter().zip(&lines)).all(|(a, b)| a.1.text == b.1.text);
            let place = place.filter(|_| same);
            if !same {
                f.kept = None;
            }
            let room = (content_h - bounds.size.height).max(px(0.));
            let now = (f.cursor(), f.text.len());
            match place {
                Some(Place::End) => f.scroll_y = room,
                Some(Place::Letter { at, past }) => {
                    f.scroll_y = row_of(&lines, at, lh) + past;
                }
                None => {}
            }
            if f.scrolls_inside() && (now != f.followed || caret_seen) {
                f.followed = now;
                let y = row_of(&lines, now.0, lh);
                if y < f.scroll_y {
                    f.scroll_y = y;
                }
                if y + lh > f.scroll_y + bounds.size.height {
                    f.scroll_y = y + lh - bounds.size.height;
                }
            }
            f.scroll_y = f.scroll_y.clamp(px(0.), room);
            if let Some(place) = place {
                f.kept = Some((f.scroll_y, place));
            }
            f.scroll_y
        });
        let origin = point(bounds.origin.x - scroll, bounds.origin.y - scroll_y);
        let f = self.field.read(cx);
        let t = theme(cx);
        let mut quads = vec![];
        let mut cursor = None;
        let pos = |at: usize| -> Option<Point<Pixels>> {
            let mut y = origin.y;
            for (start, line) in &lines {
                if at >= *start && at <= start + line.len() {
                    let p = line.position_for_index(at - start, lh)?;
                    return Some(point(origin.x + p.x, y + p.y));
                }
                y += line.size(lh).height.max(lh);
            }
            None
        };
        if !f.text.is_empty() || f.marked.is_some() {
            if f.selected.is_empty() {
                if let Some(p) = pos(f.cursor()) {
                    cursor = Some(fill(
                        Bounds::new(point(p.x, p.y + px(2.)), sz(CARET, lh - px(4.))),
                        t.accent,
                    ));
                }
            } else {
                // One band per visual row the selection crosses.
                let (a, b) = (f.selected.start, f.selected.end);
                let mut at = a;
                while at < b {
                    let Some(p0) = pos(at) else { break };
                    let mut end = at;
                    let mut p1 = p0;
                    while end < b {
                        let n = f.text[end..]
                            .chars()
                            .next()
                            .map(|c| end + c.len_utf8())
                            .unwrap_or(b);
                        match pos(n) {
                            Some(q) if q.y == p0.y => {
                                end = n;
                                p1 = q;
                            }
                            _ => {
                                end = n;
                                break;
                            }
                        }
                    }
                    let w = (p1.x - p0.x).max(px(4.));
                    quads.push(fill(
                        Bounds::new(point(p0.x, p0.y + px(2.)), sz(w, lh - px(4.))),
                        alpha(t.accent, 0.3),
                    ));
                    at = end.max(at + 1);
                }
            }
        } else if let Some(p) = pos(0) {
            cursor = Some(fill(
                Bounds::new(point(p.x, p.y + px(2.)), sz(CARET, lh - px(4.))),
                t.accent,
            ));
        }
        Prepaint {
            lines,
            quads,
            cursor,
            resized,
        }
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        pre: &mut Prepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.field.read(cx).focus.clone();
        let lh = line_height(self.field.read(cx).text_size);
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.field.clone()),
            cx,
        );
        let x = bounds.origin.x - self.field.read(cx).scroll;
        let top = bounds.origin.y - self.field.read(cx).scroll_y;
        // The text stays in its box, however far it runs.
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for q in pre.quads.drain(..) {
                window.paint_quad(q);
            }
            let mut y = top;
            for (_, line) in &pre.lines {
                let _ = line.paint(point(x, y), lh, gpui::TextAlign::Left, None, window, cx);
                y += line.size(lh).height.max(lh);
            }
            if focus.is_focused(window)
                && let Some(c) = pre.cursor.take()
            {
                window.paint_quad(c);
            }
        });
        let lines = std::mem::take(&mut pre.lines);
        let resized = self.field.update(cx, |f, cx| {
            f.lines = lines;
            let drawn = (f.cursor(), f.text.len(), bounds.size.height);
            if drawn != f.drawn {
                f.drawn = drawn;
                cx.emit(FieldEvent::Moved);
            }
            f.multiline && pre.resized
        });
        // A multiline field's height is measured at its last width: a new
        // width lays it out again on the next frame (a notify while drawing
        // is lost), or it keeps its first, unwrapped height.
        if resized {
            let field = self.field.clone();
            window.on_next_frame(move |_, cx| field.update(cx, |_, cx| cx.notify()));
        }
    }
}

impl Render for TextField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        if focused && !self.was_focused {
            cx.emit(FieldEvent::Focused);
        }
        self.was_focused = focused;
        let t = theme(cx);
        div()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::backspace_word))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::word_left_a))
            .on_action(cx.listener(Self::word_right_a))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_home))
            .on_action(cx.listener(Self::select_end))
            .on_action(cx.listener(Self::text_start))
            .on_action(cx.listener(Self::text_end))
            .on_action(cx.listener(Self::select_text_start))
            .on_action(cx.listener(Self::select_text_end))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(Self::shift_enter))
            .on_action(cx.listener(Self::ctrl_enter))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::tab))
            .on_action(cx.listener(Self::tab_back))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::edit_menu))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .when(self.scrolls_inside(), |d| {
                d.on_scroll(cx.listener(Self::wheel))
            })
            .w_full()
            .when(self.fill, |d| d.flex_1().flex().flex_col())
            .when(!self.bare, |d| {
                d.px(px(PAD_X))
                    .py(px(if self.multiline { 6. } else { 3. }))
                    .bg(t.bg)
                    .border_1()
                    .border_color(if focused { t.accent } else { t.divider })
                    .rounded(px(size::RADIUS))
            })
            .text_size(px(self.text_size))
            .child(TextElement { field: cx.entity() })
            // Its text scrolled inside it shows where it is, and is
            // dragged there, by the thumb every scroll area has.
            .when(self.scrolls_inside(), |d| {
                d.child(super::pane::scroll_thumb(
                    Inside(cx.entity()),
                    ("field-thumb", cx.entity_id()),
                    window,
                    cx,
                ))
            })
    }
}

/// A text area's own scroll, as its thumb reads and moves it: its text's
/// box, widened over its right padding so the thumb stands beside the text,
/// not on it.
#[derive(Clone)]
struct Inside(Entity<TextField>);

impl super::pane::Scrolled for Inside {
    fn view(&self, cx: &App) -> Bounds<Pixels> {
        let f = self.0.read(cx);
        let mut view = f.bounds.unwrap_or_default();
        if !f.bare {
            view.size.width += px(PAD_X);
        }
        view
    }
    fn most(&self, cx: &App) -> Point<Pixels> {
        let f = self.0.read(cx);
        let shown = f.bounds.map_or(px(0.), |b| b.size.height);
        point(px(0.), (f.content_h - shown).max(px(0.)))
    }
    fn offset(&self, cx: &App) -> Point<Pixels> {
        point(px(0.), -self.0.read(cx).scroll_y)
    }
    fn set_offset(&self, offset: Point<Pixels>, cx: &mut App) {
        self.0.update(cx, |f, cx| {
            f.scroll_y = -offset.y;
            cx.notify();
        });
    }
}

/// Moves the keyboard into a field.
pub fn focus(field: &Entity<TextField>, window: &mut Window, cx: &mut App) {
    let handle = field.read(cx).focus.clone();
    window.focus(&handle, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn typing_moving_and_deleting(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(crate::theme::Theme::default()));
        let f = cx.new(|cx| TextField::new(cx, ""));
        f.update(cx, |f, cx| {
            f.set("hello brave world", false, cx);
            assert_eq!(f.word_left(f.text.len()), 12);
            assert_eq!(f.word_left(12), 6);
            assert_eq!(f.word_right(0), 5);
            f.selected = 6..6;
            f.insert("new ", false, cx);
            assert_eq!(f.text, "hello new brave world");
            assert_eq!(f.to_utf16(f.text.len()), 21);
        });
    }

    #[gpui::test]
    fn send_field_pastes_text_and_emits_clipboard_attachments(cx: &mut gpui::TestAppContext) {
        use std::{cell::RefCell, rc::Rc};
        cx.update(|cx| cx.set_global(crate::theme::Theme::default()));
        let (f, cx) = cx.add_window_view(|_, cx| TextField::new(cx, "").multiline().attachments());
        let received = Rc::new(RefCell::new(Vec::new()));
        let seen = received.clone();
        cx.update(|_, cx| {
            cx.subscribe(&f, move |_, event: &AttachmentEvent, _| {
                seen.borrow_mut().push(event.0.clone());
            })
            .detach()
        });
        cx.run_until_parked();
        cx.write_to_clipboard(ClipboardItem::new_string("hello\r\nworld".into()));
        cx.update(|window, cx| f.update(cx, |f, cx| f.paste(&Paste, window, cx)));
        assert_eq!(f.read_with(cx, |f, _| f.text.clone()), "hello\nworld");
        let image = gpui::Image::from_bytes(gpui::ImageFormat::Png, vec![1, 2, 3]);
        cx.write_to_clipboard(ClipboardItem::new_image(&image));
        cx.update(|window, cx| f.update(cx, |f, cx| f.paste(&Paste, window, cx)));
        assert_eq!(
            received.borrow().as_slice(),
            &[ClipboardItem::new_image(&image)]
        );
        assert_eq!(f.read_with(cx, |f, _| f.text.clone()), "hello\nworld");
        let pasted = ClipboardItem {
            entries: vec![gpui::ClipboardEntry::ExternalPaths(gpui::ExternalPaths(
                [std::path::PathBuf::from("/tmp/example.txt")]
                    .into_iter()
                    .collect(),
            ))],
        };
        cx.write_to_clipboard(pasted.clone());
        cx.update(|window, cx| f.update(cx, |f, cx| f.paste(&Paste, window, cx)));
        assert_eq!(received.borrow().last(), Some(&pasted));
        assert_eq!(f.read_with(cx, |f, _| f.text.clone()), "hello\nworld");
    }

    #[test]
    fn a_long_line_scrolls_to_keep_its_caret_in_the_box() {
        let w = px(100.);
        // Text that fits never scrolls.
        assert_eq!(keep_in_view(px(0.), px(60.), px(60.), w), px(0.));
        // Typing past the right edge scrolls just enough to show the caret.
        let s = keep_in_view(px(0.), px(250.), px(250.), w);
        assert_eq!(s, px(250.) + CARET - w);
        // Moving back inside the box leaves the scroll where it was.
        assert_eq!(keep_in_view(s, px(200.), px(250.), w), s);
        // Moving past the left edge brings the caret to it.
        assert_eq!(keep_in_view(s, px(40.), px(250.), w), px(40.));
        // Home shows the start again.
        assert_eq!(keep_in_view(s, px(0.), px(250.), w), px(0.));
        // Deleting the tail pulls the text back rather than show empty space.
        assert_eq!(keep_in_view(s, px(80.), px(80.), w), px(0.));
    }

    #[gpui::test]
    fn copy_in_the_edit_menu_acts_on_the_selection(cx: &mut gpui::TestAppContext) {
        use crate::menu::{Input, Key, Menu, Outcome, RowKey};
        cx.update(|cx| cx.set_global(crate::theme::Theme::default()));
        let (f, cx) = cx.add_window_view(|_, cx| TextField::new(cx, ""));
        f.update(cx, |f, cx| {
            f.set("hello brave world", false, cx);
            f.selected = 6..11;
        });
        let rows = cx.update(|_, cx| TextField::edit_rows(&f, cx));
        let mut menu = Menu::new(rows);
        let live: Vec<_> = menu
            .rows()
            .iter()
            .filter(|r| r.run.is_some() && !r.refused)
            .map(|r| (r.label.clone(), r.row_key()))
            .collect();
        assert!(
            live.iter().all(|(_, k)| k.is_some()),
            "every live row has its letter: {live:?}"
        );
        let Outcome::Run(copy) = menu.input(Input::Key(Key::Row(RowKey::Letter('c')))) else {
            panic!("C picks Copy");
        };
        cx.update(|window, cx| copy(window, cx));
        let copied = cx.read_from_clipboard().and_then(|c| c.text());
        assert_eq!(copied.as_deref(), Some("brave"));
        assert_eq!(f.read_with(cx, |f, _| f.text.clone()), "hello brave world");
    }

    /// A text area in a window 300 px wide, drawn once with `text`.
    fn area<'a>(
        cx: &'a mut gpui::TestAppContext,
        text: &str,
        build: fn(TextField) -> TextField,
    ) -> (Entity<TextField>, &'a mut gpui::VisualTestContext) {
        cx.update(|cx| cx.set_global(crate::theme::Theme::default()));
        let (f, cx) = cx.add_window_view(move |_, cx| build(TextField::new(cx, "")));
        cx.simulate_resize(sz(px(300.), px(800.)));
        f.update(cx, |f, cx| f.set(text, false, cx));
        cx.run_until_parked();
        (f, cx)
    }

    #[gpui::test]
    fn down_reaches_every_wrapped_row_and_then_the_end(cx: &mut gpui::TestAppContext) {
        check_wrapped_motion(cx, TextField::prose);
    }

    #[gpui::test]
    fn down_also_reaches_the_end_when_enter_submits(cx: &mut gpui::TestAppContext) {
        check_wrapped_motion(cx, TextField::multiline);
    }

    fn check_wrapped_motion(cx: &mut gpui::TestAppContext, build: fn(TextField) -> TextField) {
        let words = "a sentence that runs on well past the edge of a narrow box ".repeat(6);
        let (f, cx) = area(cx, &words, build);
        let lh = line_height(size::TEXT);
        let rows = f.read_with(cx, |f, _| {
            (f.lines[0].1.size(lh).height / lh).round() as usize
        });
        assert!(rows > 3, "the text wraps into {rows} rows");
        f.update(cx, |f, cx| f.move_to(0, cx));
        let mut seen = vec![];
        for _ in 0..rows + 2 {
            cx.update(|window, cx| f.update(cx, |f, cx| f.down(&Down, window, cx)));
            cx.run_until_parked();
            seen.push(f.read_with(cx, |f, _| f.cursor()));
        }
        // Each Down moves forward a row; the last row's Down goes to the end.
        assert!(
            seen.windows(2).take(rows - 1).all(|w| w[0] < w[1]),
            "{seen:?}"
        );
        assert_eq!(*seen.last().unwrap(), words.len());
        for _ in 0..rows + 2 {
            cx.update(|window, cx| f.update(cx, |f, cx| f.up(&Up, window, cx)));
            cx.run_until_parked();
        }
        assert_eq!(f.read_with(cx, |f, _| f.cursor()), 0);
    }

    #[gpui::test]
    fn a_capped_area_keeps_the_caret_in_view_as_it_grows(cx: &mut gpui::TestAppContext) {
        let lines = (1..=40)
            .map(|n| format!("line {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let (f, cx) = area(cx, &lines, |f| f.prose().max_lines(6));
        let lh = line_height(size::TEXT);
        let shows = |f: &TextField| {
            let b = f.bounds.unwrap();
            let p = f.position_of(f.cursor(), lh).unwrap();
            p.y >= b.origin.y && p.y + lh <= b.origin.y + b.size.height + px(0.5)
        };
        f.read_with(cx, |f, _| {
            assert!(f.bounds.unwrap().size.height <= lh * 6. + px(0.5), "capped");
            assert!(shows(f), "the end, where the caret is, is in view");
        });
        f.update(cx, |f, cx| f.move_to(0, cx));
        cx.run_until_parked();
        f.read_with(cx, |f, _| assert!(shows(f) && f.scroll_y == px(0.)));
        // At the end again, the area made shorter (its room dragged
        // smaller) keeps the caret in view.
        let end = lines.len();
        f.update(cx, |f, cx| f.move_to(end, cx));
        cx.run_until_parked();
        f.update(cx, |f, cx| {
            f.set_max_lines(3);
            cx.notify()
        });
        cx.run_until_parked();
        f.read_with(cx, |f, _| {
            assert!(f.bounds.unwrap().size.height <= lh * 3. + px(0.5));
            assert!(shows(f), "the caret stays in view in the shorter area");
        });
    }

    /// A text area scrolled away from its caret and made another size keeps
    /// the words at its top there, and its end if that was in view; a caret
    /// in view stays in view (ahjo-nwcx.3).
    #[gpui::test]
    fn a_resized_area_keeps_the_readers_place(cx: &mut gpui::TestAppContext) {
        let words = (1..=30)
            .map(|n| format!("{n}: {}", "words that wrap in a narrow box ".repeat(8)))
            .collect::<Vec<_>>()
            .join("\n");
        let (f, cx) = area(cx, &words, |f| f.prose().max_lines(6));
        let lh = line_height(size::TEXT);
        cx.simulate_resize(sz(px(500.), px(400.)));
        f.update(cx, |f, cx| f.move_to(0, cx));
        cx.run_until_parked();
        // Wheeled to the middle, three rows into a paragraph.
        let at = words.find("15:").unwrap();
        f.update(cx, |f, cx| {
            f.scroll_y = row_of(&f.lines, at, lh) + lh * 3.4;
            cx.notify();
        });
        cx.run_until_parked();
        let top = |f: &TextField| match f.place(lh) {
            Some(Place::Letter { at, past }) => (at, past),
            _ => panic!("in the middle"),
        };
        let (letter, past) = f.read_with(cx, |f, _| top(f));
        assert!(letter > at + 60, "inside the paragraph");
        cx.simulate_resize(sz(px(260.), px(400.)));
        cx.run_until_parked();
        f.read_with(cx, |f, _| {
            let y = row_of(&f.lines, letter, lh) + past;
            assert!(
                (f.scroll_y - y).abs() < px(0.5),
                "narrower: its row is at the top"
            );
        });
        // Through many widths and back, as an edge is dragged: no creep.
        let start = f.read_with(cx, |f, _| f.scroll_y);
        for w in (200..500).step_by(7).chain([260]) {
            cx.simulate_resize(sz(px(w as f32), px(400.)));
            cx.run_until_parked();
        }
        assert_eq!(f.read_with(cx, |f, _| f.scroll_y), start, "no creep");
        // Shorter: the caret is far above, and does not pull the text to it.
        let y = f.read_with(cx, |f, _| f.scroll_y);
        f.update(cx, |f, cx| {
            f.set_max_lines(3);
            cx.notify()
        });
        cx.run_until_parked();
        f.read_with(cx, |f, _| {
            assert!(f.bounds.unwrap().size.height <= lh * 3. + px(0.5));
            assert!(
                (f.scroll_y - y).abs() < px(0.5),
                "shorter: the same row at the top"
            );
        });
        // At its end, it stays there.
        let room = |f: &TextField| f.content_h - f.bounds.unwrap().size.height;
        f.update(cx, |f, cx| {
            f.scroll_y = room(f);
            cx.notify();
        });
        cx.run_until_parked();
        for w in [500., 220.] {
            cx.simulate_resize(sz(px(w), px(400.)));
            cx.run_until_parked();
            f.read_with(cx, |f, _| {
                assert!((f.scroll_y - room(f)).abs() < px(0.5), "at {w}: the end")
            });
        }
        // A caret in view stays in view, whatever the width does to it.
        f.update(cx, |f, cx| f.move_to(at + 200, cx));
        cx.run_until_parked();
        for w in [500., 220., 400.] {
            cx.simulate_resize(sz(px(w), px(400.)));
            cx.run_until_parked();
            f.read_with(cx, |f, _| assert!(f.caret_seen(lh), "at {w}: the caret"));
        }
    }

    /// A text area's text scrolled inside it has the thumb every scroll
    /// area has, beside the text: dragged to the bottom, the end is shown.
    #[gpui::test]
    fn a_capped_area_is_scrolled_by_dragging_its_thumb(cx: &mut gpui::TestAppContext) {
        use gpui::Modifiers;
        let lines = (1..=40)
            .map(|n| format!("line {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let (f, cx) = area(cx, &lines, |f| f.prose().max_lines(6));
        f.update(cx, |f, cx| f.move_to(0, cx));
        cx.run_until_parked();
        let (b, room) = f.read_with(cx, |f, _| {
            let b = f.bounds.unwrap();
            (b, f.content_h - b.size.height)
        });
        assert!(room > px(0.), "the text is taller than its box");
        assert_eq!(f.read_with(cx, |f, _| f.scroll_y), px(0.));
        // The thumb stands in the right padding, at the top.
        let grab = point(b.right() + px(PAD_X / 2.), b.top() + px(4.));
        cx.simulate_mouse_down(grab, MouseButton::Left, Modifiers::none());
        let to = point(grab.x, b.bottom() + px(40.));
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        f.read_with(cx, |f, _| {
            assert_eq!(f.scroll_y, room, "dragged to the end");
            assert_eq!(f.cursor(), 0, "the caret stays where it was");
        });
    }

    /// A capped text area kept at the foot of its window, as a send box is.
    struct Foot(Entity<TextField>);

    impl Render for Foot {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .flex()
                .flex_col()
                .justify_end()
                .child(self.0.clone())
        }
    }

    /// The window grows shorter and the text area moves up with its foot,
    /// at the same width: its thumb is taken where it is drawn now, not
    /// where it was before the window changed.
    #[gpui::test]
    fn a_moved_area_is_dragged_where_its_thumb_is_drawn(cx: &mut gpui::TestAppContext) {
        use gpui::Modifiers;
        cx.update(|cx| cx.set_global(crate::theme::Theme::default()));
        let lines = (1..=40)
            .map(|n| format!("line {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let (foot, cx) = cx.add_window_view(|_, cx| {
            Foot(cx.new(|cx| TextField::new(cx, "").prose().max_lines(6)))
        });
        let f = foot.read_with(cx, |foot, _| foot.0.clone());
        cx.simulate_resize(sz(px(300.), px(800.)));
        f.update(cx, |f, cx| {
            f.set(&lines, false, cx);
            f.move_to(0, cx);
        });
        cx.run_until_parked();
        let before = f.read_with(cx, |f, _| f.bounds.unwrap());
        cx.simulate_resize(sz(px(300.), px(500.)));
        cx.run_until_parked();
        let (b, room) = f.read_with(cx, |f, _| {
            let b = f.bounds.unwrap();
            (b, f.content_h - b.size.height)
        });
        assert_eq!(b.size, before.size, "only its place changed");
        assert!(
            b.top() < before.top() - px(100.),
            "it moved up with the foot"
        );
        let grab = point(b.right() + px(PAD_X / 2.), b.top() + px(4.));
        cx.simulate_mouse_down(grab, MouseButton::Left, Modifiers::none());
        let to = point(grab.x, b.bottom() + px(40.));
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            f.read_with(cx, |f, _| f.scroll_y),
            room,
            "dragged to the end"
        );
    }

    #[gpui::test]
    fn a_drawn_field_scrolls_with_its_caret(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(crate::theme::Theme::default()));
        let (f, cx) = cx.add_window_view(|_, cx| TextField::new(cx, ""));
        let long = "/srv/.claude/worktrees/agent/projects/beta".repeat(20);
        f.update(cx, |f, cx| f.set(&long, false, cx));
        cx.run_until_parked();
        let (scroll, width) = f.read_with(cx, |f, _| (f.scroll, f.bounds.unwrap().size.width));
        assert!(scroll > px(0.), "the end of a long path is in view");
        let caret = f.read_with(cx, |f, _| {
            f.position_of(f.text.len(), line_height(f.text_size))
        });
        let b = f.read_with(cx, |f, _| f.bounds.unwrap());
        let caret = caret.unwrap();
        assert!(caret.x >= b.origin.x && caret.x + CARET <= b.origin.x + width);
        f.update(cx, |f, cx| f.move_to(0, cx));
        cx.run_until_parked();
        assert_eq!(f.read_with(cx, |f, _| f.scroll), px(0.));
    }
}
