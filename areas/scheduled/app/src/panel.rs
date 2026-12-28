//! The panel beside a session (Ctrl+Shift+L, or Schedule a prompt… on the
//! session): what is going to be sent to it, and when. A new prompt first,
//! its session filled in; then the session's prompts, those that failed or
//! are held before the coming ones; then its last sends. It is about the
//! focused session, or the one it was asked for until another is focused;
//! a draft with something written in it stays with its own. With no
//! session it lists every session's prompts. Operations is the calendar of
//! the whole machine, so the panel is not shown there.

use std::collections::HashMap;

use ahjo_app_kit::hub::now_ms;
use ahjo_app_kit::menu::MenuRow;
use ahjo_app_kit::panel::{Kept, Panel, PanelView};
use ahjo_app_kit::popup::OpensPopup;
use ahjo_app_kit::theme::{Theme, size, theme};
use ahjo_app_kit::widgets::kit::{self, Kind};
use ahjo_app_kit::widgets::{field, pane, select};
use ahjo_app_kit::{Host, Page};
use ahjo_core::NodeId;
use ahjo_harness_contract::quota::ShowQuota;
use ahjo_scheduled_contract::{SUCCESS, ScheduledPrompt, SendEntry, Target};
use ahjo_terminals_contract::{FocusedSession, SessionList};
use gpui::{
    AnyElement, App, AppContext, Context, Div, Entity, FocusHandle, Hsla, MouseButton, Render,
    ScrollHandle, SharedString, WeakEntity, Window, div, prelude::*, px,
};
use jiff::Timestamp;

use crate::editor::target_name;
use crate::form::{self, PromptForm};
use crate::page::ScheduledPage;
use crate::prompt_editor::{Done, Place, PromptEditor};
use crate::quick::{self, Quick};

/// The panel's content, as the shell and its settings name it.
pub(crate) const PANEL: &str = "prompts";
/// How many of a session's last sends are listed.
const SENDS: usize = 5;
/// How long a reset read from a harness is taken as it was: asking reads
/// the harness's own service.
const RESET_KEPT_MS: u64 = 15 * 60 * 1000;

/// A session, on its node.
#[derive(Clone, Debug, PartialEq, Eq)]
struct About {
    node: String,
    target: Target,
}

impl From<&FocusedSession> for About {
    fn from(focused: &FocusedSession) -> Self {
        About {
            node: focused.node.clone(),
            target: Target {
                session_name: focused.name.clone(),
                unix_user: focused.user.clone(),
            },
        }
    }
}

/// When a harness's limit resets, as last asked.
struct Reset {
    asked: u64,
    at: Option<Timestamp>,
}

pub(crate) struct PromptsPanel {
    host: Host,
    page: WeakEntity<ScheduledPage>,
    sessions: Option<Entity<SessionList>>,
    pub(crate) editor: Entity<PromptEditor>,
    /// The session focused when last looked.
    focused: Option<About>,
    /// The session it is about; none lists every session's prompts.
    about: Option<About>,
    /// By node and harness.
    resets: HashMap<(String, &'static str), Reset>,
    scroll: ScrollHandle,
    /// Has the keyboard while the editor asks whether its draft may go, so
    /// words meant for the prompt asked for are not typed into that draft.
    asks: FocusHandle,
}

impl PromptsPanel {
    fn new(
        host: Host,
        page: &Entity<ScheduledPage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let weak = page.downgrade();
        let editor =
            cx.new(|cx| PromptEditor::new(host.clone(), weak.clone(), Place::Panel, window, cx));
        cx.subscribe_in(&editor, window, |panel, editor, _: &Done, window, cx| {
            panel.start_afresh(cx);
            // Saved from the time's field, the next one's words come first.
            if editor.read(cx).has_keys(window, cx) {
                let prompt = editor.read(cx).fields.prompt.clone();
                field::focus(&prompt, window, cx);
            }
        })
        .detach();
        cx.observe(page, |panel, _, cx| {
            // Its prompts read, it is in view: so may the reset be.
            panel.read_reset(cx);
            cx.notify();
        })
        .detach();
        let sessions = host.model::<SessionList>(cx);
        if let Some(sessions) = &sessions {
            cx.observe(sessions, |panel, _, cx| panel.follow(cx))
                .detach();
        }
        let mut panel = PromptsPanel {
            host,
            page: weak,
            sessions,
            editor,
            focused: None,
            about: None,
            resets: HashMap::new(),
            scroll: ScrollHandle::new(),
            asks: cx.focus_handle(),
        };
        panel.focused = panel.focused_now(cx);
        panel.about = panel.focused.clone();
        panel.start_afresh(cx);
        panel
    }

    fn focused_now(&self, cx: &App) -> Option<About> {
        let list = self.sessions.as_ref()?.read(cx);
        list.focused.as_ref().map(About::from)
    }

    /// Another session was focused: the panel is about that one, and so is
    /// a new prompt nothing was written in.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let focused = self.focused_now(cx);
        if focused != self.focused {
            self.focused = focused.clone();
            self.show(focused, cx);
            if !self.editor.read(cx).is_held() {
                self.aim(cx);
            }
        }
        self.read_reset(cx);
        cx.notify();
    }

    /// It is about `about` now; what an act on another one's prompt came to
    /// is no longer said.
    fn show(&mut self, about: Option<About>, cx: &mut Context<Self>) {
        if self.about == about {
            return;
        }
        self.about = about;
        self.scroll.set_offset(Default::default());
        let _ = self.page.update(cx, |page, _| page.panel_error = None);
    }

    /// The unwritten prompt is for the session the panel is about.
    fn aim(&mut self, cx: &mut Context<Self>) {
        let (node, targets) = self.to(cx);
        self.editor
            .update(cx, |editor, cx| editor.aim(&node, targets, cx));
    }

    /// Where a new prompt goes.
    fn to(&self, cx: &App) -> (String, Vec<Target>) {
        match &self.about {
            Some(about) => (about.node.clone(), vec![about.target.clone()]),
            None => {
                let first = self.host.nodes(cx).into_iter().next();
                (
                    first.map(|n| n.id.as_str().to_string()).unwrap_or_default(),
                    vec![],
                )
            }
        }
    }

    /// A new prompt, unwritten, in place of a draft that is done.
    fn start_afresh(&mut self, cx: &mut Context<Self>) {
        let (node, targets) = self.to(cx);
        self.editor.update(cx, |editor, cx| {
            editor.open(PromptForm::new(&node, targets), Some(Quick::InHour), cx)
        });
        self.read_reset(cx);
        cx.notify();
    }

    /// A new prompt to the session asked for. A draft written for another
    /// one asks first, as leaving it does; whether the new one is open.
    fn write_to(&mut self, about: About, cx: &mut Context<Self>) -> bool {
        let editor = self.editor.read(cx);
        let is_this = editor.draft.form().is_some_and(|f| {
            f.id.is_none() && f.node == about.node && f.targets == [about.target.clone()]
        });
        let open = is_this || {
            let form = PromptForm::new(&about.node, vec![about.target.clone()]);
            self.editor.update(cx, |editor, cx| {
                editor.open(form, Some(Quick::InHour), cx).is_some()
            })
        };
        // Until the draft may go, all of the panel stays as it was.
        if open {
            self.show(Some(about), cx);
        }
        self.read_reset(cx);
        cx.notify();
        open
    }

    /// Prompt `id` in the editor, to change.
    fn edit(&mut self, node: &str, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = self.page.upgrade() else {
            return;
        };
        let mut open = true;
        let editor = self.editor.read(cx);
        if editor
            .draft
            .form()
            .is_none_or(|f| f.id.as_deref() != Some(id))
        {
            let readings = &page.read(cx).readings;
            let Some(prompt) = readings.prompt(node, id) else {
                return;
            };
            let form = PromptForm::edit(node, prompt, readings.node_zone(node));
            open = self
                .editor
                .update(cx, |editor, cx| editor.open(form, None, cx).is_some());
            self.read_reset(cx);
        }
        self.scroll.set_offset(Default::default());
        self.keys_to(open, window, cx);
        cx.notify();
    }

    /// The keyboard to the prompt asked for, or to no field where the editor
    /// asks about the draft it holds.
    fn keys_to(&self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        match open {
            true => self.take_keys(window, cx),
            false => window.focus(&self.asks, cx),
        }
    }

    fn take_keys(&self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = self.editor.read(cx).fields.prompt.clone();
        field::focus(&prompt, window, cx);
    }

    /// The harness whose limit the draft's session spends, on its node:
    /// the node's own user's, as the quota it reads is.
    fn metered(&self, cx: &App) -> Option<(String, &'static str)> {
        let form = self.editor.read(cx).draft.form()?;
        let [target] = &form.targets[..] else {
            return None;
        };
        if !target.unix_user.is_empty() {
            return None;
        }
        let list = self.sessions.as_ref()?.read(cx);
        let session = list
            .sessions
            .iter()
            .find(|s| s.node == form.node && s.name == target.session_name && s.user.is_none())?;
        let harness = quick::metered(session.command.as_deref()?)?;
        Some((form.node.clone(), harness))
    }

    /// The editor offers the reset of its session's harness, asked for once
    /// in [`RESET_KEPT_MS`] and only while the panel shows. One that cannot
    /// be read is not offered.
    fn read_reset(&mut self, cx: &mut Context<Self>) {
        let metered = self.metered(cx);
        let known = metered.as_ref().and_then(|key| self.resets.get(key));
        let at = known.and_then(|reset| reset.at);
        if self.editor.read(cx).reset != at {
            self.editor.update(cx, |editor, cx| {
                editor.reset = at;
                cx.notify();
            });
        }
        let now = now_ms();
        let is_fresh = known.is_some_and(|r| now.saturating_sub(r.asked) < RESET_KEPT_MS);
        let Some(key) = metered.filter(|_| !is_fresh && self.host.panel_shows(PANEL, cx)) else {
            return;
        };
        self.resets.insert(key.clone(), Reset { asked: now, at });
        let ask = ShowQuota {
            refresh: Some(key.1.into()),
            ..ShowQuota::default()
        };
        let asked = self.host.call(NodeId(key.0.clone()), ask, cx);
        cx.spawn(async move |this, cx| {
            let quotas = asked.await.map(|q| q.harnesses).unwrap_or_default();
            let quota = quotas.iter().find(|q| q.harness == key.1);
            let at = quota.and_then(|q| quick::reset_of(q, Timestamp::now()));
            let _ = this.update(cx, |panel, cx| {
                if let Some(reset) = panel.resets.get_mut(&key) {
                    reset.at = at;
                }
                panel.read_reset(cx);
            });
        })
        .detach();
    }

    /// What can be done to a prompt from its row.
    fn menu(&mut self, node: &str, id: &str, cx: &mut Context<Self>) -> Vec<MenuRow> {
        let Some(page) = self.page.upgrade() else {
            return vec![];
        };
        let page = page.read(cx);
        let Some(prompt) = page.readings.prompt(node, id) else {
            return vec![];
        };
        let (me, at, of) = (cx.entity().downgrade(), node.to_string(), id.to_string());
        let edit = MenuRow::new("Edit", move |window, cx| {
            let _ = me.update(cx, |panel, cx| panel.edit(&at, &of, window, cx));
        })
        .key("e");
        page.prompt_rows(node, prompt, edit, None)
    }

    /// One prompt, or one of its sends: `name`, `meta` after it, and `why`
    /// under them. A click edits the prompt; its menu has the rest.
    fn row(&self, t: &Theme, row: Row, cx: &mut Context<Self>) -> Div {
        let Row {
            key,
            node,
            id,
            name,
            meta,
            colour,
            why,
        } = row;
        let is_edited = (self.editor.read(cx).draft.form())
            .is_some_and(|f| f.id.as_deref() == Some(&id) && f.node == node);
        let menu = |cx: &mut Context<Self>| {
            let (node, id) = (node.clone(), id.clone());
            self.host
                .menu_from(cx.entity().downgrade(), move |panel: &mut Self, _, cx| {
                    panel.menu(&node, &id, cx)
                })
        };
        let line = pane::row(t, SharedString::from(key.clone()), is_edited)
            .mx(px(0.))
            .debug_selector({
                let key = key.clone();
                move || key
            })
            .child(pane::cell(name))
            .child(pane::meta(t, meta, colour))
            .child(
                kit::button(t, format!("{key}-more"), "⋯", Kind::Quiet)
                    .debug_selector({
                        let key = key.clone();
                        move || format!("{key}-more")
                    })
                    .tooltip(kit::tip("Edit, Send now, Pause, Delete"))
                    .on_popup(MouseButton::Left, menu(cx)),
            )
            .on_popup(MouseButton::Right, menu(cx))
            .on_click({
                let (node, id) = (node.clone(), id.clone());
                cx.listener(move |panel, _, window, cx| panel.edit(&node, &id, window, cx))
            });
        div().flex().flex_col().child(line).children(why.map(|why| {
            div()
                .debug_selector(move || format!("{key}-why"))
                .px(px(size::ROW_PAD - size::ROW_INSET))
                .whitespace_normal()
                .text_color(colour.unwrap_or(t.text2))
                .child(select::words(why))
        }))
    }

    /// The prompts and sends it lists.
    fn lists(&self, t: &Theme, page: &ScheduledPage) -> [(&'static str, Vec<Row>); 3] {
        let now = Timestamp::now();
        let about = self.about.as_ref();
        let mut trouble = vec![];
        let mut coming = vec![];
        let mut sent = vec![];
        for (node, prompt) in page.readings.every_prompt() {
            let is_its = about.is_none_or(|a| a.node == node && prompt.targets.contains(&a.target));
            if !is_its {
                continue;
            }
            let to = match about {
                Some(_) => None,
                None => Some(prompt.targets.iter().map(target_name).collect::<Vec<_>>()),
            };
            let row = |kind: &str, meta: String, colour: Option<Hsla>, why: Option<String>| Row {
                key: format!("prompts-{kind}-{}", prompt.id),
                node: node.to_string(),
                id: prompt.id.clone(),
                name: match &to {
                    Some(to) => format!("{} · {}", to.join(", "), prompt.name),
                    None => prompt.name.clone(),
                },
                meta,
                colour,
                why,
            };
            let next = prompt.next_send_on(page.readings.node_zone(node), now);
            let at = match &next {
                Ok(Some(send)) if prompt.live() => Some(send.effective),
                _ => None,
            };
            let next_words = at.map(|at| form::when(Some(at)));
            let problem = problem(
                prompt,
                about.map(|a| &a.target),
                next.err().map(|e| e.to_string()),
            );
            if let Some((state, why)) = &problem {
                let meta = match &next_words {
                    Some(next) => format!("{state} · next {next}"),
                    None => (*state).to_string(),
                };
                let colour = if *state == FAILED { t.error } else { t.needs };
                trouble.push(row("trouble", meta, Some(colour), Some(why.clone())));
            } else if let (Some(at), Some(words)) = (at, next_words) {
                coming.push((Some(at), row("coming", words, None, None)));
            } else if prompt.paused || !prompt.enabled {
                let word = if prompt.paused { "Paused" } else { "Off" };
                coming.push((None, row("coming", word.into(), None, None)));
            }
            if about.is_some() {
                // The newest is said above where it failed.
                let above = usize::from(problem.is_some_and(|(state, _)| state == FAILED));
                for (i, send) in prompt.recent_sends.iter().enumerate().skip(above) {
                    let (went, why) = outcome(send, about.map(|a| &a.target));
                    let mut row = row(
                        &format!("sent-{i}"),
                        form::when(Some(send.started_at)),
                        (!went).then_some(t.error),
                        (!went).then_some(why),
                    );
                    row.name = prompt.name.clone();
                    sent.push((send.started_at, row));
                }
                // Those that came due and did not go, as its card has them.
                for (i, unsent) in prompt.unsent().iter().enumerate() {
                    let Some(due) = unsent.due.last() else {
                        continue;
                    };
                    let mut row = row(
                        &format!("unsent-{i}"),
                        form::when(Some(*due)),
                        Some(t.error),
                        Some(match unsent.count {
                            1 => "not sent".into(),
                            n => format!("{n} not sent"),
                        }),
                    );
                    row.name = prompt.name.clone();
                    sent.push((*due, row));
                }
            }
        }
        // Those with no time come last.
        coming.sort_by_key(|(at, _)| at.unwrap_or(Timestamp::MAX));
        sent.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
        sent.truncate(SENDS);
        [
            ("Needs you", trouble),
            ("Coming", coming.into_iter().map(|(_, row)| row).collect()),
            ("Sent", sent.into_iter().map(|(_, row)| row).collect()),
        ]
    }
}

/// What a row of the panel shows.
struct Row {
    /// Its element's id and selector.
    key: String,
    node: String,
    id: String,
    name: String,
    meta: String,
    colour: Option<Hsla>,
    why: Option<String>,
}

const FAILED: &str = "Failed";
const HELD: &str = "Held";

/// Whether `send` reached `target` (every one of its, for none), or why not.
fn outcome(send: &SendEntry, target: Option<&Target>) -> (bool, String) {
    let part = target.and_then(|target| {
        (send.targets.iter())
            .find(|t| t.session_name == target.session_name && t.unix_user == target.unix_user)
    });
    match part {
        Some(part) if !part.message.is_empty() => (
            part.status == SUCCESS,
            form::result(&part.status, &part.message),
        ),
        Some(part) => (
            part.status == SUCCESS,
            form::result(&part.status, &send.message),
        ),
        None => (
            send.status == SUCCESS,
            form::result(&send.status, &send.message),
        ),
    }
}

/// What stands in the way of `prompt`, and why: it is held, the session
/// that has its target's name is another one, its times do not read
/// (`unread`), or its last send failed.
fn problem(
    prompt: &ScheduledPrompt,
    target: Option<&Target>,
    unread: Option<String>,
) -> Option<(&'static str, String)> {
    if !prompt.held.is_empty() {
        return Some((HELD, prompt.held.clone()));
    }
    let replaced = (prompt.replaced.iter())
        .find(|label| target.is_none_or(|target| **label == target.label()));
    if let Some(label) = replaced {
        let why = format!(
            "{label} is another session now than the one this was written for. \
             Edit and save it to send to this one."
        );
        return Some((HELD, why));
    }
    if let Some(e) = unread {
        return Some((HELD, format!("Its changed sends do not read: {e}")));
    }
    let (went, why) = outcome(prompt.recent_sends.first()?, target);
    (!went).then_some((FAILED, why))
}

impl Render for PromptsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let Some(page) = self.page.upgrade() else {
            return div().into_any_element();
        };
        let (lists, said, unread) = {
            let page = page.read(cx);
            let unread: Vec<String> = (page.readings.unread_prompts())
                .filter(|(node, _)| self.about.as_ref().is_none_or(|a| a.node == *node))
                .map(|(_, why)| format!("The prompts could not be read: {why}"))
                .collect();
            (self.lists(&t, page), page.panel_error.clone(), unread)
        };
        let lists: Vec<Div> = lists
            .into_iter()
            .filter(|(_, rows)| !rows.is_empty())
            .map(|(title, rows)| {
                let rows: Vec<Div> = rows.into_iter().map(|row| self.row(&t, row, cx)).collect();
                pane::section(&t, title).children(rows)
            })
            .collect();
        let body = div()
            .flex()
            .flex_col()
            .gap(px(size::SECTION_GAP))
            .children(said.into_iter().chain(unread).map(|e| {
                div()
                    .debug_selector(|| "prompts-panel-error".into())
                    .whitespace_normal()
                    .text_color(t.error)
                    .child(select::words(e))
            }))
            .child(self.editor.clone())
            .children(lists);
        div()
            .id("prompts-panel")
            .debug_selector(|| "prompts-panel".into())
            .track_focus(&self.asks)
            .size_full()
            .flex()
            .bg(t.bg)
            .text_color(t.text)
            .child(pane::panel_detail(
                &t,
                "prompts-panel-body",
                Some(&self.scroll),
                body,
            ))
            .into_any_element()
    }
}

impl PanelView for PromptsPanel {
    fn label(&self, _: &App) -> SharedString {
        "Prompts".into()
    }

    /// The session it is about, and the way to the whole calendar.
    fn head(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx).clone();
        let name = match &self.about {
            Some(about) => target_name(&about.target),
            None => "Every session".into(),
        };
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(size::HEAD_GAP))
            .child(pane::title(&t, name))
            .child(
                pane::act(&t, "prompts-open-operations", "Open in Operations")
                    .debug_selector(|| "prompts-open-operations".into())
                    .on_click(cx.listener(|panel, _, _, cx| panel.host.show(cx))),
            )
            .into_any_element()
    }

    fn kept(&self, _: &App) -> Option<Kept> {
        Some(Kept::new(PANEL))
    }

    fn may_close(&mut self, _: &mut Window, cx: &mut Context<Self>) -> bool {
        self.editor.update(cx, |editor, cx| {
            // An edit begun and not changed is left without asking.
            editor.may_leave(cx)
        })
    }

    /// The draft goes with its tab.
    fn closed(&mut self, cx: &mut Context<Self>) {
        self.editor
            .update(cx, |editor, _| editor.draft.draft = None);
        self.start_afresh(cx);
    }

    fn focus(&self, cx: &App) -> Option<FocusHandle> {
        Some(self.editor.read(cx).focus_handle(cx))
    }
}

impl ScheduledPage {
    /// The panel beside the page shown with the keyboard in it, or put
    /// away. On Operations, which is the whole of it, a new prompt.
    pub(crate) fn toggle_prompts_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.host.shown_page(cx) == Some(Self::ID) {
            self.new_prompt(cx);
            return;
        }
        if self.host.panel_has_keys(PANEL, window, cx) {
            self.host.put_panel_away(cx);
            return;
        }
        let panel = self.show_prompts_panel(window, cx);
        panel.update(cx, |panel, cx| panel.take_keys(window, cx));
    }

    /// A new prompt to `target` in the panel. Asked for by an agent, it is
    /// offered there: only the user opens the panel or moves the keyboard.
    pub(crate) fn new_prompt_beside(
        &mut self,
        node: String,
        target: Target,
        by_agent: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = self.prompts_panel(window, cx);
        if by_agent {
            self.host.offer_panel(prompts(&panel), cx);
        } else {
            self.host.show_panel(prompts(&panel), cx);
        }
        // Once this page is let go: the panel changes what it says too.
        window.defer(cx, move |window, cx| {
            panel.update(cx, |panel, cx| {
                let open = panel.write_to(About { node, target }, cx);
                if !by_agent {
                    panel.keys_to(open, window, cx);
                }
            });
        });
    }

    pub(crate) fn show_prompts_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<PromptsPanel> {
        let panel = self.prompts_panel(window, cx);
        self.host.show_panel(prompts(&panel), cx);
        panel
    }

    fn prompts_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<PromptsPanel> {
        let (page, host) = (cx.entity(), self.host.clone());
        self.panel
            .get_or_insert_with(|| cx.new(|cx| PromptsPanel::new(host, &page, window, cx)))
            .clone()
    }
}

/// The content for the shell: beside every page but Operations.
fn prompts(panel: &Entity<PromptsPanel>) -> Panel {
    Panel::new(PANEL, panel.clone()).off_its_page()
}
