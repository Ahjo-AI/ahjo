//! A page or a note as it is typed in: what the brain has of it, what was
//! typed since, and how that comes to the brain.
//!
//! The words are typed in the kit's document. This keeps them. While they
//! are not in the brain they are a draft in the app's cache, written at each
//! pause; and once the page is left, or by Ctrl+S, the brain's home checks
//! and commits them. One stay in a page is so one commit, and a page left as
//! it was is none. What somebody else changed meanwhile in other lines is
//! saved together with it. Where both changed the same lines both texts are
//! shown, and nothing is written over theirs. The page's bytes, its header
//! among them, are in reach in the Markdown view (Ctrl+E).

use crate::brain::{Brain, NotWritten, Over, Shown, Written, is_away, is_gone};
use crate::draft::{self, Draft, Turns};
use crate::front;
use crate::reader::{self, Paper, Reader};
use crate::tokens::{chrome, editor as e, reader as r};
use ahjo_app_kit::link::server::runtime;
use ahjo_app_kit::text::find_all;
use ahjo_app_kit::theme::{FAMILY, Theme, alpha, size, theme};
use ahjo_app_kit::widgets::code::{Code, CodeEvent};
use ahjo_app_kit::widgets::document::{DocumentEvent, Page};
use ahjo_app_kit::widgets::field::{self, FieldEvent, TextField};
use ahjo_app_kit::widgets::kit::{self, Kind};
use ahjo_app_kit::widgets::merge::{self, Choice, Merge, OnChoice, Side};
use ahjo_app_kit::widgets::pane;
use ahjo_app_kit::widgets::syntax::MARKDOWN;
use ahjo_app_kit::widgets::undo::{Forgotten, with_puts};
use ahjo_app_kit::{Error, frame};
use gpui::{
    Anchor, AnyElement, AnyView, App, Bounds, Context, Entity, EventEmitter, FocusHandle,
    Focusable, Hsla, KeyDownEvent, MouseButton, ParentElement, Pixels, Render, SharedString,
    StyleRefinement, Window, anchored, canvas, deferred, div, prelude::*, px,
};
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// A page a link can name, as `[[` offers it.
#[derive(Clone, Debug)]
pub struct Name {
    pub slug: String,
    pub title: String,
    pub aliases: Vec<String>,
    pub hue: Hsla,
    pub subject: String,
}

/// What the editor tells the app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditorEvent {
    /// The brain has all that was typed.
    Saved,
    /// A save did not write the page; the editor says why.
    NotSaved,
    /// The user discarded what was typed.
    Discarded,
    /// Escape, or a note's Done.
    Leave,
    /// A link in a note was followed.
    Follow(String),
}

/// A note not yet in the brain.
#[derive(Clone, Debug)]
pub struct Fresh {
    /// Named by its first line when first saved; else it keeps its path.
    pub named: bool,
    /// What it held as it began: nothing written yet is nothing to file.
    pub start: String,
}

/// What an editor begins with. Its paper shows the text the brain has, or
/// where it has none, nothing.
pub struct Opened {
    /// The page's path in the brain; a note not yet named is kept under a
    /// draft's name until it is.
    pub path: String,
    pub title: String,
    /// The version of the text the brain has. None: no such page is there.
    pub version: Option<String>,
    /// What was typed before and did not come to the brain.
    pub draft: Option<Draft>,
    pub fresh: Option<Fresh>,
    pub lock: Option<Lock>,
}

/// Why a page is not typed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lock {
    Record,
    Away,
}

impl Lock {
    pub fn says(self) -> &'static str {
        match self {
            Lock::Record => "Read only: records stay as received",
            Lock::Away => "Read only: the brain is away",
        }
    }
}

/// How what was typed stands with the brain.
enum Stand {
    /// Nothing to tell but whether there is something to save.
    Fine,
    Saving,
    /// The brain is away; the draft waits for it.
    Waits,
    /// The brain did not take it, and why.
    Refused(String),
    /// Somebody else changed the page: both texts, the version of theirs,
    /// and whether they are on show.
    Both {
        merge: Merge,
        version: String,
        is_shown: bool,
    },
    /// Somebody else took the page out of the brain.
    Gone,
}

/// What the brain holds, as last read or written here. There is one for the
/// whole page: every change of somebody else's in it was put, as it came,
/// into each text that undoing and redoing can reach, so what one of those
/// differs in is the user's own. A text it was not put into is of an era
/// before (see [`Editor::era`]).
struct Base {
    text: String,
    /// None: there was no such page.
    version: Option<String>,
}

/// The open `[[`: where its typed words start, and the pages offered.
struct Picking {
    start: usize,
    picks: Vec<usize>,
    at: usize,
}

pub struct Editor {
    brain: Brain,
    /// The folder of the brain a new note is filed in.
    inbox: String,
    pub paper: Paper,
    /// How the document reads the text, but for whether it is typed in.
    page: Page,
    lock: Option<Lock>,
    /// Draws the document as the page read; a note draws its own.
    reader: Option<Entity<Reader>>,
    /// The Markdown view, while it is open.
    pub(crate) code: Option<Entity<Code>>,
    find: Entity<TextField>,
    finding: bool,
    found: Vec<Range<usize>>,
    path: String,
    title: String,
    base: Base,
    /// The number that the document and the Markdown view keep with each
    /// text that has all of `base` that is somebody else's. Of a text with
    /// another number nobody knows what the user took out and what came
    /// since: saving it takes nothing out, and asks where the two differ.
    era: usize,
    /// The lines somebody else changed that came into the text since a save
    /// was last told of.
    others: usize,
    stand: Stand,
    /// It was saved, and no letter typed since.
    is_saved: bool,
    /// Its page is not on show any more.
    is_left: bool,
    saves: Saves,
    names: Rc<Vec<Name>>,
    picking: Option<Picking>,
    /// A change not yet settled, by its count.
    pending: u64,
    turns: Turns,
    /// Whether the draft on this computer has the words as they are. None:
    /// it is not written yet.
    is_kept: Option<bool>,
    /// Whether the last draft came to be written.
    can_keep: bool,
    /// It is asked whether to discard what was typed.
    is_discarding: bool,
    /// Steps that were forgotten, until the user has seen that.
    forgotten: Forgotten,
    /// A note not yet in the brain.
    fresh: Option<Fresh>,
    /// The note's summary as last filled from its words.
    filled: Option<String>,
    /// The name it was opened under.
    begun_as: String,
    focus: FocusHandle,
}

impl EventEmitter<EditorEvent> for Editor {}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The saves on their way to the brain, which the app waits for as it ends.
#[derive(Clone, Default)]
pub struct Saves(Arc<AtomicUsize>);

/// One of them, until it is dropped.
struct OnItsWay(Saves);

impl Saves {
    fn begin(&self) -> OnItsWay {
        self.0.fetch_add(1, Ordering::SeqCst);
        OnItsWay(self.clone())
    }

    /// Waits until all have ended, for `most` at the longest.
    pub fn wait(&self, most: Duration) {
        let until = Instant::now() + most;
        while self.0.load(Ordering::SeqCst) > 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for OnItsWay {
    fn drop(&mut self) {
        self.0.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// What an editor needs of the app around it.
pub struct Around {
    pub brain: Brain,
    pub inbox: Option<String>,
    pub names: Rc<Vec<Name>>,
    pub saves: Saves,
}

impl Editor {
    pub fn new(
        around: Around,
        opened: Opened,
        paper: Paper,
        page: Page,
        reader: Option<Entity<Reader>>,
        cx: &mut Context<Self>,
    ) -> Editor {
        let document = paper.document.clone();
        cx.subscribe(&document, |me, _, ev, cx| match ev {
            DocumentEvent::Changed => me.changed(cx),
            DocumentEvent::OpenLink(to) if me.reader.is_none() => {
                cx.emit(EditorEvent::Follow(to.clone()))
            }
            _ => {}
        })
        .detach();
        // The pages offered go when the caret leaves the brackets.
        cx.observe(&document, |me, _, cx| {
            if me.picking.is_some() {
                me.look_for_link(cx);
            }
        })
        .detach();
        let find = cx.new(|cx| TextField::new(cx, "Find in the page"));
        cx.subscribe(&find, |me, _, ev, cx| match ev {
            FieldEvent::Changed => me.refind(cx),
            FieldEvent::Submit | FieldEvent::Down => me.step_find(true, cx),
            FieldEvent::Up => me.step_find(false, cx),
            _ => {}
        })
        .detach();
        let base = document.read(cx).text().to_string();
        // A summary that is the one its words would make was filled in for
        // the note, and is filled again as the note grows.
        let (head, body) = front::split(&base);
        let auto = front::summary(body);
        let filled = match opened.fresh {
            Some(_) => Some(String::new()),
            None => (front::field(&head.fields, "summary") == Some(&*auto)).then_some(auto),
        };
        let mut me = Editor {
            brain: around.brain,
            inbox: around.inbox.unwrap_or_default(),
            paper,
            page,
            lock: opened.lock,
            reader,
            code: None,
            find,
            finding: false,
            found: vec![],
            begun_as: opened.path.clone(),
            path: opened.path,
            title: opened.title,
            base: Base {
                text: base,
                version: opened.version,
            },
            era: 0,
            others: 0,
            stand: Stand::Fine,
            is_saved: false,
            is_left: false,
            saves: around.saves,
            names: around.names,
            picking: None,
            pending: 0,
            turns: Turns::default(),
            is_kept: None,
            can_keep: true,
            is_discarding: false,
            forgotten: Forgotten::default(),
            fresh: opened.fresh,
            filled,
            focus: cx.focus_handle(),
        };
        if let Some(fresh) = &me.fresh {
            let text = opened.draft.map_or(fresh.start.clone(), |d| d.text);
            document.update(cx, |d, cx| {
                d.open(text, me.typed_page(), cx);
                d.go_to_end(cx);
            });
            return me;
        }
        document.update(cx, |d, cx| d.set_page(me.typed_page(), cx));
        let Some(kept) = opened.draft.filter(|d| d.text != me.base.text) else {
            return me;
        };
        if me.base.version.is_some() && kept.base == me.base.text {
            // Typed in the page as it is: undo goes back to that.
            document.update(cx, |d, cx| d.change_to(&kept.text, None, cx));
            return me;
        }
        let was = Base {
            text: kept.base,
            version: kept.version,
        };
        let theirs = std::mem::replace(&mut me.base, was);
        document.update(cx, |d, cx| d.open(kept.text, me.typed_page(), cx));
        match theirs.version {
            Some(version) => {
                me.changed_by_others(theirs.text, version, cx);
            }
            None => me.stand = Stand::Gone,
        }
        me
    }

    fn typed_page(&self) -> Page {
        Page {
            may_type: self.lock.is_none(),
            ..self.page.clone()
        }
    }

    /// The page's text as it stands, its header and all.
    pub fn text<'a>(&self, cx: &'a App) -> &'a str {
        match &self.code {
            Some(code) => code.read(cx).text(),
            None => self.paper.document.read(cx).text(),
        }
    }

    fn typed_in(&self, cx: &App) -> usize {
        match &self.code {
            Some(code) => code.read(cx).typed_in(),
            None => self.paper.document.read(cx).typed_in(),
        }
    }

    fn set_typed_in(&self, era: usize, cx: &mut Context<Self>) {
        match &self.code {
            Some(code) => code.update(cx, |c, _| c.set_typed_in(era)),
            None => (self.paper.document).update(cx, |d, _| d.set_typed_in(era)),
        }
    }

    /// Undone to a text that somebody else's changes were not put into.
    fn is_of_before(&self, cx: &App) -> bool {
        self.typed_in(cx) != self.era && self.unsaved(cx)
    }

    /// Typed and not yet in the brain.
    pub fn unsaved(&self, cx: &App) -> bool {
        self.text(cx) != self.base.text
    }

    /// Something was typed: a note begun and left as it began holds nothing
    /// to file.
    pub fn written(&self, cx: &App) -> bool {
        match &self.fresh {
            Some(f) => {
                let now = self.text(cx);
                now != f.start && !front::title(front::split(now).1).is_empty()
            }
            None => self.unsaved(cx),
        }
    }

    /// Whether it writes in `brain`, and not in another read before it.
    pub fn is_of(&self, brain: &Brain) -> bool {
        self.brain.from() == brain.from()
    }

    /// The machine whose brain it writes in: none for this one's.
    pub fn of(&self) -> Option<&str> {
        self.brain.from().map(|from| from.name.as_str())
    }

    pub fn is_note(&self) -> bool {
        self.reader.is_none()
    }

    pub fn lock(&self) -> Option<Lock> {
        self.lock
    }

    /// Somebody else changed the page, and the two are not put together.
    pub fn is_both(&self) -> bool {
        matches!(self.stand, Stand::Both { .. })
    }

    pub fn is_gone(&self) -> bool {
        matches!(self.stand, Stand::Gone)
    }

    pub fn is_waiting(&self) -> bool {
        matches!(self.stand, Stand::Waits)
    }

    /// A save is on its way to the brain.
    pub fn is_saving(&self) -> bool {
        matches!(self.stand, Stand::Saving)
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    /// The name the note was begun under, kept as a draft until filed.
    pub fn begun_as(&self) -> &str {
        &self.begun_as
    }

    /// What it is called where it is on show, by its words as they are now.
    pub fn title(&self, cx: &App) -> String {
        let body = front::split(self.text(cx)).1;
        match self.is_note() {
            true => front::title(body),
            // A heading further down is not at the top of the page.
            false => (front::heading(body))
                .filter(|_| body.trim_start().starts_with('#'))
                .unwrap_or_else(|| self.title.clone()),
        }
    }

    /// A note of the inbox, whose header is filled in for it.
    fn is_filed_note(&self) -> bool {
        let in_inbox = self.path.strip_prefix(&*self.inbox);
        self.fresh.is_some()
            || !self.inbox.is_empty() && in_inbox.is_some_and(|rest| rest.starts_with('/'))
    }

    /// How it stands, in a few words.
    pub fn status(&self, cx: &App) -> SharedString {
        if let Some(lock) = self.lock {
            return lock.says().into();
        }
        let is_all = matches!(self.stand, Stand::Fine) && !self.written(cx);
        if let Some(others) = self.others().filter(|_| is_all && self.is_saved) {
            return format!("Saved{others}").into();
        }
        let says = match self.stand {
            Stand::Saving => "Saving…",
            Stand::Waits if self.is_kept == Some(true) => "Kept here until the brain is back",
            Stand::Waits => "The brain is away",
            Stand::Refused(_) | Stand::Both { .. } | Stand::Gone => "Not saved",
            Stand::Fine if !self.written(cx) => match (self.is_note(), &self.fresh) {
                (true, Some(_)) => "",
                (true, None) => "In the inbox",
                (false, _) if self.is_saved => "Saved",
                (false, _) => "",
            },
            Stand::Fine if self.is_kept == Some(false) => "Not kept on this computer yet",
            Stand::Fine if self.is_note() => "Esc files it in the inbox",
            Stand::Fine if self.is_kept == Some(true) => "Kept",
            Stand::Fine => "",
        };
        says.into()
    }

    /// What of somebody else's was saved with it, as said after its name.
    pub fn others(&self) -> Option<String> {
        match self.others {
            0 => None,
            1 => Some(", with 1 line somebody else changed".into()),
            n => Some(format!(", with {n} lines somebody else changed")),
        }
    }

    /// The brain has no such page any more, as its list says.
    pub fn is_out(&mut self, cx: &mut Context<Self>) {
        if self.unsaved(cx) && !self.is_saving() {
            self.stand = Stand::Gone;
        }
    }

    // ---- Shown and left.

    /// The keys go to its words.
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        match &self.code {
            Some(code) => Code::focus(code, window, cx),
            None => window.focus(&self.paper.document.focus_handle(cx), cx),
        }
    }

    /// The keys are its own.
    pub fn is_typing(&self, window: &Window, cx: &App) -> bool {
        self.focus.is_focused(window)
            || self.find.read(cx).is_focused(window)
            || (self.code.as_ref()).is_some_and(|code| code.read(cx).is_focused(window))
            || (self.paper.document.focus_handle(cx)).is_focused(window)
    }

    /// Whether the page shows its Markdown.
    pub fn is_over(&self) -> bool {
        self.code.is_some()
    }

    /// It is on show again: in `reader`, or as a note.
    pub fn come_back(&mut self, reader: Option<Entity<Reader>>, cx: &mut Context<Self>) {
        self.is_left = false;
        self.reader = reader;
        self.show_both(true, cx);
    }

    /// Its page is left: what was typed is kept, and goes to the brain,
    /// unless somebody else changed the page or took it out.
    pub fn leave(&mut self, cx: &mut Context<Self>) {
        self.is_left = true;
        self.picking = None;
        self.show_both(false, cx);
        self.close_code(cx);
        self.keep_now(cx);
        self.save_unasked(cx);
    }

    /// Saves without the user asking for it: what only they can settle, a
    /// page somebody else changed or took out, stays as it is.
    pub fn save_unasked(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.stand, Stand::Both { .. } | Stand::Gone) {
            self.save(cx);
        }
    }

    /// The page as it was read again. It takes the place of a text nothing
    /// was typed in; over one that something was, the save finds out. One
    /// that is a record now is typed in no more.
    pub fn reread(
        &mut self,
        shown: &Shown,
        is_kept: bool,
        is_record: bool,
        page: Page,
        cx: &mut Context<Self>,
    ) {
        self.page = page;
        let was_away = !is_kept && self.lock == Some(Lock::Away);
        if is_record && self.lock != Some(Lock::Record) {
            self.show_both(false, cx);
            self.close_code(cx);
            self.picking = None;
        }
        self.lock = match self.lock {
            _ if is_record => Some(Lock::Record),
            Some(Lock::Away) if is_kept => Some(Lock::Away),
            _ => None,
        };
        let page = self.typed_page();
        let document = self.paper.document.clone();
        document.update(cx, |d, cx| d.set_page(page, cx));
        if let Some(code) = &self.code {
            code.update(cx, |c, cx| c.set_editable(self.lock.is_none(), cx));
        }
        if is_kept || self.is_saving() || self.base.version.as_ref() == Some(&shown.version) {
            return;
        }
        let (text, version) = (shown.text.clone(), shown.version.clone());
        if !self.unsaved(cx) {
            if self.put_together(&text.clone(), &text.clone(), text, version, cx) {
                self.stand = Stand::Fine;
            }
        } else if was_away {
            self.changed_by_others(text, version, cx);
        }
        cx.notify();
    }

    /// Opens the page's Markdown, every byte of it, or puts it away.
    pub fn turn_over(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.code.is_some() {
            self.close_code(cx);
        } else {
            self.show_both(false, cx);
            let (text, may_type) = (self.text(cx).to_string(), self.lock.is_none());
            let typed_in = self.typed_in(cx);
            let code = cx.new(|cx| {
                let mut c = Code::new(cx);
                c.set_wrap(true, cx);
                c.set_prose(true, cx);
                c.set_text_size(e::TEXT, cx);
                c.set_lang(Some(&MARKDOWN), cx);
                c.set(&text, cx);
                c.set_typed_in(typed_in);
                c.edit(may_type, window, cx);
                c
            });
            cx.subscribe_in(&code, window, |me, _, ev, window, cx| match ev {
                CodeEvent::Changed => me.changed(cx),
                CodeEvent::Save => me.save(cx),
                CodeEvent::Escape => me.turn_over(window, cx),
                CodeEvent::Moved => {}
            })
            .detach();
            self.picking = None;
            self.code = Some(code);
        }
        self.focus(window, cx);
        self.refind(cx);
        cx.notify();
    }

    fn close_code(&mut self, cx: &mut Context<Self>) {
        if let Some(code) = self.code.take() {
            let (text, typed_in) = (code.read(cx).text().to_string(), code.read(cx).typed_in());
            (self.paper.document).update(cx, |d, cx| {
                d.change_to(&text, None, cx);
                d.set_typed_in(typed_in);
            });
        }
    }

    // ---- What was typed is kept.

    fn changed(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.is_saved) {
            self.others = 0;
        }
        self.is_kept = None;
        self.has_base(cx);
        self.look_for_link(cx);
        if self.finding {
            self.refind(cx);
        }
        self.pending += 1;
        let pending = self.pending;
        cx.spawn(async move |me, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(e::SETTLE_MS))
                .await;
            let _ = me.update(cx, |me, cx| {
                if me.pending == pending {
                    // One kept while a save is on its way is there before
                    // the save ends.
                    me.keep_draft(me.is_saving(), cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Keeps what is typed before anything else is done.
    pub fn keep_now(&mut self, cx: &mut Context<Self>) {
        self.keep_draft(true, cx);
    }

    /// Keeps the text as a draft while it is not in the brain, and forgets
    /// the draft once it is; `now`, or in the background.
    pub(crate) fn keep_draft(&mut self, now: bool, cx: &mut Context<Self>) {
        let Some(cache) = self.brain.folder().map(Path::to_owned) else {
            self.can_keep = false;
            return;
        };
        self.pending += 1;
        let path = self.path.clone();
        let draft = self.written(cx).then(|| Draft {
            path: path.clone(),
            // None is known: it is empty, and the two are put together
            // without one when it is opened again.
            base: match self.is_of_before(cx) {
                true => String::new(),
                false => self.base.text.clone(),
            },
            version: self.base.version.clone(),
            text: self.text(cx).to_string(),
            // A note not yet in the brain goes there when it is closed.
            goes_by_itself: self.fresh.is_none(),
        });
        let turn = self.turns.next();
        let keep = move || match draft {
            Some(d) => {
                let kept = draft::keep_draft(&cache, &d);
                if let Err(err) = &kept {
                    log::warn!("the draft of {path} was not kept: {err}");
                }
                Some(kept.is_ok())
            }
            None => {
                draft::drop_draft(&cache, &path);
                None
            }
        };
        if now {
            let kept = turn.take(keep).flatten();
            self.has_kept(kept);
            return;
        }
        let pending = self.pending;
        let kept = cx.background_spawn(async move { turn.take(keep).flatten() });
        cx.spawn(async move |me, cx| {
            let kept = kept.await;
            let _ = me.update(cx, |me, cx| {
                if me.pending == pending {
                    me.has_kept(kept);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn has_kept(&mut self, kept: Option<bool>) {
        self.is_kept = kept;
        self.can_keep = kept != Some(false);
    }

    /// Whether what is typed can be kept on this computer.
    pub fn can_keep(&self) -> bool {
        self.can_keep
    }

    fn asks_to_discard(&mut self, is_asked: bool, cx: &mut Context<Self>) {
        self.is_discarding = is_asked;
        cx.notify();
    }

    /// Puts the page back as the brain has it: what was typed is gone.
    fn discard(&mut self, cx: &mut Context<Self>) {
        self.is_discarding = false;
        self.forgotten = Forgotten::default();
        self.code = None;
        let stand = std::mem::replace(&mut self.stand, Stand::Fine);
        if let Stand::Both { merge, version, .. } = stand {
            self.base = Base {
                text: merge.theirs(),
                version: Some(version),
            };
        }
        let (text, page) = (self.base.text.clone(), self.typed_page());
        (self.paper.document).update(cx, |d, cx| d.open(text, page, cx));
        self.set_typed_in(self.era, cx);
        self.keep_now(cx);
        cx.emit(EditorEvent::Discarded);
        cx.notify();
    }

    // ---- Links to pages.

    /// Opens or closes the pages offered for the `[[` before the caret.
    fn look_for_link(&mut self, cx: &mut Context<Self>) {
        let was = self.picking.take();
        if self.code.is_none()
            && let Some((words, caret)) = self.paper.document.read(cx).at_caret()
            && let Some(start) = link_open(words, caret)
        {
            let picks = complete(&words[start..caret], &self.names);
            let at = (was.as_ref()).filter(|was| was.start == start && was.picks == picks);
            self.picking = (!picks.is_empty()).then_some(Picking {
                start,
                at: at.map_or(0, |was| was.at),
                picks,
            });
        }
        if was.is_some() || self.picking.is_some() {
            cx.notify();
        }
    }

    /// Writes the page picked in place of the open `[[`, as a link.
    fn take_pick(&mut self, n: usize, cx: &mut Context<Self>) {
        let Some(p) = self.picking.take() else {
            return;
        };
        let Some(&name) = p.picks.get(n) else {
            return;
        };
        let link = format!("[[{}]]", self.names[name].slug);
        self.paper.document.update(cx, |d, cx| {
            let Some((words, caret)) = d.at_caret() else {
                return;
            };
            let closed = words[caret..].starts_with("]]");
            let end = if closed { caret + 2 } else { caret };
            d.put(p.start - 2..end, &link, cx);
        });
        cx.notify();
    }

    /// The pages offered for a link take the arrows and Enter.
    fn pick(&mut self, by: Option<isize>, cx: &mut Context<Self>) {
        let Some(p) = &mut self.picking else {
            return;
        };
        match by {
            Some(by) => p.at = (p.at as isize + by).rem_euclid(p.picks.len() as isize) as usize,
            None => {
                let at = p.at;
                self.take_pick(at, cx);
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    // ---- Keys and find.

    fn key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let m = &k.modifiers;
        let ctrl = (m.control || m.platform) && !m.alt && !m.shift;
        match k.key.as_str() {
            "f" if ctrl => self.open_find(window, cx),
            "s" if ctrl => {
                let was_both = self.is_both_shown();
                self.save(cx);
                if was_both && !self.is_both_shown() {
                    self.focus(window, cx);
                }
            }
            "e" if ctrl => self.turn_over(window, cx),
            // One thing at a time, from the last opened.
            "escape" if self.picking.is_some() => self.picking = None,
            "escape" if self.finding => self.close_find(window, cx),
            "escape" if self.is_both_shown() => {
                self.show_both(false, cx);
                self.focus(window, cx);
            }
            "escape" => cx.emit(EditorEvent::Leave),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finding = true;
        let chosen = match &self.code {
            Some(code) => code.read(cx).selected_text().to_string(),
            None => {
                let d = self.paper.document.read(cx);
                d.selection()
                    .map_or(String::new(), |r| d.text()[r].to_string())
            }
        };
        self.find.update(cx, |f, cx| {
            match chosen.is_empty() || chosen.contains('\n') {
                true => f.select_everything(cx),
                false => f.set(&chosen, true, cx),
            }
        });
        field::focus(&self.find, window, cx);
        self.refind(cx);
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finding = false;
        self.refind(cx);
        self.focus(window, cx);
    }

    /// Finds the words again in the text as it is now; none once the find
    /// is closed.
    fn refind(&mut self, cx: &mut Context<Self>) {
        let words = match self.finding {
            true => self.find.read(cx).text.clone(),
            false => String::new(),
        };
        self.found = match &self.code {
            Some(code) => {
                let found = find_all(code.read(cx).text(), &words);
                code.update(cx, |c, cx| c.set_found(found.clone(), cx));
                found
            }
            None => (self.paper.document).update(cx, |d, cx| d.find(&words, cx).to_vec()),
        };
        cx.notify();
    }

    /// The next find after the caret (or the one before), chosen.
    fn step_find(&mut self, forward: bool, cx: &mut Context<Self>) {
        let at = match &self.code {
            Some(code) => code.read(cx).selection(),
            None => self.paper.document.read(cx).chosen(),
        };
        let next = match forward {
            true => (self.found.iter().find(|f| f.start > at.start)).or(self.found.first()),
            false => (self.found.iter().rfind(|f| f.start < at.start)).or(self.found.last()),
        };
        let Some(next) = next.cloned() else {
            return;
        };
        match &self.code {
            Some(code) => code.update(cx, |c, cx| c.select(next, cx)),
            None => (self.paper.document).update(cx, |d, cx| d.go_to(next, cx)),
        }
    }

    // ---- To the brain.

    /// How the text's header is filled in as it is saved on `day`.
    fn dating(&self, day: &str) -> Dating {
        Dating {
            is_note: self.is_filed_note(),
            filled: self.filled.clone(),
            day: day.to_owned(),
        }
    }

    /// Changes the header under the words, beside the steps to undo.
    fn amend(&mut self, text: &str, cx: &mut Context<Self>) {
        match &self.code {
            Some(code) => code.update(cx, |c, cx| c.amend(text, cx)),
            None => (self.paper.document).update(cx, |d, cx| d.amend(text, cx)),
        }
    }

    /// Writes each `[[` typed as words and never closed as two plain
    /// letters. The brain takes it for the start of a link up to the next
    /// `]]`, however far, and refuses a page with a link to nowhere.
    fn close_brackets(&mut self, cx: &mut Context<Self>) {
        // In the Markdown view the writer has the say.
        if self.code.is_some() {
            return;
        }
        let (d, base) = (self.paper.document.read(cx), &self.base.text);
        let (text, mut open) = (d.text(), d.open_brackets());
        open.retain(|at| {
            let from = text[..*at].rfind('\n').map_or(0, |i| i + 1);
            let line = text[from..].lines().next().unwrap_or_default();
            !base.lines().any(|was| was == line)
        });
        if !open.is_empty() {
            let puts: Vec<_> = (open.iter().map(|at| (*at..*at, "\\".to_owned()))).collect();
            let text = with_puts(text, &puts);
            self.amend(&text, cx);
        }
    }

    /// Hands what was typed to the brain, if anything was. It is never
    /// written over what somebody else wrote: then both are shown, and this
    /// saves the two together, once every place is picked. A page taken out
    /// is a new one by this only.
    pub fn save(&mut self, cx: &mut Context<Self>) {
        if self.lock == Some(Lock::Record) {
            return;
        }
        match &self.stand {
            Stand::Saving => return,
            Stand::Both { is_shown: true, .. } => return self.save_both(cx),
            Stand::Both { .. } => return self.show_both(true, cx),
            _ => {}
        }
        if self.lock.is_some() || !self.written(cx) {
            return;
        }
        self.close_brackets(cx);
        if self.is_of_before(cx)
            && let Some(version) = self.base.version.clone()
        {
            if !self.changed_by_others(self.base.text.clone(), version, cx) {
                return;
            }
            if !self.unsaved(cx) {
                return self.goes_on(cx);
            }
        }
        let today = time::OffsetDateTime::now_local()
            .unwrap_or_else(|_| time::OffsetDateTime::now_utc())
            .date();
        let day = today.to_string();
        self.title = self.title(cx);
        // A note not yet in the brain is named by its first line.
        let named = self.fresh.as_ref().is_some_and(|f| f.named);
        let name = match named {
            true => Place::First(front::note_stem(&self.inbox, &day, &self.title)),
            false => Place::Of(self.path.clone()),
        };
        let message = match (self.is_filed_note(), self.fresh.is_some()) {
            (true, true) => format!("Catch a note in Ahjo Brain: {}", self.title),
            (true, false) => format!("Write on a note in Ahjo Brain: {}", self.title),
            (false, _) => format!("Edit {} in Ahjo Brain", self.title),
        };
        let over = match (&self.stand, &self.base.version) {
            (Stand::Gone, _) | (_, None) => Over::Nothing,
            (_, Some(version)) => Over::Version(version.clone()),
        };
        let base = self.base.text.clone();
        self.keep_now(cx);
        self.stand = Stand::Saving;
        cx.notify();
        let (brain, held, dating) = (self.brain.clone(), self.saves.begin(), self.dating(&day));
        let (path, typed) = (self.path.clone(), self.text(cx).to_string());
        let (sent, drafts) = (typed.clone(), self.turns.clone());
        // It runs to its end also when the app does not wait for it.
        let job = runtime().spawn(async move {
            let saved = write(&brain, name, (&base, &typed), dating, message, over).await;
            if let (Ok(Saved::Written(_)), Some(cache)) = (&saved, brain.folder()) {
                drafts.alone(|| {
                    if draft::read_draft(cache, &path).is_some_and(|d| d.text == typed) {
                        draft::drop_draft(cache, &path);
                    }
                });
            }
            drop(held);
            saved
        });
        // Held until it ends, also when its page is left meanwhile.
        let me = cx.entity();
        cx.spawn(async move |_, cx| {
            let saved = job.await;
            me.update(cx, |me, cx| {
                me.stand = Stand::Fine;
                match saved {
                    Ok(Ok(Saved::Written(all))) => {
                        me.filled = all.auto.or(me.filled.take());
                        let version = all.written.version.clone();
                        if !all.is_joined {
                            me.base = Base {
                                text: all.text,
                                version: Some(version),
                            };
                            me.has_base(cx);
                        } else {
                            // The brain has what was sent, and theirs. What
                            // was typed since goes on over the two, or
                            // stands beside them.
                            me.base.text = sent;
                            if !me.changed_by_others(all.text, version, cx) {
                                cx.notify();
                                return;
                            }
                        }
                        me.is_written(&day, all.written, cx);
                        me.goes_on(cx);
                    }
                    Ok(Ok(Saved::Changed(Some(theirs)))) => {
                        if me.changed_by_others(theirs.text, theirs.version, cx) {
                            match me.unsaved(cx) {
                                true => me.save(cx),
                                false => me.goes_on(cx),
                            }
                        }
                    }
                    Ok(Ok(Saved::Changed(None))) => me.not_saved(Stand::Gone, cx),
                    Ok(Err(why)) if is_away(&why) => me.not_saved(Stand::Waits, cx),
                    Ok(Err(why)) => me.not_saved(Stand::Refused(why.message), cx),
                    Err(why) => me.not_saved(Stand::Refused(why.to_string()), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn not_saved(&mut self, stand: Stand, cx: &mut Context<Self>) {
        self.stand = stand;
        self.keep_now(cx);
        cx.emit(EditorEvent::NotSaved);
    }

    /// The brain has what was sent on `day`.
    fn is_written(&mut self, day: &str, written: Written, cx: &mut Context<Self>) {
        let (now, auto) = self.dating(day).dated(self.text(cx));
        self.filled = auto.or(self.filled.take());
        let was = std::mem::replace(&mut self.path, written.path);
        self.begun_as = self.path.clone();
        self.fresh = None;
        self.amend(&now, cx);
        // What was typed since is kept under the page's name before the
        // draft under the old one goes.
        self.keep_now(cx);
        if let Some(folder) = self.brain.folder()
            && was != self.path
        {
            draft::drop_draft(folder, &was);
        }
    }

    /// A left page goes on until the brain has all of it.
    fn goes_on(&mut self, cx: &mut Context<Self>) {
        if self.is_left && self.unsaved(cx) {
            return self.save(cx);
        }
        self.keep_now(cx);
        self.is_saved = !self.unsaved(cx);
        cx.emit(EditorEvent::Saved);
    }

    // ---- Somebody else's text.

    /// The text has all of the base that is somebody else's: it is as the
    /// brain has it.
    fn has_base(&mut self, cx: &mut Context<Self>) {
        if self.typed_in(cx) != self.era && !self.unsaved(cx) {
            self.set_typed_in(self.era, cx);
        }
    }

    /// The text and `theirs`, by what the user's is known to have changed.
    fn merged(&self, theirs: &str, cx: &App) -> Merge {
        match self.is_of_before(cx) || self.base.text.is_empty() {
            true => Merge::of_two(self.text(cx), theirs),
            false => Merge::of(&self.base.text, self.text(cx), theirs),
        }
    }

    /// The page is `theirs` now. Where they changed other lines, what was
    /// typed goes on over theirs at once, and this answers so; else the two
    /// stand beside each other until the user puts them together.
    fn changed_by_others(
        &mut self,
        theirs: String,
        version: String,
        cx: &mut Context<Self>,
    ) -> bool {
        let merge = self.merged(&theirs, cx);
        if let Some(both) = merge.text() {
            if !self.is_of_before(cx) {
                self.others += lines_of_others(&self.base.text, self.text(cx), &theirs);
            }
            return self.put_together(&both, &both, theirs, version, cx);
        }
        let stand = Stand::Both {
            merge,
            version,
            is_shown: !self.is_left,
        };
        self.not_saved(stand, cx);
        false
    }

    /// Makes `both` of the text and `theirs`, which is what the brain has
    /// from now on. What is only theirs goes in beside the steps to undo,
    /// which gives `beside`; what the user gave up of their own is a step,
    /// and the texts before it are of an era before. Only a text that became
    /// `both` has `theirs` as its base: false, and nothing is saved, where
    /// it did not.
    fn put_together(
        &mut self,
        both: &str,
        beside: &str,
        theirs: String,
        version: String,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut forgotten = Forgotten::default();
        let mut is_new_era = self.is_of_before(cx) || both != beside;
        // Under the Markdown is the page as it was when that was opened,
        // which a step goes back to.
        let document = self.paper.document.clone();
        if self.code.is_some() && document.read(cx).typed_in() == self.era {
            let under = Merge::of(&self.base.text, document.read(cx).text(), &theirs);
            match under.text() {
                Some(under) => forgotten = document.update(cx, |d, cx| d.join(&under, cx)),
                None => is_new_era = true,
            }
        }
        if !self.is_of_before(cx) {
            let now = match &self.code {
                Some(code) => code.update(cx, |c, cx| c.join(beside, cx)),
                None => document.update(cx, |d, cx| d.join(beside, cx)),
            };
            forgotten.undo |= now.undo;
            forgotten.redo |= now.redo;
        }
        self.forgotten.undo |= forgotten.undo;
        self.forgotten.redo |= forgotten.redo;
        if self.text(cx) != both {
            match &self.code {
                Some(code) => code.update(cx, |c, cx| c.change_to(both, cx)),
                None => document.update(cx, |d, cx| d.change_to(both, None, cx)),
            }
        }
        if self.text(cx) != both {
            let why = "The page did not take in what somebody else wrote.";
            self.not_saved(Stand::Refused(why.into()), cx);
            return false;
        }
        self.era += usize::from(is_new_era);
        self.set_typed_in(self.era, cx);
        self.base = Base {
            text: theirs,
            version: Some(version),
        };
        true
    }

    /// Whether the two are on show to be put together. A record's never are.
    pub(crate) fn is_both_shown(&self) -> bool {
        self.lock != Some(Lock::Record) && matches!(self.stand, Stand::Both { is_shown: true, .. })
    }

    /// Shows both texts, if there are two, or goes back to the user's own.
    pub(crate) fn show_both(&mut self, on: bool, cx: &mut Context<Self>) {
        let now = match &self.stand {
            Stand::Both { merge, .. } if on => Some(self.merged(&merge.theirs(), cx)),
            _ => None,
        };
        if let Stand::Both {
            merge, is_shown, ..
        } = &mut self.stand
        {
            // Typed on or undone since.
            if let Some(now) = now.filter(|now| !merge.same(now)) {
                *merge = now;
            }
            *is_shown = on;
            cx.notify();
        }
    }

    /// Saves the two put together, once every place is picked.
    fn save_both(&mut self, cx: &mut Context<Self>) {
        let Stand::Both { merge, version, .. } = &self.stand else {
            return;
        };
        let Some(text) = merge.text() else {
            return;
        };
        if merge.mine() != self.text(cx) {
            return self.show_both(true, cx);
        }
        let (theirs, version) = (merge.theirs(), version.clone());
        let beside = merge.clone().text_with(Side::Mine);
        self.stand = Stand::Fine;
        if !self.put_together(&text, &beside, theirs, version, cx) {
            return;
        }
        match self.unsaved(cx) {
            true => self.save(cx),
            false => self.goes_on(cx),
        }
    }

    /// Picks a side in each place where there are two: the lines not picked,
    /// and the text put together.
    #[cfg(test)]
    pub fn picked(&mut self, mut side: impl FnMut() -> Side) -> (String, String) {
        let Stand::Both { merge, .. } = &mut self.stand else {
            panic!("there are not two texts");
        };
        for piece in &mut merge.pieces {
            piece.pick = (piece.kind == merge::Kind::Both).then(&mut side);
        }
        let left = (merge.rows().into_iter()).filter(|row| row.sign == merge::Sign::Left);
        let left: Vec<String> = left.map(|row| row.text).collect();
        (left.join("\n"), merge.text().unwrap())
    }

    fn chose(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        match choice {
            Choice::Pick(piece, side) => {
                if let Stand::Both { merge, .. } = &mut self.stand {
                    merge.pieces[piece].pick = Some(side);
                }
            }
            Choice::SaveBoth => self.save_both(cx),
            Choice::KeepEditing => self.show_both(false, cx),
            // Not offered: nothing is written over theirs.
            Choice::Overwrite => {}
        }
        if !self.is_both_shown() {
            self.focus(window, cx);
        }
        cx.notify();
    }
}

/// How a text's header is filled in as it is saved.
struct Dating {
    is_note: bool,
    /// The note's summary as last filled from its words.
    filled: Option<String>,
    day: String,
}

impl Dating {
    /// The text as it is saved, and the summary filled in for a note. A page
    /// says the day it was updated, where it keeps one; the rest of its
    /// header is the writer's.
    fn dated(&self, text: &str) -> (String, Option<String>) {
        let (mut head, body) = front::split(text);
        let mut auto = None;
        head.fields = match self.is_note {
            true => {
                let filled = self.filled.as_deref();
                let (fields, summary) = front::fill_note(&head.fields, body, &self.day, filled);
                auto = summary;
                fields
            }
            false => front::fill_page(&head.fields, &self.day),
        };
        (front::join(&head, body), auto)
    }
}

/// How many lines of a page's words somebody else changed, its text having
/// been `was`.
fn lines_of_others(was: &str, mine: &str, theirs: &str) -> usize {
    let words = |text| front::split(text).1;
    let merge = Merge::of(words(was), words(mine), words(theirs));
    merge.changed_lines().0
}

/// What a save writes.
enum Place {
    /// The page at this path.
    Of(String),
    /// A new page, at the first path from this stem that no page has.
    First(String),
}

/// How a save ended.
enum Saved {
    Written(All),
    /// Not written: someone else changed the same lines meanwhile, and this
    /// is how the page is now. None: it is gone.
    Changed(Option<Shown>),
}

/// What a save wrote.
struct All {
    written: Written,
    text: String,
    /// The summary filled in for a note.
    auto: Option<String>,
    /// It has what somebody else wrote meanwhile.
    is_joined: bool,
}

/// How many names a new note is tried under.
const NAMES: usize = 1000;

/// Writes `mine`, typed in `was`, and with it what somebody else changed in
/// other lines meanwhile. All of it is done here, so that it is also when
/// the app ends without waiting for more than this.
async fn write(
    brain: &Brain,
    name: Place,
    (was, mine): (&str, &str),
    dating: Dating,
    message: String,
    mut over: Over,
) -> Result<Saved, Error> {
    let written = |written, (text, auto), is_joined| {
        Ok(Saved::Written(All {
            written,
            text,
            auto,
            is_joined,
        }))
    };
    let path = match name {
        Place::Of(path) => path,
        Place::First(stem) => {
            let sent = dating.dated(mine);
            for n in 1..=NAMES {
                let path = match n {
                    1 => format!("{stem}.md"),
                    n => format!("{stem}-{n}.md"),
                };
                match brain.write(&path, &sent.0, &message, Over::Nothing).await {
                    Ok(done) => return written(done, sent, false),
                    Err(NotWritten::Changed) => {}
                    Err(NotWritten::Refused(why)) => return Err(why),
                }
            }
            let why = format!("{NAMES} notes are called {stem} already");
            return Err(Error::new("no_name_left", why));
        }
    };
    let (mut was, mut mine, mut is_joined) = (was.to_owned(), mine.to_owned(), false);
    loop {
        let sent = dating.dated(&mine);
        match brain.write(&path, &sent.0, &message, over.clone()).await {
            Ok(done) => return written(done, sent, is_joined),
            Err(NotWritten::Changed) => {}
            Err(NotWritten::Refused(why)) => return Err(why),
        }
        let theirs = match brain.show(&path).await {
            Ok(theirs) => theirs,
            Err(error) if is_gone(&error) => return Ok(Saved::Changed(None)),
            Err(error) => return Err(error),
        };
        if matches!(&over, Over::Version(version) if *version == theirs.version) {
            let why = "The brain says that the page changed, and has it as it was.";
            return Err(Error::new("not_written", why));
        }
        let Some(both) = Merge::of(&was, &mine, &theirs.text).text() else {
            return Ok(Saved::Changed(Some(theirs)));
        };
        is_joined = true;
        if both == theirs.text {
            let done = Written {
                path,
                version: theirs.version,
                commit: None,
            };
            return written(done, (both, None), true);
        }
        over = Over::Version(theirs.version);
        (was, mine) = (theirs.text, both);
    }
}

/// Turns the page of `ed` over to its Markdown, and back.
pub fn turner(ed: &Entity<Editor>, is_over: bool, t: &Theme) -> impl IntoElement {
    let ed = ed.clone();
    let kind = if is_over { Kind::Plain } else { Kind::Quiet };
    kit::button(t, "markdown", "Markdown", kind)
        .debug_selector(|| "markdown".into())
        .tooltip(kit::tip("The page's Markdown, with its header (Ctrl+E)"))
        .on_click(move |_, window, cx| ed.update(cx, |ed, cx| ed.turn_over(window, cx)))
}

impl Editor {
    /// A note's head: what it is, how it stands, and Done.
    fn bar(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let written = self.written(cx);
        let name = match self.fresh.is_some() && !written {
            true => "New note",
            false => "Note",
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(size::HEAD_GAP))
            .h(px(e::BAR))
            .px(px(e::PAD))
            .border_b_1()
            .border_color(t.divider)
            .text_size(px(size::TEXT))
            .child(div().flex_1().child(kit::label(t, name)))
            .child(div().flex_none().text_color(t.dim).child(self.status(cx)))
            .child(turner(&cx.entity(), self.code.is_some(), t))
            .child(
                kit::button(
                    t,
                    "done",
                    "Done",
                    if written { Kind::Primary } else { Kind::Quiet },
                )
                .tooltip(kit::tip("File it in the inbox and close (Esc)"))
                .on_click(cx.listener(|_, _, _, cx| cx.emit(EditorEvent::Leave))),
            )
    }

    /// Why it is not saved, and what can be done, over the words.
    fn trouble(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let kept = match self.can_keep {
            true => "Your text is kept",
            false => "Your text could not be kept on this computer",
        };
        if self.lock == Some(Lock::Record) {
            return self.unsaved(cx).then(|| self.discards(kept, t, cx));
        }
        let (words, act): (String, Option<AnyElement>) = match &self.stand {
            Stand::Refused(why) => (format!("Not saved: {why}"), None),
            Stand::Gone => {
                let words = format!(
                    "This page was taken out of the brain. {kept}. Ctrl+S puts it back as a new \
                     page."
                );
                (words, None)
            }
            Stand::Both { is_shown, .. } if !is_shown => {
                let show = pane::act(t, "show-both", "Show both")
                    .debug_selector(|| "show-both".into())
                    .on_click(cx.listener(|me, _, _, cx| me.show_both(true, cx)));
                let words = format!("Somebody else changed this page. {kept}.");
                (words, Some(show.into_any_element()))
            }
            _ => {
                let words = match self.forgotten {
                    Forgotten { undo: true, .. } => {
                        "Undo starts anew from here: somebody else changed words of an earlier step."
                    }
                    Forgotten { redo: true, .. } => {
                        "What you undid cannot be made again: somebody else changed those words."
                    }
                    _ => return None,
                };
                let seen = pane::act(t, "undo-seen", "OK")
                    .debug_selector(|| "undo-seen".into())
                    .on_click(cx.listener(|me, _, _, cx| {
                        me.forgotten = Forgotten::default();
                        cx.notify();
                    }));
                return Some(
                    div()
                        .debug_selector(|| "undo-anew".into())
                        .child(self.over_words(words.into(), [seen.into_any_element()], t))
                        .into_any_element(),
                );
            }
        };
        Some(self.over_words(words, act, t))
    }

    /// What was typed before the page was a record can only be discarded,
    /// which is asked twice: nothing brings it back.
    fn discards(&self, kept: &str, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let act =
            |id: &'static str, label: &'static str, does: fn(&mut Self, &mut Context<Self>)| {
                pane::act(t, id, label)
                    .debug_selector(move || id.into())
                    .on_click(cx.listener(move |me, _, _, cx| does(me, cx)))
                    .into_any_element()
            };
        if self.is_discarding {
            let words = "Discard your text? It is nowhere else, and does not come back.";
            let acts = [
                act("discard", "Discard my text", Self::discard),
                act("keep", "Keep it", |me, cx| me.asks_to_discard(false, cx)),
            ];
            return self.over_words(words.into(), acts, t);
        }
        let words = format!("This is a record now. {kept}.");
        let ask = act("ask-discard", "Discard my text…", |me, cx| {
            me.asks_to_discard(true, cx)
        });
        self.over_words(words, [ask], t)
    }

    /// `words` over the page's own, with their `acts`.
    fn over_words(
        &self,
        words: String,
        acts: impl IntoIterator<Item = AnyElement>,
        t: &Theme,
    ) -> AnyElement {
        div()
            .debug_selector(|| "not-saved".into())
            .flex_none()
            .px(px(e::PAD))
            .py(px(size::HEAD_GAP))
            .bg(t.surface)
            .border_b_1()
            .border_color(t.divider)
            .text_size(px(size::TEXT))
            .child(pane::asks(t, words, acts))
            .into_any_element()
    }

    /// Both texts, theirs beside what was typed.
    fn both(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.is_both_shown() {
            return None;
        }
        let Stand::Both {
            merge,
            is_shown: true,
            ..
        } = &self.stand
        else {
            return None;
        };
        let me = cx.weak_entity();
        let on: OnChoice = Rc::new(move |choice, window, cx| {
            let _ = me.update(cx, |me, cx| me.chose(choice, window, cx));
        });
        let choices = merge::choices(t, merge.is_settled(), None, false, &on);
        Some(
            pane::scroll("both")
                .debug_selector(|| "both".into())
                .size_full()
                .p(px(e::PAD))
                .gap(px(size::HEAD_GAP))
                .text_size(px(e::TEXT))
                .child(pane::asks(t, merge.says(""), choices))
                .child(merge::legend(t, merge))
                .child(merge::prose("both-texts", merge, "", &on))
                .into_any_element(),
        )
    }

    fn find_band(&self, t: &Theme, cx: &App) -> Option<impl IntoElement + use<>> {
        let count = match self.found.len() {
            0 if self.find.read(cx).text.is_empty() => String::new(),
            0 => "None found".into(),
            n => format!("{n} found"),
        };
        self.finding.then(|| {
            div()
                .debug_selector(|| "find".into())
                .flex()
                .flex_none()
                .items_center()
                .gap(px(size::HEAD_GAP))
                .px(px(e::PAD))
                .py(px(size::HEAD_GAP))
                .border_b_1()
                .border_color(t.divider)
                .text_size(px(size::TEXT))
                .child(div().flex_1().child(self.find.clone()))
                .child(div().flex_none().text_color(t.dim).child(count))
        })
    }

    /// The pages offered for a link, under the caret as this frame has it:
    /// what was typed is laid out only while the frame is drawn.
    fn offered(&self, t: &Theme, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let document = self.paper.document.clone();
        self.picking.as_ref().map(|p| {
            let mut list = div()
                .debug_selector(|| "picks".into())
                .w(px(e::PICK_W))
                .py(px(4.))
                .rounded(px(size::RADIUS))
                .bg(t.raised)
                .border_1()
                .border_color(t.divider)
                .shadow(vec![gpui::BoxShadow {
                    color: t.shadow(),
                    offset: gpui::point(px(0.), px(6.)),
                    blur_radius: px(18.),
                    spread_radius: px(0.),
                    inset: false,
                }])
                .font_family(FAMILY)
                .text_size(px(size::TEXT));
            for (i, &n) in p.picks.iter().enumerate() {
                let name = &self.names[n];
                list = list.child(
                    div()
                        .id(("pick", i))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(10.))
                        .py(px(5.))
                        .cursor_pointer()
                        .when(i == p.at, |d| d.bg(alpha(t.accent, 0.16)))
                        .hover(|s| s.bg(alpha(t.text, 0.06)))
                        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                        .on_click(cx.listener(move |me, _, _, cx| me.take_pick(i, cx)))
                        .child(div().flex_none().size(px(7.)).rounded_full().bg(name.hue))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(t.text)
                                .child(name.title.clone()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_color(t.dim)
                                .child(name.subject.clone()),
                        ),
                );
            }
            // A note is itself on the frame's stack.
            let order = if self.is_note() { frame::STACK + 1 } else { 1 };
            let place = move |b: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
                let caret = document.read(cx).caret()?;
                // Over the line where the window ends too soon under it.
                let room = window.viewport_size().height - caret.bottom();
                let (corner, at, gap) = match room > px(e::PICKS as f32 * size::CONTROL) {
                    true => (Anchor::TopLeft, caret.bottom_left(), px(4.)),
                    false => (Anchor::BottomLeft, caret.origin, px(-4.)),
                };
                let list = anchored()
                    .anchor(corner)
                    .position(at + gpui::point(px(0.), gap))
                    .snap_to_window_with_margin(px(8.))
                    .child(list);
                let list = deferred(list).with_priority(order);
                let mut list = list.into_any_element();
                list.prepaint_as_root(b.origin, b.size.map(Into::into), window, cx);
                Some(list)
            };
            let paint = |_, list: Option<AnyElement>, window: &mut Window, cx: &mut App| {
                if let Some(mut list) = list {
                    list.paint(window, cx);
                }
            };
            canvas(place, paint).absolute().size_full()
        })
    }

    /// A note's words, on a page of their own.
    fn note(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let document = self.paper.document.clone();
        document.update(cx, |d, cx| d.set_look(reader::look(t, r::BODY), cx));
        pane::scroll("note-words")
            .size_full()
            .track_scroll(&self.paper.scroll)
            .px(px(r::PAD_X))
            .pt(px(e::PAD))
            .font_family(t.ty.reading)
            .child(div().w_full().flex_none().child(document))
            .child(
                reader::foot(&self.paper.document)
                    .flex_1()
                    .min_h(px(r::FOOT)),
            )
            .into_any_element()
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let body = match (self.both(&t, cx), &self.code, &self.reader) {
            (Some(both), ..) => {
                // The words are out of sight; their keys are here.
                if self.is_typing(window, cx) && !self.focus.is_focused(window) {
                    window.focus(&self.focus, cx);
                }
                both
            }
            (None, Some(code), _) => div()
                .size_full()
                .max_w(px(e::MEASURE))
                .px(px(e::PAD))
                .pt(px(e::PAD))
                .child(code.clone())
                .into_any_element(),
            (None, None, Some(reader)) => AnyView::from(reader.clone())
                .cached(StyleRefinement::default().size_full())
                .into_any_element(),
            (None, None, None) => self.note(&t, cx),
        };
        let bar = self.is_note().then(|| self.bar(&t, cx).into_any_element());
        let (trouble, find) = (self.trouble(&t, cx), self.find_band(&t, cx));
        // The page itself leaves room for the buttons of the sheet over it.
        let is_page = self.code.is_none() && !self.is_both_shown();
        let is_under = !self.is_note() && !(is_page && trouble.is_none() && find.is_none());
        div()
            .id("editor")
            .debug_selector(|| "editor".into())
            .when(self.is_both_shown(), |d| d.track_focus(&self.focus))
            .size_full()
            .flex()
            .flex_col()
            .when(self.is_note(), |d| d.bg(t.bg))
            .when(is_under, |d| d.pt(px(chrome::SHEET_BAR + size::CONTROL)))
            .font_family(FAMILY)
            .when(self.picking.is_some(), |d| {
                d.capture_action(cx.listener(|me, _: &field::Up, _, cx| me.pick(Some(-1), cx)))
                    .capture_action(cx.listener(|me, _: &field::Down, _, cx| me.pick(Some(1), cx)))
                    .capture_action(cx.listener(|me, _: &field::Enter, _, cx| me.pick(None, cx)))
                    .capture_action(cx.listener(|me, _: &field::Tab, _, cx| me.pick(None, cx)))
            })
            .on_key_down(cx.listener(Self::key))
            .children(bar)
            .children(trouble)
            .children(find)
            .child(div().flex_1().min_h_0().w_full().child(body))
            .children(self.offered(&t, cx))
    }
}

/// Where `[[` was opened before the caret and not yet closed on its line:
/// the start of what is typed after it.
pub fn link_open(text: &str, caret: usize) -> Option<usize> {
    let caret = caret.min(text.len());
    let line = text[..caret].rfind('\n').map_or(0, |i| i + 1);
    let before = &text[line..caret];
    let open = before.rfind("[[")?;
    let typed = &before[open + 2..];
    (!typed.contains(['[', ']', '|', '#'])).then_some(line + open + 2)
}

/// The pages `[[query` may mean, best first: a name that begins with it,
/// then one with every typed word beginning one of its words, then one
/// that holds it. With nothing typed, the first in `names`' own order.
pub fn complete(query: &str, names: &[Name]) -> Vec<usize> {
    let q = query.trim().to_lowercase();
    let words: Vec<&str> = q.split_whitespace().collect();
    let split = |s: &str| -> Vec<String> {
        s.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect()
    };
    let mut ranked: Vec<(u8, usize, usize)> = names
        .iter()
        .enumerate()
        .filter_map(|(i, n)| {
            if q.is_empty() {
                return Some((0, 0, i));
            }
            let title = n.title.to_lowercase();
            let mut all = vec![n.slug.to_lowercase(), title.clone()];
            all.extend(n.aliases.iter().map(|a| a.to_lowercase()));
            let rank = if all.iter().any(|s| s.starts_with(&q)) {
                0
            } else if words.iter().all(|w| {
                all.iter()
                    .flat_map(|s| split(s))
                    .any(|part| part.starts_with(w))
            }) {
                1
            } else if all.iter().any(|s| s.contains(&q)) {
                2
            } else {
                return None;
            };
            Some((rank, n.title.len(), i))
        })
        .collect();
    ranked.sort();
    ranked.into_iter().take(e::PICKS).map(|r| r.2).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(slug: &str, title: &str) -> Name {
        Name {
            slug: slug.into(),
            title: title.into(),
            aliases: vec![],
            hue: gpui::black(),
            subject: String::new(),
        }
    }

    #[test]
    fn a_link_is_open_until_it_closes_on_its_line() {
        let text = "See [[sky ma";
        assert_eq!(link_open(text, text.len()), Some(6));
        assert_eq!(link_open("See [[sky]] and", 15), None);
        assert_eq!(link_open("[[a|label", 9), None);
        assert_eq!(link_open("[[a\nb", 5), None);
        assert_eq!(link_open("plain", 5), None);
    }

    #[test]
    fn pages_are_offered_by_how_well_their_names_begin() {
        let names = vec![
            name("garden-notes", "Notes from the garden"),
            name("sky-map", "The map of the sky"),
            name("skylark", "Skylark"),
            name("mapping", "Mapping rivers"),
        ];
        // The name begins with it, then every word begins a word.
        assert_eq!(complete("sky", &names), [2, 1]);
        assert_eq!(complete("map sk", &names), [1]);
        assert_eq!(complete("map", &names), [3, 1]);
        assert_eq!(complete("arden", &names), [0]);
        assert_eq!(complete("", &names), [0, 1, 2, 3]);
        assert!(complete("nothing", &names).is_empty());
    }
}
