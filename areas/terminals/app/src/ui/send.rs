//! Send to Session, the one way to send a reference (CHROTE's `SendDrawer`): in the
//! window's panel, beside whatever page asked for it, which makes room for
//! it, so it never covers a session. Opened from a session (its window's Send, Peek's, its menu's,
//! Ctrl+Shift+Enter in its terminal) it is aimed at that session, listed with the
//! others; the line naming it goes only to another session picked instead.
//! Another page opens it through [`Terminals::open_send_with`] with a reference to
//! what it was showing, aimed at the session the ask names; an ask naming
//! none is aimed at the focused window's session. A named session that is
//! no longer listed leaves Send with no target, asking for one, never
//! falling back to the focused session. The reference is shown, not
//! edited, and the message under it is the user's. It sends to one session or
//! several, added on the To line as in a mail: a few letters and Enter (or a
//! click) in the shared finder ([`ahjo_app_kit::widgets::finder`]), whose list
//! shows only while that line has the keyboard. Each stands there as a chip;
//! Backspace with nothing typed takes the last one off, and Enter or Tab goes
//! on to the message, as Escape does. A message goes only to the chips that
//! are seen: words left on the line that add nobody stay there, said to be
//! nobody, and Send stops at them. The message has all the room the line and
//! the buttons leave; what goes with it scrolls over it, so that all three
//! stay in view. Enter in the message sends
//! (paste and submit), Shift+Enter breaks the line, Ctrl+Enter or Paste
//! only pastes. Files dropped on the panel (from the computer, or from
//! Files) or attached land on each target's node and their paths follow
//! the message; a file already on that node goes as its own path. A send
//! longer than Settings' "Send as a file above" reaches the session as a
//! file its node writes, with a line naming it pasted (the terminals
//! area). "New
//! agent…" launches one and pastes the message into it without
//! submitting, once the node finds it ready for a paste; its chip taken off
//! before its session is there, it starts without the message and the
//! sessions chosen before are back.
//!
//! A paste into a session's terminal (Ctrl+V or a middle click) of more
//! than five lines, or of files or a picture, and files dropped on its
//! window or on Peek, are a message for that session: Send opens for it
//! with them in (`send_paste`, `send_dropped`). A shorter paste goes into
//! the program itself, as Shift+Insert pastes anything.
//!
//! It never traps the keyboard: a click on a terminal gives that terminal
//! every key, Escape included, while Send stays open with its draft, and a
//! click back in it goes on with it. Each session has a draft of its own,
//! the message and files written while Send was open for it: opened for
//! another, Send shows that one's (empty if none), and the first comes back
//! when it is opened for the first again. Sessions marked besides the one it
//! was opened for share that draft, not their own. Put away, each draft
//! stays until a send of it arrives.
//!
//! A send that arrived everywhere closes the panel, and the word that it
//! arrived offers Peek where it went to one session. What came into it since
//! it was sent keeps the panel open, with that alone; where one failed the
//! panel stays, keeps only the sessions it did not reach and says why for
//! each. Where the reason is a rule rather than a failure (a shell would
//! run the line naming a session; an outcome unknown might have arrived),
//! the user can send anyway, by the button beside the line or Alt+Enter
//! from anywhere in the panel. The rules are `store::send`'s.

use super::launcher::SEND;
use super::page::Terminals;
use super::surface;
use crate::http;
use crate::store::send;
use crate::store::sessions::{self, Key};
use crate::store::workspace::LinkState;
use crate::theme::{alpha, size, theme};
use ahjo_app_kit::drag::NodeFile;
use ahjo_app_kit::widgets::field;
use ahjo_app_kit::widgets::finder::{self, Choice, FinderEvent, Lead};
use ahjo_app_kit::widgets::kit::{self, Kind};
use ahjo_app_kit::widgets::pane;
use ahjo_core::NodeId;
use ahjo_terminals_contract::Outcome;
use gpui::{
    AnyElement, AsyncApp, ClickEvent, Context, ExternalPaths, FontWeight, KeyDownEvent,
    MouseButton, SharedString, WeakEntity, Window, div, prelude::*, px,
};
use std::path::PathBuf;

/// Where attachments land: a node, and the user there.
type Landing = (String, String);

/// The finder's row for a new agent, and its chips.
const NEW_AGENT: &str = "new-agent";
const AGENTS: &str = "agents";
const SHELLS: &str = "shells";
const WAITING: &str = "waiting";

/// The panel's state besides its fields: what it hands over and how the
/// last send went.
#[derive(Default)]
pub struct Draft {
    /// The session Send was opened for (none when it was opened for none),
    /// whose draft the message and files are; marking other sessions to
    /// send the same message to does not move it.
    pub draft_for: Option<Key>,
    /// The one line naming the object handed over.
    pub reference: Option<String>,
    /// The session Send was opened from: it is aimed at it, and the line
    /// naming it goes only to other sessions picked instead.
    pub source: Option<Key>,
    /// The reference is the line naming a session (`send::session_reference`).
    pub names_a_session: bool,
    /// The session that printed the diagram the reference is, if known.
    pub printed_by: Option<Key>,
    /// Files from this computer, written on the target's node on send.
    pub files: Vec<Attachment>,
    /// Why the last send did not simply arrive, shown above the actions.
    pub said: Option<String>,
    /// Where the last send did not arrive, by session, and why.
    pub missed: Vec<(Key, String)>,
    /// Where the last send of several arrived.
    pub reached: Vec<Key>,
    /// What the send under way carries, to whom.
    pub carried: Option<Carried>,
    /// The last send was stopped by words on the To line that add nobody.
    pub is_strayed: bool,
    /// A send's outcome is unknown: no sending again from here until the
    /// user says to.
    pub stuck: bool,
    /// The user chose to send the line naming a session to a shell
    /// too.
    pub anyway: bool,
    /// The picker's "New agent…" row is chosen: it alone is on the To line,
    /// until taken off or its session is there, and the sessions chosen
    /// before wait for that.
    pub new_agent: bool,
    /// Explicitly chosen pane; absent means the target tile's pane.
    pub pane: Option<u32>,
    /// The panel's launch, by node and request, awaiting its session.
    pub launch: Option<(String, u32)>,
    /// The panel's launched session (node, id), awaiting its first pane.
    pub waiting: Option<(String, String)>,
    /// The sends in flight, by request, each with its session, whether it
    /// was a launch's paste, and whether it presses Enter.
    pub sending: Vec<(u32, Key, bool, bool)>,
    /// Files being written on the target's node.
    pub uploading: bool,
    /// The focused window's grid as the panel opened, for its launch.
    pub launch_grid: Option<super::page::Grid>,
}

/// What a send carries, as it was when the user sent it: what is written,
/// attached or added to the To line after that is not of it.
pub struct Carried {
    targets: Vec<Key>,
    message: String,
    files: Vec<Attachment>,
}

/// What an agent handed over that the user has not seen yet.
pub struct Handed {
    reference: String,
    target: Option<Key>,
}

/// What agents handed over, each until Send has shown it, the first first:
/// one never takes another's place, nor that of what the user writes.
#[derive(Default)]
pub struct Waits {
    all: Vec<Handed>,
    /// Send shows the first when it is next drawn.
    is_due: bool,
}

/// A session's draft while Send is open for another: what was written
/// and attached for it, and the words on its To line that added nobody.
#[derive(Default)]
pub struct Kept {
    pub message: String,
    pub line: String,
    pub files: Vec<Attachment>,
}

/// A local file, a clipboard image kept in memory until sent, or a file
/// on a node (dragged from Files), by its path there.
#[derive(Clone, Debug, PartialEq)]
pub enum Attachment {
    File(PathBuf),
    Image { name: String, bytes: Vec<u8> },
    OnNode(NodeFile),
}

impl Terminals {
    /// Opens Send from session `session` (a window's Send, Peek's, its
    /// menu's, Ctrl+Shift+Enter in its terminal), aimed at it. The line naming it
    /// goes along only to another session picked instead.
    pub fn open_send(&mut self, session: Key, window: &mut Window, cx: &mut Context<Self>) {
        let reference = Some(self.session_reference(&session));
        self.open_send_from(
            reference,
            Some(session.clone()),
            Some(session),
            true,
            window,
            cx,
        );
    }

    /// The line naming session `key` in a message: its name and where it
    /// runs.
    fn session_reference(&self, key: &Key) -> String {
        let named = self.where_is(&key.node);
        send::session_reference(
            &key.name,
            named
                .as_ref()
                .map(|p| (p.device.as_str(), p.environment.as_str())),
            &key.node,
        )
    }

    /// The sessions Send can go to, recent targets first, as the finder
    /// offers them.
    fn send_choices(&self) -> Vec<Choice> {
        let focused = self.focused_key();
        sessions::targets(&self.fleet.all, &self.settings.recent_targets)
            .into_iter()
            .map(|s| {
                let key = Key::of(s);
                let program = match sessions::running(s) {
                    sessions::Running::Harness(h) => Some(h),
                    sessions::Running::Command(c) => Some(c),
                    sessions::Running::Nothing => None,
                };
                let mut kinds = vec![];
                if sessions::is_agent(s) {
                    kinds.push(AGENTS);
                }
                if sessions::running(s) == sessions::Running::Nothing {
                    kinds.push(SHELLS);
                }
                if sessions::waiting(s).is_some() {
                    kinds.push(WAITING);
                }
                let device = self.node_called(&s.node).unwrap_or_default();
                let said = match focused.as_ref() == Some(&key) {
                    true => Some("focused window"),
                    false => program,
                };
                let detail = self.told_apart(&key).into_iter();
                let detail = detail.chain(said.map(str::to_string)).collect::<Vec<_>>();
                Choice {
                    id: key.text().into(),
                    label: s.name.clone(),
                    also: vec![
                        program.unwrap_or("").to_string(),
                        sessions::folder(s).to_string(),
                        device,
                    ],
                    detail: (!detail.is_empty()).then(|| detail.join(" · ")),
                    lead: match (sessions::waiting(s), &s.user) {
                        (Some(_), _) => Lead::Waiting,
                        (None, Some(u)) => Lead::User(u.clone()),
                        (None, None) => Lead::None,
                    },
                    kinds,
                }
            })
            .collect()
    }

    /// What tells session `k` from the others with its name: the node it is
    /// on, its user where they share that. None where its name is its own.
    fn told_apart(&self, k: &Key) -> Option<String> {
        let all = self.fleet.all.iter().map(Key::of);
        let same: Vec<Key> = all.filter(|o| o.name == k.name && o != k).collect();
        let node = || {
            let called = self
                .node_called(&k.node)
                .filter(|called| !called.is_empty());
            called.unwrap_or_else(|| k.node.clone())
        };
        let node = same.iter().any(|o| o.node != k.node).then(node);
        let is_user = !k.user.is_empty() && same.iter().any(|o| o.node == k.node);
        let words: Vec<String> = node
            .into_iter()
            .chain(is_user.then(|| k.user.clone()))
            .collect();
        (!words.is_empty()).then(|| words.join(", "))
    }

    /// Session `k` in a sentence: its name, and which of those it is.
    pub fn send_named(&self, k: &Key) -> String {
        match self.told_apart(k) {
            Some(which) => format!("{} ({which})", k.name),
            None => k.name.clone(),
        }
    }

    /// Node `node` does not answer now.
    fn is_node_away(&self, node: &str) -> bool {
        !(self.fleet.get(node)).is_some_and(|c| c.state == LinkState::Open)
    }

    /// The session a finder row names.
    fn send_key(&self, id: &str) -> Option<Key> {
        self.fleet.all.iter().map(Key::of).find(|k| k.text() == id)
    }

    /// Opens Send to Session with `reference`, the line naming what the
    /// user was looking at, aimed at `target`. The message and files the
    /// user left in it stay until a send of them arrives.
    pub fn open_send_with(
        &mut self,
        reference: Option<String>,
        target: Option<Key>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_send_from(reference, target, None, false, window, cx);
    }

    fn busy(&self) -> bool {
        !self.send.sending.is_empty() || self.send.uploading || self.send.waiting.is_some()
    }

    /// A message is under way, or waits for the agent being launched for it.
    fn is_on_its_way(&self) -> bool {
        self.busy() || self.send.launch.is_some()
    }

    /// While a message is on its way Send takes up no other, and says so:
    /// what it shows is that one. The keyboard is in the panel but in no
    /// field, so what the user writes for the other joins neither that
    /// message nor a terminal.
    fn refuses_another(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.is_on_its_way() {
            return false;
        }
        self.send_waits.is_due = false;
        self.show_in_panel(surface::SEND, window, cx);
        window.focus(&self.send_area, cx);
        self.report(
            "Send is still sending; hand it this again once it has.",
            true,
            None,
        );
        true
    }

    fn open_send_from(
        &mut self,
        reference: Option<String>,
        target: Option<Key>,
        source: Option<Key>,
        names_a_session: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Opened with nothing new to hand over, Send shows what an agent
        // handed over for the same session.
        let is_bare = reference.is_none() || names_a_session;
        // Opened again for the one session it stands at, it has nothing to
        // change: what is written there goes to that session next.
        let is_there = target.is_some()
            && self.send.draft_for == target
            && !self.send.new_agent
            && self.send_targets.iter().eq(&target);
        if self.is_on_its_way() && is_bare && is_there {
            self.send_waits.is_due = false;
            self.show_in_panel(surface::SEND, window, cx);
            return;
        }
        if self.refuses_another(window, cx) {
            return;
        }
        let mut waits = self.send_waits.all.iter();
        match waits.position(|w| is_bare && w.target == target) {
            Some(at) => self.take_waiting(at, cx),
            None => self.new_draft(reference, target, source, names_a_session, cx),
        }
        self.send_waits.is_due = false;
        self.show_in_panel(surface::SEND, window, cx);
    }

    /// Send with what an agent hands over. It waits until the user has seen
    /// it: for the hidden panel to be opened, and for what Send shows now to
    /// be sent or closed. The keyboard stays where the user types.
    pub(super) fn offer_send(
        &mut self,
        reference: String,
        target: Option<Key>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.send_waits.all.push(Handed { reference, target });
        if !self.in_panel(surface::SEND, cx)
            && self.offer_waiting(cx)
            && window.focused(cx).is_none()
        {
            self.show_waiting(cx);
            self.send_resume(window, cx);
        }
        cx.notify();
    }

    /// Puts the first of what waits in the panel. Whether it shows now.
    fn offer_waiting(&mut self, cx: &mut Context<Self>) -> bool {
        self.send_waits.is_due = true;
        let panel = self.panel_of(surface::SEND, cx);
        self.host.offer_panel(panel, cx)
    }

    /// Send left the panel, sent or closed: the next that waits is offered.
    pub(super) fn send_left(&mut self, cx: &mut Context<Self>) {
        let stands = self.in_panel(surface::SEND, cx) || self.host.panel_waits(surface::SEND, cx);
        if !stands && !self.send_waits.all.is_empty() {
            self.offer_waiting(cx);
            cx.notify();
        }
    }

    /// Send is drawn: the user sees the first of what waits, if it is due.
    fn show_waiting(&mut self, cx: &mut Context<Self>) {
        if self.send_waits.is_due && !self.is_on_its_way() && !self.send_waits.all.is_empty() {
            self.take_waiting(0, cx);
            self.send_waits.is_due = false;
        }
    }

    /// Makes the one at `at` of what waits what Send shows.
    fn take_waiting(&mut self, at: usize, cx: &mut Context<Self>) {
        if self.is_on_its_way() {
            return;
        }
        let Handed { reference, target } = self.send_waits.all.remove(at);
        let target = target.filter(|k| self.fleet.session(k).is_some());
        self.new_draft(Some(reference), target, None, false, cx);
    }

    /// Makes what Send shows anew. While the last one is still on its way,
    /// its draft stays until it lands.
    fn new_draft(
        &mut self,
        reference: Option<String>,
        target: Option<Key>,
        source: Option<Key>,
        names_a_session: bool,
        cx: &mut Context<Self>,
    ) {
        if self.is_on_its_way() {
            return;
        }
        // Each session has its own draft, kept, put away with Escape or
        // not, until a send of it arrives (`settle`): opened for another,
        // the one shown is kept and that session's own comes back.
        let files = self.swap_draft(target.as_ref(), cx);
        self.stop_handover(cx);
        let printed = reference
            .as_ref()
            .is_some_and(|r| r.starts_with(super::diagram::BLOCK));
        let launch_grid = self.launch_grids.borrow()[self.settings.workspace.focus];
        self.send = Draft {
            draft_for: target.clone(),
            reference,
            source,
            names_a_session,
            printed_by: self.diagram_of.clone().filter(|_| printed),
            files,
            launch_grid,
            ..Default::default()
        };
        self.send_targets = target.into_iter().collect();
    }

    /// Keeps the draft shown for the session it was written for and puts
    /// `target`'s own in the message (empty if it has none); answers its
    /// files. Opened for the same session again, the message is left as
    /// it is, caret and all.
    fn swap_draft(&mut self, target: Option<&Key>, cx: &mut Context<Self>) -> Vec<Attachment> {
        let files = std::mem::take(&mut self.send.files);
        let line = self.send_finder.read(cx).words().to_string();
        if self.send.draft_for.as_ref() == target {
            self.send_finder.update(cx, |f, cx| f.put(line, cx));
            return files;
        }
        let message = self.send_message.read(cx).text.clone();
        let shown = self.send.draft_for.take();
        if message.is_empty() && files.is_empty() && line.is_empty() {
            self.send_drafts.remove(&shown);
        } else {
            let kept = Kept {
                message,
                line,
                files,
            };
            self.send_drafts.insert(shown, kept);
        }
        let kept = self
            .send_drafts
            .remove(&target.cloned())
            .unwrap_or_default();
        self.send_message
            .update(cx, |f, cx| f.set(&kept.message, false, cx));
        (self.send_finder).update(cx, |f, cx| f.put(kept.line, cx));
        kept.files
    }

    /// The user came back to the panel: the keyboard goes to the
    /// message, or to the sessions while none is picked.
    pub(super) fn send_resume(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.in_panel(surface::SEND, cx) {
            return;
        }
        if self.send_targets.is_empty() && !self.send.new_agent {
            self.send_to_line(window, cx);
        } else {
            field::focus(&self.send_message, window, cx);
        }
    }

    /// The keyboard goes to the To line, its end in view.
    pub(super) fn send_to_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        finder::focus(&self.send_finder, window, cx);
        self.send_to_scroll.scroll_to_bottom();
        cx.notify();
    }

    /// Send's launcher is done and goes: the keyboard stays on the To line,
    /// or in no field (`refuses_another`), or is in the message.
    pub(super) fn send_keep_keyboard(&self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_adding(window, cx) && !self.send_area.is_focused(window) {
            field::focus(&self.send_message, window, cx);
        }
    }

    /// The To line has the keyboard.
    fn is_adding(&self, window: &Window, cx: &gpui::App) -> bool {
        self.send_finder.read(cx).query.read(cx).is_focused(window)
    }

    /// The keyboard left the To line: a session's whole name there adds it,
    /// other words stay, in view, adding nobody. With none left the first of
    /// those added shows again.
    /// Another window in front is no leaving.
    pub(super) fn send_line_left(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.is_adding(window, cx) {
            return;
        }
        let words = self.stray_words(cx).unwrap_or_default();
        if words.is_empty() {
            self.send_to_scroll.set_offset(gpui::Point::default());
        } else {
            self.send_to_scroll.scroll_to_bottom();
        }
        self.send_finder.update(cx, |f, cx| f.put(words, cx));
        cx.notify();
    }

    /// The words on the To line that add nobody. The whole name of one
    /// session, and of no other, adds it first; beside a new agent it would
    /// take its place, so there it stays words.
    fn stray_words(&mut self, cx: &mut Context<Self>) -> Option<String> {
        let words = self.send_finder.read(cx).words().to_string();
        if words.is_empty() {
            return None;
        }
        if !self.send.new_agent {
            let mut named = self.fleet.all.iter().filter(|s| s.name == words);
            if let (Some(one), None) = (named.next(), named.next()) {
                let key = Key::of(one);
                self.send_add(vec![key], cx);
                return None;
            }
        }
        Some(words)
    }

    /// Adds `keys` to the sessions Send goes to, in the place of a new agent.
    fn send_add(&mut self, keys: Vec<Key>, cx: &mut Context<Self>) {
        self.send_changed();
        self.send.new_agent = false;
        self.stop_handover(cx);
        for key in keys {
            if !self.send_targets.contains(&key) {
                self.send_targets.push(key);
            }
        }
        self.send.pane = None;
        self.send_finder.update(cx, |f, cx| f.clear(cx));
        self.send_to_scroll.scroll_to_bottom();
    }

    /// Whom it goes to is another choice now: how the last send went is over,
    /// but for an unknown outcome, while that session is on the line.
    fn send_changed(&mut self) {
        self.send.said = None;
        if !self.send.stuck {
            self.send.missed.clear();
        }
        self.send.is_strayed = false;
    }

    /// The new agent being launched does not get the message any more.
    fn stop_handover(&mut self, cx: &mut Context<Self>) {
        let launch = self.send.launch.take().is_some();
        if self.send.waiting.take().is_some() || launch {
            self.launchers[SEND].update(cx, |l, cx| l.done(cx));
            self.send.said = Some("The new agent starts without the message.".into());
        }
    }

    /// What the finder heard: a session taken joins those on the To line,
    /// where the keyboard stays for the next.
    pub(super) fn send_finder_event(
        &mut self,
        ev: &FinderEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            FinderEvent::Leave | FinderEvent::Back => {
                field::focus(&self.send_message, window, cx);
                return;
            }
            FinderEvent::Take(id) if id.as_ref() == NEW_AGENT => {
                self.send_changed();
                self.send.new_agent = true;
                self.send_finder.update(cx, |f, cx| f.clear(cx));
                let l = self.launchers[SEND].clone();
                l.update(cx, |l, cx| l.focus_first(window, cx));
            }
            FinderEvent::Take(id) | FinderEvent::Mark(id) => {
                let Some(key) = self.send_key(id) else {
                    return;
                };
                self.send_add(vec![key], cx);
            }
            FinderEvent::MarkAll(ids) => {
                let keys = ids.iter().filter_map(|id| self.send_key(id)).collect();
                self.send_add(keys, cx);
            }
        }
        cx.notify();
    }

    /// Takes `k` off the sessions Send goes to. With none left the line asks
    /// for one.
    fn send_drop(&mut self, k: &Key, window: &mut Window, cx: &mut Context<Self>) {
        self.send_targets.retain(|t| t != k);
        self.send.missed.retain(|(t, _)| t != k);
        self.send.stuck &= !self.send.missed.is_empty();
        self.send.pane = None;
        if self.send_targets.is_empty() {
            self.send_to_line(window, cx);
        }
        cx.notify();
    }

    /// Takes the new agent off the To line: the sessions chosen before it are
    /// back.
    pub fn send_drop_new_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.send_changed();
        self.send.new_agent = false;
        self.stop_handover(cx);
        if self.is_adding(window, cx) {
            self.send_to_line(window, cx);
        } else {
            self.send_resume(window, cx);
        }
        cx.notify();
    }

    /// Backspace on the To line with nothing typed takes the last one off.
    fn send_backspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = !self.send_finder.read(cx).query.read(cx).text.is_empty();
        if typed || !self.is_adding(window, cx) {
            return;
        }
        if self.send.new_agent {
            self.send_drop_new_agent(window, cx);
        } else if let Some(last) = self.send_targets.last().cloned() {
            self.send_drop(&last, window, cx);
        }
    }

    /// Send (Enter) or Paste only (Ctrl+Enter) to the chosen targets.
    pub fn send_now(&mut self, enter: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || self.send.stuck || self.send.launch.is_some() {
            return;
        }
        // Words meant for a session never pass for one it went to.
        self.send.is_strayed = self.stray_words(cx).is_some();
        if self.send.is_strayed {
            self.send.said = None;
            cx.notify();
            return;
        }
        if self.send.new_agent {
            self.send.said =
                Some("Launch the new agent first; the message is pasted into it.".into());
            cx.notify();
            return;
        }
        if self.draft_text(cx).trim().is_empty() && self.send.files.is_empty() {
            return;
        }
        if self.send_targets.is_empty() {
            self.send_to_line(window, cx);
            return;
        }
        // The session Send came from is not told its own name: with no
        // message or file, there is nothing for it.
        if !self.send_targets.iter().any(|k| self.has_words_for(k, cx)) {
            return;
        }
        self.deliver(self.send_targets.clone(), enter, false, cx);
    }

    /// Target `k` gets something: a message, a file or the reference.
    fn has_words_for(&self, k: &Key, cx: &Context<Self>) -> bool {
        let typed = &self.send_message.read(cx).text;
        !self.send.files.is_empty()
            || !send::message(self.reference_to(k), typed, &[])
                .trim()
                .is_empty()
    }

    fn draft_text(&self, cx: &Context<Self>) -> String {
        let typed = self.send_message.read(cx).text.clone();
        let reference = self.send.reference.as_deref();
        send::message(reference, &typed, &[])
    }

    /// The reference as target `k` gets it (`send::reference_for`); the
    /// session Send was opened from is not told its own name.
    fn reference_to(&self, k: &Key) -> Option<&str> {
        if self.send.source.as_ref() == Some(k) {
            return None;
        }
        send::reference_for(
            self.send.reference.as_deref(),
            self.send.names_a_session,
            self.fleet.session(k),
            self.send.anyway,
        )
    }

    /// Writes the attachments on each target's node, once a node, then
    /// pastes the message into each.
    fn deliver(&mut self, targets: Vec<Key>, enter: bool, launched: bool, cx: &mut Context<Self>) {
        self.send.said = None;
        self.send.missed.clear();
        self.send.reached.clear();
        let files = self.send.files.clone();
        self.send.carried = Some(Carried {
            targets: targets.clone(),
            message: self.send_message.read(cx).text.clone(),
            files: files.clone(),
        });
        if files.is_empty() {
            for k in targets {
                self.paste(k, enter, launched, vec![], cx);
            }
            self.settle(enter, cx);
            return;
        }
        self.send.uploading = true;
        cx.spawn(async move |this, cx| {
            // Each node and user written to once: where, and the paths
            // there or why not.
            let mut written: Vec<(Landing, Result<Vec<String>, String>)> = vec![];
            for k in &targets {
                let at = (k.node.clone(), k.user.clone());
                if written.iter().any(|(w, _)| *w == at) {
                    continue;
                }
                let node = NodeId(k.node.clone());
                let paths = write_drops(&this, &node, &k.user, &files, cx).await;
                written.push((at, paths));
            }
            let _ = this.update(cx, |s, cx| {
                s.send.uploading = false;
                // Taken off the To line meanwhile, a session gets nothing.
                let still = |k: &Key| !s.send.new_agent && s.send_targets.contains(k);
                let carried = s.send.carried.as_ref();
                let targets: Vec<Key> = (carried.into_iter())
                    .flat_map(|c| &c.targets)
                    .filter(|k| still(k))
                    .cloned()
                    .collect();
                for k in targets {
                    let at = (k.node.clone(), k.user.clone());
                    match written.iter().find(|(w, _)| *w == at).map(|(_, p)| p) {
                        Some(Ok(paths)) => s.paste(k, enter, launched, paths.clone(), cx),
                        Some(Err(why)) => s.send.missed.push((k, why.clone())),
                        None => {}
                    }
                }
                s.settle(enter, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Pastes the message into `k`'s pane, or notes why it could not be.
    fn paste(
        &mut self,
        k: Key,
        enter: bool,
        launched: bool,
        files: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let typed = (self.send.carried.as_ref()).map_or_else(String::new, |c| c.message.clone());
        let name = self.send_named(&k);
        if self.is_node_away(&k.node) {
            let node = self
                .node_called(&k.node)
                .filter(|called| !called.is_empty());
            let node = node.unwrap_or_else(|| k.node.clone());
            let why = format!("Not sent to {name}: {node} is away.");
            self.send.missed.push((k, why));
            return;
        }
        let Some(s) = self.fleet.session(&k) else {
            let why = format!("{name} is not running.");
            self.send.missed.push((k, why));
            return;
        };
        let Some(pane) = self.send_pane(&k) else {
            let why = format!("{name} has no pane to paste into.");
            self.send.missed.push((k, why));
            return;
        };
        if !s.panes.iter().any(|p| p.id == pane) {
            let why = format!("The selected pane of {name} is gone; choose another.");
            self.send.missed.push((k, why));
            return;
        }
        // A launched agent may not report its program yet; it is an agent.
        let reference = match launched {
            true => self.send.reference.as_deref(),
            false => self.reference_to(&k),
        };
        let text = send::message(reference, &typed, &files);
        if text.trim().is_empty() {
            // Nothing for it (`has_words_for`): only the others are sent to.
            return;
        }
        // A launched agent may still be starting: the node waits until it
        // is ready for the paste (#242).
        let above = self.settings.send_file_above();
        match (self.fleet).paste_to(&k.node, pane, &text, enter, launched, above) {
            Ok(id) => {
                self.answered(&k, cx);
                self.send.sending.push((id, k, launched, enter));
            }
            Err(why) => {
                let why = format!("Not sent to {name}: {why}");
                self.send.missed.push((k, why));
            }
        }
        cx.notify();
    }

    /// Nothing is in flight any more: everywhere reached closes the
    /// panel; otherwise it stays with the sessions not reached and why.
    fn settle(&mut self, enter: bool, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let reached = std::mem::take(&mut self.send.reached);
        for k in &reached {
            sessions::remember(&mut self.settings.recent_targets, &k.text(), 5);
        }
        let names: Vec<String> = reached.iter().map(|k| self.send_named(k)).collect();
        if self.send.missed.is_empty() {
            if reached.is_empty() {
                self.send.carried = None;
                return;
            }
            self.arrived(&reached, send::arrived_all(&names, enter), cx);
        } else {
            // Only those not reached stay to be sent again, and those added
            // since.
            let carried = self.send.carried.take();
            let missed = &self.send.missed;
            self.send_targets.retain(|t| {
                let is_new = !carried.as_ref().is_some_and(|c| c.targets.contains(t));
                is_new || missed.iter().any(|(k, _)| k == t)
            });
            if !names.is_empty() {
                self.send.said = Some(format!("Arrived in {}.", send::names(&names)));
            }
            let why: Vec<String> = self.send.missed.iter().map(|(_, w)| w.clone()).collect();
            self.report(&why.join(" "), true, None);
            self.save(cx);
        }
        cx.notify();
    }

    /// It arrived everywhere it was sent, as `said` says: what was sent goes,
    /// and Send closes, unless something came into it since.
    fn arrived(&mut self, reached: &[Key], said: String, cx: &mut Context<Self>) {
        // Sent to one session, the word it arrived offers a look at it.
        let peek = match reached {
            [one] => Some(self.peek_offer(one.clone())),
            _ => None,
        };
        if let Some(sent) = self.send.carried.take() {
            let is_new = |k: &Key| !sent.targets.contains(k);
            let is_added = self.send.new_agent || self.send_targets.iter().any(is_new);
            if is_added {
                // Those added since have yet to get the message.
                self.send_targets.retain(is_new);
            } else {
                self.send.files.retain(|f| !sent.files.contains(f));
                let now = self.send_message.read(cx).text.clone();
                let rest = send::unsent(&sent.message, &now);
                if rest != now {
                    (self.send_message).update(cx, |f, cx| f.set(rest, false, cx));
                }
            }
            let is_written = !self.send_message.read(cx).text.trim().is_empty();
            let is_typed = !self.send_finder.read(cx).words().is_empty();
            if is_added || is_written || is_typed || !self.send.files.is_empty() {
                if !is_added {
                    self.send.reference = None;
                }
                self.send.said = Some(format!("{said}."));
            } else {
                self.host.close_panel(surface::SEND, cx);
            }
        }
        self.report(&said, false, peek);
        self.save(cx);
        cx.notify();
    }

    /// Session `old` is called `new` now, wherever Send has it.
    pub(super) fn send_renamed(&mut self, old: &Key, new: &Key) {
        let send = &mut self.send;
        let carried = send.carried.iter_mut().flat_map(|c| &mut c.targets);
        let sending = send.sending.iter_mut().map(|(_, k, ..)| k);
        let missed = send.missed.iter_mut().map(|(k, _)| k);
        let of_send = carried.chain(sending).chain(missed);
        for k in of_send
            .chain(&mut send.reached)
            .chain(&mut self.send_targets)
        {
            if k == old {
                *k = new.clone();
            }
        }
    }

    /// The chosen pane, otherwise the pane shown by the target's tile,
    /// otherwise the target's first pane. A pane is chosen only while
    /// Send goes to one session.
    fn send_pane(&self, key: &Key) -> Option<u32> {
        let session = self.fleet.session(key)?;
        self.send
            .pane
            .filter(|_| self.send_targets.len() == 1)
            .or_else(|| {
                let ws = &self.settings.workspace;
                ws.shown(ws.focus)
                    .filter(|binding| &binding.key == key)
                    .or_else(|| {
                        ws.windows()
                            .iter()
                            .filter_map(|w| w.shown())
                            .find(|binding| &binding.key == key)
                    })
                    .and_then(|binding| binding.pane)
                    .filter(|id| session.panes.iter().any(|pane| pane.id == *id))
                    .or_else(|| session.panes.first().map(|pane| pane.id))
            })
    }

    /// The node said what became of a send.
    pub(super) fn send_delivered(&mut self, id: u32, outcome: Outcome, cx: &mut Context<Self>) {
        let Some(at) = self.send.sending.iter().position(|(i, ..)| *i == id) else {
            return;
        };
        let (_, k, launched, enter) = self.send.sending.remove(at);
        let asks = self.fleet.session(&k).and_then(sessions::waiting);
        let name = self.send_named(&k);
        match send::said(outcome, &name, enter, asks) {
            None if launched => {
                let said = send::arrived(&name, launched, enter);
                self.arrived(&[k], said, cx);
                return;
            }
            None => self.send.reached.push(k),
            Some(why) => {
                self.send.stuck |= outcome == Outcome::Unknown;
                self.send.missed.push((k, why));
            }
        }
        self.settle(enter, cx);
        cx.notify();
    }

    /// The panel's launcher asked `node` for a session (request `id`).
    pub fn send_launching(&mut self, node: &str, id: u32) {
        self.send_changed();
        self.send.launch = Some((node.to_string(), id));
    }

    /// A launch answered: the panel's own pastes its message, unsubmitted.
    pub(super) fn send_launched(
        &mut self,
        node: &str,
        id: u32,
        session: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        match send::landed(self.send.launch.as_ref(), node, id, session) {
            send::Landed::NotOurs => return,
            send::Landed::Failed => {}
            send::Landed::Wait(sid) => {
                // Its chip stands until its session does, in its place.
                self.send.waiting = Some((node.to_string(), sid));
                self.send_waited(cx);
            }
        }
        self.send.launch = None;
        self.launchers[SEND].update(cx, |l, cx| l.done(cx));
        cx.notify();
    }

    /// The fleet changed: a launched session awaiting its message gets it
    /// once it is listed with a pane.
    pub(super) fn send_waited(&mut self, cx: &mut Context<Self>) {
        let Some((node, sid)) = &self.send.waiting else {
            return;
        };
        let Some((key, enter)) = send::launch_paste(&self.fleet.all, node, sid) else {
            return;
        };
        self.send.waiting = None;
        self.send.new_agent = false;
        self.send_targets = vec![key.clone()];
        self.send.pane = None;
        self.deliver(vec![key], enter, true, cx);
    }

    /// A paste into a session's terminal (Ctrl+V): Send opens for that
    /// session with the clipboard in it, its text in the message at the
    /// draft's caret and its files or picture attached, ready to send.
    /// Shift+Insert and a middle click still paste into the program.
    pub(super) fn send_paste(&mut self, session: Key, window: &mut Window, cx: &mut Context<Self>) {
        if cx.read_from_clipboard().is_some() && self.send_from(session, window, cx) {
            self.send_message.update(cx, |f, cx| f.paste_clipboard(cx));
        }
    }

    /// Files dropped on a session's window, from this computer: Send
    /// opens for that session with them attached.
    pub(super) fn send_dropped(
        &mut self,
        session: Key,
        paths: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.send_from(session, window, cx) {
            self.send_attach(paths, cx);
        }
    }

    /// A file on a node, dragged from Files onto a session's window.
    pub(super) fn send_dropped_node_file(
        &mut self,
        session: Key,
        file: &NodeFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.send_from(session, window, cx) {
            self.send_attach_node(file, cx);
        }
    }

    /// Opens Send from `session` for what the user hands it there, the
    /// keyboard in the message; handed in Peek, Peek makes way, as its
    /// Send button does, or it would keep the keyboard. Refused, saying so,
    /// while the last send is on its way: what it carries is cleared once
    /// it arrives.
    fn send_from(&mut self, session: Key, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.refuses_another(window, cx) {
            return false;
        }
        if self.peek.as_ref().is_some_and(|p| p.key == session) {
            self.close(surface::PEEK, cx);
        }
        self.open_send(session, window, cx);
        field::focus(&self.send_message, window, cx);
        true
    }

    /// Files from this computer, dropped on the panel or picked.
    fn send_attach(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        for p in paths {
            if p.is_dir() {
                self.send.said = Some(format!("{} is a folder; attach files.", p.display()));
            } else if !self.send.files.contains(&Attachment::File(p.clone())) {
                self.send.files.push(Attachment::File(p.clone()));
            }
        }
        cx.notify();
    }

    /// A file on a node, dragged from Files. An empty node is the first
    /// node's, named here so it compares with each target's.
    fn send_attach_node(&mut self, file: &NodeFile, cx: &mut Context<Self>) {
        let mut file = file.clone();
        if file.node.as_str().is_empty()
            && let Some(here) = self.host.first(cx)
        {
            file.node = here;
        }
        let file = Attachment::OnNode(file);
        if !self.send.files.contains(&file) {
            self.send.files.push(file);
        }
        cx.notify();
    }

    pub(super) fn send_clipboard(&mut self, item: gpui::ClipboardItem, cx: &mut Context<Self>) {
        // File managers may offer an image preview as well as the original file.
        let has_files = item.entries().iter().any(|e| matches!(e, gpui::ClipboardEntry::ExternalPaths(paths) if !paths.paths().is_empty()));
        for entry in item.into_entries() {
            match entry {
                gpui::ClipboardEntry::ExternalPaths(paths) => self.send_attach(paths.paths(), cx),
                gpui::ClipboardEntry::Image(image) if !has_files => {
                    self.send.files.push(Attachment::Image {
                        name: format!("clipboard.{}", image.format.extension()),
                        bytes: image.bytes,
                    });
                }
                gpui::ClipboardEntry::Image(_) | gpui::ClipboardEntry::String(_) => {}
            }
        }
        cx.notify();
    }

    fn pick_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        ahjo_app_kit::widgets::path_picker::pick(
            self.host.clone(),
            "Attach",
            window,
            cx,
            |page, paths, cx| page.send_attach(&paths, cx),
        );
    }

    pub(super) fn render_send(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx).clone();
        self.show_waiting(cx);
        let busy = self.busy();
        self.offer_send_targets(cx);
        let is_adding = self.is_adding(window, cx);
        if self.send_finder.read(cx).words().is_empty() {
            self.send.is_strayed = false;
        }
        // All that goes with the message or is asked about it: in a short
        // panel it scrolls, and the message under it stands.
        let mut above: Vec<AnyElement> = vec![];
        if !self.send.new_agent
            && let [key] = self.send_targets.as_slice()
            && let Some(session) = self.fleet.session(key)
            && (session.panes.len() > 1
                || self
                    .send
                    .pane
                    .is_some_and(|id| !session.panes.iter().any(|p| p.id == id)))
        {
            let selected = self.send_pane(key);
            let mut choices = div().flex().flex_wrap().gap(px(6.));
            for (index, pane) in session.panes.iter().enumerate() {
                let id = pane.id;
                let label = format!("Pane {} · %{}", index + 1, id);
                choices = choices.child(
                    kit::button(
                        &t,
                        ("send-pane", index),
                        label,
                        if selected == Some(id) {
                            Kind::Primary
                        } else {
                            Kind::Quiet
                        },
                    )
                    .debug_selector(move || {
                        if selected == Some(id) {
                            format!("send-pane-selected-{index}")
                        } else {
                            format!("send-pane-{index}")
                        }
                    })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.send.pane = Some(id);
                        s.send.said = None;
                        s.send.missed.clear();
                        cx.notify();
                    })),
                );
            }
            above.push(kit::label(&t, "Pane").into_any_element());
            above.push(choices.into_any_element());
        }
        // Launched, its launcher is done, though the chip stands until its
        // session does.
        if self.send.new_agent && self.send.waiting.is_none() {
            let words = "The new agent gets the message pasted, not sent: press Enter there once it is ready.";
            above.push(kit::note(&t, words, Some(t.dim)).into_any_element());
            let launcher = self.launchers[SEND].clone();
            above.push(div().flex_none().child(launcher).into_any_element());
        }
        above.extend(self.render_send_reference(&t, cx));
        let more = self.send_waits.all.len();
        if more > 0 {
            let words = match more {
                1 => "One more from an agent waits; it shows after this one.".into(),
                n => format!("{n} more from agents wait; the next shows after this one."),
            };
            let note = kit::note(&t, words, Some(t.dim));
            above.push(
                note.debug_selector(|| "send-more".into())
                    .into_any_element(),
            );
        }
        if !self.send.files.is_empty() {
            above.push(self.render_send_files(&t, cx).into_any_element());
        }
        // Why it did not arrive stands by the buttons, in view with them.
        let said = self.render_send_said(&t, cx);
        let said = (!said.is_empty()).then(|| {
            pane::scroll("send-said")
                .flex_initial()
                .min_h(px(size::SEND_SAID_LEAST))
                .max_h(gpui::relative(size::SEND_SAID_SHARE))
                .gap(px(4.))
                .children(said)
        });
        // The message keeps its lines, its caret in view, whatever stands
        // over it; what does shows a row, unless why it did not arrive needs
        // that room.
        let least = match said {
            Some(_) => 0.,
            None => size::SEND_ABOVE_LEAST,
        };
        let has_above = !above.is_empty();
        let above = has_above.then(|| {
            pane::scroll("send-above")
                .debug_selector(|| "send-above".into())
                .flex_shrink(1000.)
                .min_h(px(least))
                .gap(px(8.))
                .children(above)
        });
        let body = div()
            .debug_selector(|| "send-body".into())
            .size_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(above)
            .child(
                div()
                    .debug_selector(|| "send-message".into())
                    .flex_grow(1.)
                    .flex_shrink(1.)
                    // What stands over it is seen whole before it has more.
                    .flex_basis(px(size::SEND_MESSAGE_LEAST))
                    .min_h(px(size::SEND_MESSAGE_LEAST))
                    .flex()
                    .flex_col()
                    .child(self.send_message.clone()),
            );
        // Nothing goes until a target is chosen, and the button says which.
        let aimed: Vec<String> = match self.send.new_agent {
            true => vec![],
            false => (self.send_targets.iter())
                .map(|k| self.send_named(k))
                .collect(),
        };
        let blocked = busy || self.send.stuck || aimed.is_empty();
        let go = if self.send.uploading {
            "Attaching…".to_string()
        } else if busy {
            "Sending…".to_string()
        } else {
            send::go_words(&aimed)
        };
        let acts = div()
            .debug_selector(|| "send-acts".into())
            .flex_none()
            .flex()
            .flex_wrap()
            .justify_end()
            .gap(px(size::SEND_CHIP_GAP))
            .child(
                kit::button(&t, "send-attach", "Attach…", Kind::Quiet)
                    .flex_none()
                    .mr_auto()
                    .tooltip(kit::tip("Or drop or paste files on the panel"))
                    .on_click(
                        cx.listener(|s, _: &ClickEvent, window, cx| s.pick_files(window, cx)),
                    ),
            )
            .child(
                kit::button(&t, "send-paste", "Paste only", Kind::Plain)
                    .flex_none()
                    .tooltip(kit::tip("Ctrl+Enter: paste without pressing Enter"))
                    .when(blocked, |b| b.opacity(0.5))
                    .on_click(
                        cx.listener(|s, _: &ClickEvent, window, cx| s.send_now(false, window, cx)),
                    ),
            )
            .child(
                kit::button(&t, "send-go", go, Kind::Primary)
                    .flex_none()
                    // In a narrow panel a long name loses its end.
                    .max_w_full()
                    .overflow_hidden()
                    .justify_start()
                    .tooltip(kit::tip("Enter; Shift+Enter starts a new line"))
                    .debug_selector(|| "send-go".into())
                    .when(blocked, |b| b.opacity(0.5))
                    .on_click(
                        cx.listener(|s, _: &ClickEvent, window, cx| s.send_now(true, window, cx)),
                    ),
            );
        // Those to add lie over the message while the To line is in use, and
        // never over the line or the buttons.
        let offered = is_adding.then(|| {
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .max_h_full()
                .flex()
                .flex_col()
                .child(
                    kit::panel(&t)
                        .debug_selector(|| "send-offered".into())
                        .occlude()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .p(px(4.))
                        // A press between rows keeps the line in use.
                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                        })
                        .child(self.send_finder.clone()),
                )
        });
        let middle = div()
            .relative()
            .flex_grow(1.)
            .flex_shrink(1.)
            .flex_basis(px(size::SEND_MESSAGE_FIRST))
            .min_h(px(match has_above && !is_adding {
                true => size::SEND_MESSAGE_LEAST + 8. + least,
                false => size::SEND_MESSAGE_LEAST,
            }))
            .flex()
            .flex_col()
            .child(body)
            .children(offered);
        div()
            .id("send")
            .debug_selector(|| "send-drawer".into())
            .size_full()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(12.))
            .bg(t.surface)
            // A click back in Send goes on with the draft, where the click
            // itself gave the keyboard to nothing in it.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, window, cx| {
                    // The To line's own presses stop there: any other is done
                    // with adding.
                    let is_elsewhere =
                        !s.send_area.contains_focused(window, cx) || s.send_area.is_focused(window);
                    if is_elsewhere {
                        s.send_resume(window, cx);
                    } else if s.is_adding(window, cx) {
                        field::focus(&s.send_message, window, cx);
                    }
                    // Send's own focus would take the keyboard from a field.
                    window.prevent_default();
                }),
            )
            .track_focus(&self.send_area)
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, _, cx| s.anyway_key(e, cx)))
            .drag_over::<ExternalPaths>(move |d, _, _, _| d.bg(alpha(t.accent, 0.08)))
            .drag_over::<NodeFile>(move |d, _, _, _| d.bg(alpha(t.accent, 0.08)))
            .on_drop(
                cx.listener(|s, paths: &ExternalPaths, _, cx| s.send_attach(paths.paths(), cx)),
            )
            .on_drop(cx.listener(|s, file: &NodeFile, _, cx| s.send_attach_node(file, cx)))
            .child(self.render_send_to(is_adding, &t, cx))
            .child(middle)
            .children(said)
            .child(acts)
            .into_any_element()
    }

    /// Hands the finder what it lists: the sessions, recent ones first, then
    /// a new agent; those chosen are on the line.
    fn offer_send_targets(&mut self, cx: &mut Context<Self>) {
        let first = Choice {
            id: NEW_AGENT.into(),
            label: "New agent…".into(),
            ..Default::default()
        };
        let choices = self.send_choices();
        let chosen: Vec<SharedString> = match self.send.new_agent {
            true => vec![NEW_AGENT.into()],
            false => self.send_targets.iter().map(|k| k.text().into()).collect(),
        };
        self.send_finder.update(cx, |f, _| {
            f.offer(
                Some(first),
                choices,
                vec![(AGENTS, "Agents"), (SHELLS, "Shells"), (WAITING, "Waiting")],
                chosen,
            )
        });
    }

    /// The line naming what was handed over: shown as it goes. Where a
    /// target is at a shell prompt it is left out for that one, struck
    /// through and saying why, with Send anyway beside it.
    fn render_send_reference(
        &self,
        t: &crate::theme::Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(r) = &self.send.reference else {
            return vec![];
        };
        // Aimed only at the session it names, it goes nowhere: not shown.
        let others = self.send_others().count();
        if others == 0 && !self.send_targets.is_empty() && !self.send.new_agent {
            return vec![];
        }
        let left_out = self.send_left_out();
        let dropped = !left_out.is_empty() && !self.send.anyway && left_out.len() == others;
        let mut out = vec![
            div()
                .id("send-reference")
                .debug_selector(|| "send-reference".into())
                .when(dropped, |d| d.line_through().opacity(0.6))
                .flex_none()
                .px(px(8.))
                .py(px(4.))
                .bg(t.raised)
                .rounded(px(size::RADIUS))
                .border_1()
                .border_color(t.divider)
                .text_size(px(size::SMALL))
                .text_color(t.text2)
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(r.clone())
                .into_any_element(),
        ];
        if left_out.is_empty() {
            return out;
        }
        let who = send::names(&left_out);
        let one = left_out.len() == 1;
        let (words, act, selector) = if self.send.anyway {
            (
                format!("Sent to {who} too, where a shell would run it as a command."),
                "Leave it out",
                "send-leave-out",
            )
        } else {
            (
                format!(
                    "Not sent to {who}: {} at a shell prompt, which would run it as a command.",
                    if one { "it is" } else { "they are" }
                ),
                "Send anyway",
                "send-anyway",
            )
        };
        let whole = words.clone();
        // First, so that the shortest panel shows it.
        out.insert(
            0,
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.))
                // One line, so that it never takes the message's room.
                .child(
                    kit::note(t, words, Some(t.dim))
                        .id("send-left-out")
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .tooltip(kit::tip(whole)),
                )
                .child(
                    kit::button(t, selector, act, Kind::Quiet)
                        .flex_none()
                        .debug_selector(move || selector.into())
                        .tooltip(kit::tip("Alt+Enter, from anywhere in Send"))
                        .on_click(cx.listener(|s, _, _, cx| s.toggle_anyway(cx))),
                )
                // The key where the choice is: Tab goes from the message to
                // the sessions, so the keyboard reaches it by this alone. In
                // a narrow panel it gives way first; the button's tip has it.
                .child(
                    pane::meta(t, "Alt+Enter", None)
                        .flex_shrink(1000.)
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap(),
                )
                .into_any_element(),
        );
        out
    }

    /// The targets the line naming a session is left out for: those at a
    /// shell prompt, which would run it as a command.
    fn send_left_out(&self) -> Vec<String> {
        if self.send.new_agent || self.send.reference.is_none() {
            return vec![];
        }
        let others: Vec<&Key> = self.send_others().collect();
        let targets: Vec<_> = others.iter().map(|k| self.fleet.session(k)).collect();
        let names: Vec<String> = others.iter().map(|k| self.send_named(k)).collect();
        send::left_out(self.send.names_a_session, &targets, &names)
    }

    /// The targets other than the session Send was opened from: those the
    /// reference may go to.
    fn send_others(&self) -> impl Iterator<Item = &Key> {
        (self.send_targets.iter()).filter(|k| self.send.source.as_ref() != Some(*k))
    }

    /// Send anyway, or Leave it out again.
    fn toggle_anyway(&mut self, cx: &mut Context<Self>) {
        self.send.anyway = !self.send.anyway;
        cx.notify();
    }

    /// Alt+Enter anywhere in the panel is the button beside the
    /// reference: Send anyway, or Leave it out.
    fn anyway_key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let alt_only = k.modifiers.alt && !k.modifiers.control && !k.modifiers.shift;
        if alt_only && k.key == "enter" && !self.send_left_out().is_empty() {
            cx.stop_propagation();
            self.toggle_anyway(cx);
        }
    }

    /// How the last send went where it did not simply arrive: each session
    /// not reached and why, and Send again where nobody knows whether it
    /// arrived.
    fn render_send_said(&self, t: &crate::theme::Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = vec![];
        if self.send.is_strayed {
            let words = self.send_finder.read(cx).words();
            let why = format!("Nothing sent: “{words}” on the To line is not added.");
            out.push(
                kit::note(t, why, Some(t.error))
                    .debug_selector(|| "send-strayed".into())
                    .into_any_element(),
            );
        }
        if let Some(why) = &self.send.said {
            out.push(kit::note(t, why.clone(), Some(t.text2)).into_any_element());
        }
        for (k, why) in &self.send.missed {
            let name = k.name.clone();
            out.push(
                kit::note(t, why.clone(), Some(t.error))
                    .debug_selector(move || format!("send-missed-{name}"))
                    .into_any_element(),
            );
        }
        if self.send.stuck {
            out.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().child(kit::note(
                        t,
                        "Look at the session first: sending again may paste it twice.",
                        Some(t.dim),
                    )))
                    .child(
                        kit::button(t, "send-again", "Send again", Kind::Plain)
                            .flex_none()
                            .debug_selector(|| "send-again".into())
                            .on_click(cx.listener(|s, _, window, cx| {
                                s.send.stuck = false;
                                s.send_now(true, window, cx);
                            })),
                    )
                    .into_any_element(),
            );
        }
        out
    }

    /// The To line: whom it goes to, each a chip with a way to take it off,
    /// then the field where more are added. More than a few rows of them
    /// scroll, and give way to the message in a short panel.
    fn render_send_to(
        &self,
        is_adding: bool,
        t: &crate::theme::Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let is_empty = self.send_targets.is_empty() && !self.send.new_agent;
        self.send_finder.read(cx).query.clone().update(cx, |f, _| {
            f.set_placeholder(if is_empty { "Find a session" } else { "Add…" })
        });
        let names: Vec<String> = self.send_targets.iter().map(|k| k.name.clone()).collect();
        let selector = match (self.send.new_agent, is_empty) {
            (true, _) => "send-aimed-new-agent".to_string(),
            (_, true) => "send-aimed-none".to_string(),
            _ => format!("send-aimed-{}", names.join(",")),
        };
        let mut line = div()
            .debug_selector(move || selector)
            .flex_none()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(size::SEND_CHIP_GAP))
            .child(div().text_color(t.text2).child("To"));
        if self.send.new_agent {
            line =
                line.child(send_chip(t, "New agent".into(), None).child(
                    drop_cross(t, "send-drop-new-agent".into(), "Not to a new agent").on_click(
                        cx.listener(|s, _, window, cx| s.send_drop_new_agent(window, cx)),
                    ),
                ));
        }
        let focused = self.focused_key();
        for k in self.send_targets.iter().filter(|_| !self.send.new_agent) {
            // One that ended, or whose node is away, stays until taken off:
            // sending to it says so too.
            let state = if self.is_node_away(&k.node) {
                Some("away")
            } else if self.fleet.session(k).is_none() {
                Some("not running")
            } else {
                (focused.as_ref() == Some(k)).then_some("focused")
            };
            let note = (state.map(str::to_string).into_iter())
                .chain(self.told_apart(k))
                .collect::<Vec<_>>()
                .join(", ");
            let note = (!note.is_empty()).then_some(note);
            let gone = k.clone();
            let id = format!("send-drop-{}", k.text());
            line =
                line.child(send_chip(t, k.name.clone().into(), note).child(
                    drop_cross(t, id, format!("Not to {}", self.send_named(k))).on_click(
                        cx.listener(move |s, _, window, cx| s.send_drop(&gone, window, cx)),
                    ),
                ));
        }
        let query = self.send_finder.read(cx).query.clone();
        // Words left there are plainly nobody it goes to.
        let is_stray = !is_adding && !self.send_finder.read(cx).words().is_empty();
        let room = match is_stray {
            true => size::SEND_STRAY,
            false => size::SEND_ADD,
        };
        let clear = drop_cross(t, "send-drop-words".into(), "Clear these words");
        let clear = clear.on_click(cx.listener(|s, _, _, cx| {
            s.send_finder.update(cx, |f, cx| f.clear(cx));
            cx.notify();
        }));
        let field = div()
            .flex_1()
            .min_w(px(room))
            .flex()
            .items_center()
            .child(div().flex_1().min_w_0().child(query))
            .when(is_stray, |d| {
                let mark = kit::note(t, "not added", Some(t.error)).flex_none();
                let mark = mark.debug_selector(|| "send-stray".into());
                d.child(mark).child(clear)
            });
        let line = line.child(field);
        // In use in a short panel it keeps two rows where it has them: the
        // last one added, and the field.
        let scroll = &self.send_to_scroll;
        let drawn = (scroll.bounds().size.height + scroll.max_offset().y) / px(1.) + 2.;
        let least = match is_adding {
            true => drawn.clamp(size::SEND_TO_ROW, size::SEND_TO_ROWS),
            false => size::SEND_TO_ROW,
        };
        div()
            .id("send-to")
            .debug_selector(|| "send-to".into())
            // Down to its least before the message loses any.
            .flex_shrink(1000.)
            .min_h(px(least))
            .flex()
            .flex_col()
            .cursor(gpui::CursorStyle::IBeam)
            .rounded(px(size::RADIUS))
            .border_1()
            .border_color(if is_adding { t.accent } else { t.divider })
            .bg(t.bg)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, window, cx| {
                    s.send_to_line(window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }),
            )
            .capture_action(
                cx.listener(|s, _: &field::Backspace, window, cx| s.send_backspace(window, cx)),
            )
            // Escape is done with adding; the next one closes Send.
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" && !e.keystroke.modifiers.modified() {
                    cx.stop_propagation();
                    field::focus(&s.send_message, window, cx);
                }
            }))
            .child(
                pane::scroll("send-to-rows")
                    .track_scroll(&self.send_to_scroll)
                    .max_h(px(size::SEND_TO_MOST))
                    .px(px(8.))
                    .py(px(4.))
                    .child(line),
            )
    }

    /// The attached files, each with a way to take it off again.
    fn render_send_files(&self, t: &crate::theme::Theme, cx: &mut Context<Self>) -> gpui::Div {
        let mut list = div().flex().flex_col().gap(px(2.));
        for (i, p) in self.send.files.iter().enumerate() {
            let (name, size) = match p {
                Attachment::File(path) => (
                    path.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    std::fs::metadata(path)
                        .map(|m| send::bytes(m.len()))
                        .unwrap_or_default(),
                ),
                Attachment::Image { name, bytes } => {
                    (name.clone(), send::bytes(bytes.len() as u64))
                }
                // Where it is, for a file copied from another node.
                Attachment::OnNode(file) => (
                    file.name().to_string(),
                    (self.node_called(file.node.as_str())).unwrap_or_default(),
                ),
            };
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(size::SMALL))
                    .child(div().flex_1().min_w_0().overflow_hidden().child(name))
                    .child(div().text_color(t.dim).child(size))
                    .child(
                        kit::button(t, ("send-unattach", i), "Remove", Kind::Quiet).on_click(
                            cx.listener(move |s, _: &ClickEvent, _, cx| {
                                if i < s.send.files.len() {
                                    s.send.files.remove(i);
                                }
                                cx.notify();
                            }),
                        ),
                    ),
            );
        }
        list
    }
}

/// One of those Send goes to, on the To line, with a word about it.
fn send_chip(t: &crate::theme::Theme, name: SharedString, note: Option<String>) -> gpui::Div {
    div()
        .h(px(size::SEND_CHIP))
        .pl(px(8.))
        .flex()
        .items_center()
        .gap(px(2.))
        .max_w_full()
        .min_w_0()
        .cursor_default()
        .rounded_full()
        .bg(t.accent_light())
        .border_1()
        .border_color(t.divider)
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(name),
        )
        .children(note.map(|note| {
            div()
                // In a narrow panel it gives way before the name does.
                .flex_shrink(1000.)
                .min_w_0()
                .truncate()
                .pl(px(4.))
                .text_size(px(size::SMALL))
                .text_color(t.dim)
                .child(note)
        }))
}

/// Takes a chip off. The press leaves the keyboard where it is.
fn drop_cross(
    t: &crate::theme::Theme,
    id: String,
    tip: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    kit::cross(t, id)
        .size(px(20.))
        .tooltip(kit::tip(tip))
        .on_mouse_down(MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
}

/// Writes each file on the target's node, in order: their paths there, or
/// why one could not be. A file already on that node goes as its own path;
/// one on another node is read there first.
async fn write_drops(
    page: &WeakEntity<Terminals>,
    node: &NodeId,
    user: &str,
    files: &[Attachment],
    cx: &mut AsyncApp,
) -> Result<Vec<String>, String> {
    let mut paths = vec![];
    for f in files {
        let (name, bytes) = match f {
            Attachment::OnNode(file) if &file.node == node => {
                paths.push(file.path.clone());
                continue;
            }
            Attachment::OnNode(file) => {
                let name = file.name().to_string();
                let task = page
                    .update(cx, |s, cx| {
                        s.host.request(http::file_bytes(&file.node, &file.path), cx)
                    })
                    .map_err(|_| "the page closed".to_string())?;
                let bytes = http::bytes_read(task.await)
                    .map_err(|e| format!("{name} could not be read: {e}"))?;
                (name, bytes)
            }
            Attachment::File(path) => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let path = path.clone();
                let bytes = cx
                    .background_spawn(async move { std::fs::read(path) })
                    .await
                    .map_err(|e| format!("{name} could not be read: {e}"))?;
                (name, bytes)
            }
            Attachment::Image { name, bytes } => (name.clone(), bytes.clone()),
        };
        if bytes.len() > http::MAX_DROP {
            return Err(format!("{name} is over 256 MiB; copy it in Files instead."));
        }
        let task = page
            .update(cx, |s, cx| {
                s.host
                    .request(http::drop_file(node, user, &name, bytes), cx)
            })
            .map_err(|_| "the page closed".to_string())?;
        let path =
            http::dropped(task.await).map_err(|e| format!("{name} could not be attached: {e}"))?;
        paths.push(path);
    }
    Ok(paths)
}
