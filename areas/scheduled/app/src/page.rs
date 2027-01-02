//! The page: what it reads from each node (prompts, timers), the
//! week it shows, what the editor changes, and the requests that save, act
//! and delete. Drawing is in [`crate::view`], the details card in
//! [`crate::card`], the editor in [`crate::editor`].

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use ahjo_app_kit::frame::Status;
use ahjo_app_kit::link::client::LinkState;
use ahjo_app_kit::page::BY_AGENT;
use ahjo_app_kit::popup::{self, Outside, Popup, PopupId, Spot};
use ahjo_app_kit::widgets::calendar::{Calendar, Days};
use ahjo_app_kit::widgets::field::{self, TextField};
use ahjo_app_kit::{Host, Page};
use ahjo_core::NodeId;
use ahjo_core::TypedCommand;
use ahjo_core::unanswered::NotConfirmed;
use ahjo_host_contract::commands::ServiceRead;
use ahjo_host_contract::{HostTimer, HostTimerActivation, HostTimerResult, HostTimerScope};
use ahjo_scheduled_contract::commands::{
    ScheduledCapabilities, ScheduledDelete, ScheduledList, ScheduledPause, ScheduledPromptResult,
    ScheduledResume, ScheduledSend, ScheduledShowSession,
};
use ahjo_scheduled_contract::{CHANGED, CHANGED_SENDS, ScheduledPrompt, SendEntry, Target, WATCH};
use ahjo_terminals_contract::SessionList;
use gpui::{
    App, AppContext, Context, Entity, FocusHandle, KeyDownEvent, ScrollHandle, Subscription, Task,
    WeakEntity, Window,
};
use jiff::{Timestamp, Zoned};

use crate::draft::DraftId;
use crate::form::{Mode, PromptForm, Save, ScheduleForm};
use crate::ops::{Kind, OperationKey};
use crate::panel::{PANEL, PromptsPanel};
use crate::prompt_editor::{Done, Place, PromptEditor, Session};
use crate::readings::{Answer, Ask, Readings};
use crate::state::Scheduled;
use ahjo_scheduled_contract::USER;

/// How often now moves on the calendar and the countdowns with it, while
/// the page is shown in the active window.
pub const TICK: Duration = Duration::from_secs(30);
/// A press on the week means a slot of this many minutes.
pub(crate) const STEP: u32 = 30;

/// How the page shows its week.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// The days side by side, each its hours.
    Week,
    /// The days one under another, each its times as a list.
    Agenda,
}

/// What a node's scheduled prompts can do, as it said
/// (`scheduled_list_capabilities`). A node too old to say does neither: no
/// send is moved there and nothing it would not know is sent to it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Capable {
    /// A single send can be moved there now.
    pub moves: bool,
    /// It gives a prompt's changed sends to a caller that says it reads them.
    pub reads_changes: bool,
}

pub struct ScheduledPage {
    pub(crate) host: Host,
    pub(crate) state: Scheduled,
    /// The page's search, over every operation's name, who and what.
    pub(crate) search: Entity<TextField>,
    /// The sessions the Sessions page hears, across nodes.
    sessions: Option<Entity<SessionList>>,
    /// The clock that moves now, while the page is shown in the active
    /// window; dropped, it stops.
    tick: Option<Task<()>>,
    /// The window coming forward or going back starts or stops the clock.
    _activation: Subscription,
    /// The keyboard's place while no form is open: the page's keys.
    pub(crate) focus: FocusHandle,
    /// Itself, for its keys as the keys panel runs them.
    pub(crate) me: WeakEntity<Self>,
    pub(crate) look: Look,
    /// What the nodes said of what they could not read is shown.
    pub(crate) why_open: bool,
    /// The kinds shown; the rest are filtered out.
    pub(crate) kinds: Vec<Kind>,
    /// The operation the details card shows while it is open.
    pub(crate) chosen: Option<OperationKey>,
    /// Which of its times the card was opened from.
    pub(crate) pressed: Option<Pressed>,
    pub(crate) calendar: Calendar,
    /// The agenda's scroll, and whether it is to bring today's day (or
    /// the week's first, when today is not in it) to its top when next
    /// drawn: as the page opens, the week moves or the agenda is chosen.
    pub(crate) agenda: ScrollHandle,
    pub(crate) agenda_to_today: Cell<bool>,
    /// What the head had no room for, as last drawn.
    pub(crate) head_fold: ahjo_app_kit::widgets::pane::Fold<crate::view::HeadAct>,
    /// Counts the moves asked, so only the latest one's answer is shown.
    pub(crate) moves_asked: u64,
    /// A drop being asked about (Only this send or Every send), and how
    /// many questions have opened, so a late dismissal leaves a newer one.
    pub(crate) moving: Option<crate::moving::Moving>,
    pub(crate) moves_opened: u64,
    /// The question's keyboard, where its letters are heard.
    pub(crate) move_focus: FocusHandle,
    /// What each node's scheduled prompts can do, as it said when its
    /// prompts were last read.
    pub(crate) capable: std::collections::HashMap<String, Capable>,
    /// The editor in the popup, and its one draft.
    pub(crate) editor: Entity<PromptEditor>,
    /// What the panel shows, once it has been opened.
    pub(crate) panel: Option<Entity<PromptsPanel>>,
    /// Why the last act on a prompt from the panel failed.
    pub(crate) panel_error: Option<String>,
    /// The editor's popup while it is open, and the draft it is for.
    pub(crate) editor_popup: Option<(DraftId, PopupId)>,
    /// The details card's popup while it is open, and where it stands,
    /// which the editor it opens stands at too.
    pub(crate) card: Option<(PopupId, Spot)>,
    /// Counts the cards opened, so a late dismissal leaves a newer card.
    cards_opened: u64,
    /// The failure the open card is about, and what it logged last.
    pub(crate) failure: Option<FailureLog>,
    /// Where the head's New was drawn, which N opens beside.
    pub(crate) new_button: popup::Opener,
    /// What holds the week's or the agenda's times, along which Up and
    /// Down move the keyboard.
    pub(crate) times: FocusHandle,
    /// The keyboard of each time of the week drawn, by its element's id.
    pub(crate) each_time: RefCell<HashMap<String, FocusHandle>>,
    /// A key moved the keyboard to a time not yet brought into view.
    pub(crate) follow: Rc<Cell<bool>>,
    /// The card's keyboard, where its acts' letters are heard.
    pub(crate) card_focus: FocusHandle,
    /// What each node gave the page for the week shown, and the
    /// operations gathered from it, which views draw.
    pub(crate) readings: Readings,
}

impl Page for ScheduledPage {
    const ID: &'static str = crate::NAME;
    const TITLE: &'static str = "Operations";
    /// The Scheduled page's key, kept: the hand already knows it.
    const F_KEY: Option<u8> = Some(6);
    const AREA: Option<&'static str> = Some(crate::NAME);
    const KINDS: ahjo_core::frame::Kinds = &[CHANGED..=CHANGED];
    const CHANNELS: &'static [u8] = &[WATCH];
    /// A new prompt for a session: its name (`id`) and Unix user (`part`)
    /// on a node.
    const ANSWERS: &'static [ahjo_app_kit::Answers] =
        &[ahjo_app_kit::Answers::Reveal("new-prompt")];

    fn answer(
        &mut self,
        ask: ahjo_app_kit::Ask,
        from: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ahjo_app_kit::Ask::Reveal {
            id,
            node,
            part,
            beside,
            ..
        } = ask
        else {
            return;
        };
        let node = node.map_or_else(|| self.new_node(cx), |n| n.to_string());
        let target = Target {
            session_name: id,
            unix_user: part.unwrap_or_default(),
        };
        // Beside the page shown, which on Operations is this one.
        if beside && self.host.shown_page(cx) != Some(Self::ID) {
            self.new_prompt_beside(node, target, from == BY_AGENT, window, cx);
        } else {
            self.new_prompt_for(node, vec![target], cx);
        }
    }

    fn reopen(
        &mut self,
        _: &ahjo_app_kit::panel::Kept,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_prompts_panel(window, cx);
    }

    /// The form while a prompt is written, else the list.
    fn focus(&self, cx: &App) -> Option<FocusHandle> {
        Some(match self.editor.read(cx).is_open() {
            true => self.editor.read(cx).focus_handle(cx),
            false => self.focus.clone(),
        })
    }

    /// The node says its prompts changed, and says so at once when it starts
    /// to be listened to: as this page or its panel comes into view.
    fn frame(&mut self, node: &NodeId, _: u8, _: &[u8], _: &mut Window, cx: &mut Context<Self>) {
        let asks = self.readings.changed(node.as_str());
        self.ask(asks, cx);
    }

    /// A node that came into reach while the page shows is read at once;
    /// one that came while it was behind is read when it comes forward.
    /// A node out of reach (lost, refused, connecting, or no longer
    /// followed) shows nothing as current: its prompts and timers are
    /// forgotten, and answers already on their way are dropped.
    fn link(
        &mut self,
        node: &NodeId,
        state: Option<LinkState>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = state == Some(LinkState::Open);
        let asks = self.readings.link(node.as_str(), open, Timestamp::now());
        self.ask(asks, cx);
        cx.notify();
    }

    /// Opened, the page is at today: the week that holds it, now in view
    /// on the hours and today at the agenda's top.
    fn shown(&mut self, shown: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !shown {
            self.new_button.cancel(cx);
        }
        let nodes = self.live_nodes(cx);
        let active = window.is_window_active();
        if shown && !self.readings.shown() {
            self.bring_today();
        }
        let before = self.days();
        let asks = self.readings.show(shown, active, &nodes, Timestamp::now());
        self.followed(&before);
        self.ask(asks, cx);
        self.clock(cx);
        cx.notify();
    }

    /// The page's keys, so the keys panel lists them.
    fn chords(&self, _: &App) -> Vec<ahjo_app_kit::chords::Chord> {
        use ahjo_app_kit::chords::Chord;
        let me = |f: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            let me = self.me.clone();
            move |window: &mut Window, cx: &mut App| {
                let _ = me.update(cx, |page, cx| f(page, window, cx));
            }
        };
        vec![
            Chord::new(
                "Prompts beside, or hide the panel",
                me(|p, window, cx| p.toggle_prompts_panel(window, cx)),
            )
            .ctrl_shift("l")
            .id("scheduled.panel")
            .named("Prompts panel")
            .opens(format!("{}/{PANEL}", Self::ID), "Prompts")
            .group(ahjo_app_kit::keymap::group::PANELS)
            .everywhere(),
            Chord::on_page("N", "New scheduled prompt", me(|p, _, cx| p.new_prompt(cx))),
            Chord::on_page("T", "This week", me(|p, _, cx| p.today(cx))),
            Chord::on_page(
                "Left",
                "The week before",
                me(|p, _, cx| p.step_week(-1, cx)),
            ),
            Chord::on_page("Right", "The week after", me(|p, _, cx| p.step_week(1, cx))),
            Chord::on_page("A", "Week or agenda", me(|p, _, cx| p.flip_look(cx))),
            Chord::on_page(
                "Down",
                "The next send or start",
                me(|p, w, cx| p.point(Window::focus_next, w, cx)),
            ),
            Chord::on_page(
                "Up",
                "The send or start before",
                me(|p, w, cx| p.point(Window::focus_prev, w, cx)),
            ),
        ]
    }
}

impl ScheduledPage {
    pub fn new(host: Host, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextField::new(cx, "Search"));
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        let sessions = host.model::<SessionList>(cx);
        if let Some(sessions) = &sessions {
            cx.observe(sessions, |_, _, cx| cx.notify()).detach();
        }
        let me = cx.weak_entity();
        let editor = cx.new(|cx| PromptEditor::new(host.clone(), me, Place::Popup, window, cx));
        cx.subscribe(&editor, |page, _, Done(draft), cx| {
            page.close_editor(*draft, cx)
        })
        .detach();
        let calendar = Calendar::new();
        calendar.reveal(now_fraction());
        let activation = cx.observe_window_activation(window, |page, window, cx| {
            let nodes = page.live_nodes(cx);
            let before = page.days();
            let asks = page
                .readings
                .activate(window.is_window_active(), &nodes, Timestamp::now());
            page.followed(&before);
            page.ask(asks, cx);
            page.clock(cx);
            cx.notify();
        });
        ScheduledPage {
            host,
            state: Scheduled::default(),
            search,
            sessions,
            tick: None,
            _activation: activation,
            focus: cx.focus_handle(),
            me: cx.weak_entity(),
            look: Look::Week,
            why_open: false,
            kinds: Kind::ALL.to_vec(),
            chosen: None,
            pressed: None,
            calendar,
            agenda: ScrollHandle::new(),
            agenda_to_today: Cell::new(true),
            head_fold: Default::default(),
            moves_asked: 0,
            moving: None,
            moves_opened: 0,
            move_focus: cx.focus_handle(),
            capable: Default::default(),
            editor,
            panel: None,
            panel_error: None,
            editor_popup: None,
            card: None,
            cards_opened: 0,
            failure: None,
            times: cx.focus_handle(),
            each_time: RefCell::default(),
            follow: Rc::default(),
            card_focus: cx.focus_handle(),
            new_button: popup::Opener::default(),
            readings: Readings::new(this_week(), Timestamp::now()),
        }
    }

    /// The days shown, in this computer's zone.
    pub(crate) fn days(&self) -> Days {
        self.readings.days().clone()
    }

    /// Back to this week, now in view.
    pub(crate) fn today(&mut self, cx: &mut Context<Self>) {
        self.bring_today();
        self.show_week(this_week(), cx);
    }

    /// Brings now into view on the hours and today to the agenda's top.
    fn bring_today(&mut self) {
        self.calendar.reveal(now_fraction());
        self.agenda_to_today.set(true);
    }

    /// The week followed now into the next while the page showed it:
    /// today is brought into view there too.
    fn followed(&mut self, before: &Days) {
        if self.days() != *before {
            self.bring_today();
        }
    }

    pub(crate) fn step_week(&mut self, by: i64, cx: &mut Context<Self>) {
        self.show_week(self.days().shifted(by), cx);
    }

    fn show_week(&mut self, days: Days, cx: &mut Context<Self>) {
        let nodes = self.live_nodes(cx);
        let asks = self.readings.week(days, &nodes, Timestamp::now());
        self.agenda_to_today.set(true);
        self.each_time.borrow_mut().clear();
        self.ask(asks, cx);
        cx.notify();
    }

    pub(crate) fn flip_look(&mut self, cx: &mut Context<Self>) {
        self.look = match self.look {
            Look::Week => Look::Agenda,
            Look::Agenda => Look::Week,
        };
        self.agenda_to_today.set(self.look == Look::Agenda);
        cx.notify();
    }

    pub(crate) fn flip_kind(&mut self, kind: Kind, cx: &mut Context<Self>) {
        match self.kinds.iter().position(|k| *k == kind) {
            Some(i) => {
                self.kinds.remove(i);
            }
            None => self.kinds.push(kind),
        }
        cx.notify();
    }

    /// Opens `key`'s details card beside `spot`, the send, band or line
    /// pressed; one card at a time.
    pub(crate) fn open_card(
        &mut self,
        key: OperationKey,
        pressed: Option<Pressed>,
        spot: Spot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if key.kind == Kind::Prompt {
            self.state.selected = Some((key.node.clone(), key.id.clone()));
        }
        if self.chosen.as_ref() != Some(&key) {
            self.state.notice = None;
            self.state.error = None;
        }
        if let Some((old, _)) = self.card.take() {
            self.host.close_popup(old, cx);
        }
        self.chosen = Some(key);
        self.pressed = pressed;
        self.cards_opened += 1;
        let opened = self.cards_opened;
        self.read_failure(cx);
        let view = popup::drawn(&cx.entity(), |p: &mut Self, w, cx| Some(p.card(w, cx)), cx);
        let closed = cx.entity().downgrade();
        let id = self.host.popup(
            Popup::beside(spot, view)
                .focus(self.card_focus.clone())
                .on_dismiss(move |_, cx| {
                    let _ = closed.update(cx, |p, cx| p.card_closed(opened, cx));
                }),
            cx,
        );
        self.card = id.map(|id| (id, spot));
        window.focus(&self.card_focus, cx);
        cx.notify();
    }

    /// Reads the last lines of the failure the card just opened is about
    /// ([`failure_of`]), by its activation's own id: a later start's lines
    /// are never taken for it.
    fn read_failure(&mut self, cx: &mut Context<Self>) {
        self.failure = None;
        let Some(key) = self.chosen.clone().filter(|k| k.kind == Kind::Timer) else {
            return;
        };
        let Some(timer) = self.readings.timer(&key.node, &key.id) else {
            return;
        };
        let Some(failed) = failure_of(timer, self.pressed) else {
            return;
        };
        let start = failed.start;
        let Some(invocation) = failed.invocation.clone() else {
            self.failure = Some(FailureLog {
                start,
                lines: Some(Err("Update Ahjo on its node to see what it logged.".into())),
            });
            return;
        };
        let manager = match timer.scope {
            HostTimerScope::User => "user",
            HostTimerScope::System => "system",
        };
        let read = ServiceRead {
            id: format!("{manager}/{}", timer.service),
            lines: Some(FAILURE_LINES),
            invocation: Some(invocation),
        };
        self.failure = Some(FailureLog { start, lines: None });
        let opened = self.cards_opened;
        self.call(
            &key.node,
            read,
            move |page, answer, cx| {
                // Another card's, or none's now.
                if page.cards_opened != opened {
                    return;
                }
                if let Some(failure) = &mut page.failure {
                    failure.lines = Some(match answer {
                        Ok(read) if read.log.errors.is_empty() => {
                            Ok(read.log.lines.into_iter().map(|l| l.text).collect())
                        }
                        Ok(read) => Err(format!(
                            "What it logged could not be read: {}",
                            read.log.errors.join("; ")
                        )),
                        Err(e) => Err(format!("What it logged could not be read: {e}")),
                    });
                    cx.notify();
                }
            },
            cx,
        );
    }

    /// Opens the session `send` of prompt `id` reached as `label`, in Peek
    /// over this page. The node finds it by the pane the send went to, so
    /// one that closed is said so and another that has its name is never
    /// opened.
    pub(crate) fn open_sent(
        &mut self,
        node: &str,
        id: &str,
        send: &str,
        label: &str,
        cx: &mut Context<Self>,
    ) {
        self.state.error = None;
        self.state.notice = None;
        let opened = self.cards_opened;
        let on = NodeId(node.to_string());
        let asked = self.host.call(
            on.clone(),
            ScheduledShowSession {
                id: id.into(),
                send: send.into(),
                session: label.into(),
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let answer = asked.await;
            let _ = this.update(cx, |page, cx| {
                // The card was closed, or another opened, meanwhile.
                if page.card.is_none() || page.cards_opened != opened {
                    return;
                }
                match answer {
                    Ok(found) => {
                        let ask = ahjo_app_kit::Ask::Reveal {
                            what: "session".into(),
                            id: found.session,
                            node: Some(on),
                            part: None,
                            beside: true,
                        };
                        let _ = page.host.ask(ask, cx);
                    }
                    Err(e) if e.code == "unknown_command" => {
                        page.state.error = Some(
                            "Update Ahjo on its node to open the session a send went to.".into(),
                        );
                    }
                    Err(e) => {
                        page.state.error = Some(format!("Not opened: {}", e.message));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The `opened`th card's popup closed. Its dismissal can come after
    /// another card opened: the open one stays.
    fn card_closed(&mut self, opened: u64, cx: &mut Context<Self>) {
        if opened == self.cards_opened {
            self.card = None;
            self.forget_card();
        }
        cx.notify();
    }

    /// What the card showed goes with it: its operation, and what its
    /// acts said.
    fn forget_card(&mut self) {
        self.chosen = None;
        self.pressed = None;
        self.failure = None;
        self.state.notice = None;
        self.state.error = None;
    }

    /// Closes the card, leaving where it stood for what it opens.
    fn close_card(&mut self, cx: &mut Context<Self>) -> Option<Spot> {
        let (id, spot) = self.card.take()?;
        self.forget_card();
        self.host.close_popup(id, cx);
        Some(spot)
    }

    /// The card's Edit or Duplicate (`run`): the editor on the prompt
    /// or its copy, where the card stood.
    pub(crate) fn open_where_card_stood(
        &mut self,
        node: &str,
        id: &str,
        run: fn(&mut Self, &str, &str, Spot, &mut Window, &mut Context<Self>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Only an open card runs it: it opens where the card stood.
        if let Some(spot) = self.close_card(cx) {
            run(self, node, id, spot, window, cx);
        }
    }

    /// What a node is called, for words.
    pub(crate) fn node_name(&self, node: &str, cx: &gpui::App) -> String {
        self.host.node_name(node, cx)
    }

    /// Runs `C` on `node` and hands its answer, or the words of why it
    /// failed, to `done`.
    pub(crate) fn call<C: TypedCommand>(
        &mut self,
        node: &str,
        input: C,
        done: impl FnOnce(&mut Self, Result<C::Output, String>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let asked = self.host.call(NodeId(node.to_string()), input, cx);
        cx.spawn(async move |this, cx| {
            let answer = asked.await.map_err(|e| e.message);
            let _ = this.update(cx, |page, cx| done(page, answer, cx));
        })
        .detach();
    }

    /// [`Self::call`] for what changes something.
    pub(crate) fn change<C: TypedCommand>(
        &mut self,
        node: &str,
        input: C,
        done: impl FnOnce(&mut Self, Result<C::Output, NotConfirmed>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let asked = self.host.change(NodeId(node.to_string()), input, cx);
        cx.spawn(async move |this, cx| {
            let answer = asked.await;
            let _ = this.update(cx, |page, cx| done(page, answer, cx));
        })
        .detach();
    }

    /// Asks the nodes for the reads the readings need, and hands each
    /// answer back with its stamp.
    pub(crate) fn ask(&mut self, asks: Vec<Ask>, cx: &mut Context<Self>) {
        for ask in asks {
            match ask {
                Ask::Prompts(stamp) => {
                    let node = NodeId(stamp.node().to_string());
                    let capable = self.host.call(node.clone(), ScheduledCapabilities {}, cx);
                    cx.spawn(async move |this, cx| {
                        // Asked each time its prompts are read, so a node
                        // turned on or off, or updated, is seen.
                        let capable = match capable.await {
                            Ok(said) => Capable {
                                moves: said.moves,
                                reads_changes: said.reads.iter().any(|r| r == CHANGED_SENDS),
                            },
                            // Only a node too old to know the question.
                            Err(e) if e.code == "unknown_command" => Capable::default(),
                            // Anything else is said as the read's failure,
                            // not taken for an old node.
                            Err(e) => {
                                let failed = format!("could not ask what it can do: {}", e.message);
                                let _ = this.update(cx, |page, cx| {
                                    page.finish(&stamp, Answer::Prompts(Err(failed)), cx)
                                });
                                return;
                            }
                        };
                        let Ok(asked) = this.update(cx, |page, cx| {
                            page.capable.insert(node.as_str().to_string(), capable);
                            let list = ScheduledList {
                                full: Some(true),
                                reads: reads(capable),
                            };
                            page.host.call(node, list, cx)
                        }) else {
                            return;
                        };
                        let answer = asked.await.map_err(|e| e.message);
                        let _ = this.update(cx, |page, cx| {
                            page.finish(&stamp, Answer::Prompts(answer), cx)
                        });
                    })
                    .detach();
                }
                Ask::Timers(stamp, list) => {
                    let node = NodeId(stamp.node().to_string());
                    let asked = self.host.call(node, list, cx);
                    cx.spawn(async move |this, cx| {
                        // A node that does not serve timers (its area is
                        // off or absent) has none, which is no error.
                        let answer = match asked.await {
                            Ok(out) => Ok(Some(out)),
                            Err(e) if e.code == "unknown_command" => Ok(None),
                            Err(e) => Err(e.message),
                        };
                        let _ = this.update(cx, |page, cx| {
                            page.finish(&stamp, Answer::Timers(answer), cx)
                        });
                    })
                    .detach();
                }
            }
        }
    }

    /// A read's answer, which the readings take only if it is still the
    /// latest. A changed selected prompt clears the last action's notice.
    fn finish(&mut self, stamp: &crate::readings::Stamp, answer: Answer, cx: &mut Context<Self>) {
        let before = self.selected_prompt();
        let asks = self.readings.finish(stamp, answer, Timestamp::now());
        if self.selected_prompt() != before {
            self.state.notice = None;
        }
        self.ask(asks, cx);
        cx.notify();
    }

    /// What to say the page reads on `node`: changed sends, where it knows them.
    pub(crate) fn reads(&self, node: &str) -> Option<Vec<String>> {
        reads(self.capable.get(node).copied().unwrap_or_default())
    }

    fn selected_prompt(&self) -> Option<ScheduledPrompt> {
        let (node, id) = self.state.selected.as_ref()?;
        self.readings.prompt(node, id).cloned()
    }

    /// The nodes in reach.
    fn live_nodes(&self, cx: &App) -> Vec<String> {
        self.host
            .nodes(cx)
            .into_iter()
            .map(|n| n.id.as_str().to_string())
            .collect()
    }

    /// Reads every live node's prompts and timers (Refresh).
    pub(crate) fn read_all(&mut self, cx: &mut Context<Self>) {
        let nodes = self.live_nodes(cx);
        let asks = self.readings.refresh(&nodes);
        self.ask(asks, cx);
        cx.notify();
    }

    /// The sessions on `node` a prompt may send to, by name.
    pub(crate) fn sessions_on(&self, node: &str, cx: &App) -> Vec<Session> {
        crate::prompt_editor::sessions_on(self.sessions.as_ref(), node, cx)
    }

    /// Reads one node's prompts again, after a write.
    pub(crate) fn read(&mut self, node: &str, cx: &mut Context<Self>) {
        let asks = self.readings.read_prompts(node);
        self.ask(asks, cx);
    }

    /// Now moves every [`TICK`] while the page is shown in the active
    /// window, and nothing runs otherwise.
    fn clock(&mut self, cx: &mut Context<Self>) {
        if !self.readings.ticking() {
            self.tick = None;
            return;
        }
        if self.tick.is_some() {
            return;
        }
        self.tick = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let ticked = this.update(cx, |page, cx| {
                    let nodes = page.live_nodes(cx);
                    let before = page.days();
                    let asks = page.readings.tick(&nodes, Timestamp::now());
                    page.followed(&before);
                    page.ask(asks, cx);
                    cx.notify();
                });
                if ticked.is_err() {
                    break;
                }
            }
        }));
    }

    /// Opens the editor on `form` beside `spot` (outlined while it is
    /// open), with the keyboard in its prompt. One draft at a time: an
    /// open one saving is kept, and a changed one asks first
    /// ([`Editor::open`]).
    pub(crate) fn open(
        &mut self,
        form: PromptForm,
        spot: Spot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let opened = self.editor.update(cx, |e, cx| e.open(form, None, cx));
        let Some((id, replaced)) = opened else {
            cx.notify();
            return;
        };
        if let Some((old, popup)) = self.editor_popup.take() {
            debug_assert_eq!(Some(old), replaced);
            // Its dismissal comes for a draft no longer open: it changes
            // nothing ([`Editor::closed`]).
            self.host.close_popup(popup, cx);
        }
        let view = popup::drawn(
            &self.editor,
            |e: &mut PromptEditor, w, cx| Some(e.draw(w, cx)),
            cx,
        );
        let (asked, closed) = (self.editor.downgrade(), cx.entity().downgrade());
        let popup = self.host.popup(
            Popup::beside(spot, view)
                .focus(self.editor.read(cx).focus_handle(cx))
                .outside(Outside::Keep)
                .may_close(move |_, cx| asked.update(cx, |e, cx| e.may_leave(cx)).unwrap_or(true))
                .on_dismiss(move |window, cx| {
                    let _ = closed.update(cx, |p, cx| p.editor_closed(id, window, cx));
                }),
            cx,
        );
        self.editor_popup = popup.map(|popup| (id, popup));
        let prompt = self.editor.read(cx).fields.prompt.clone();
        field::focus(&prompt, window, cx);
        cx.notify();
    }

    /// Draft `id`'s popup is gone (saved, Escape, replaced): the draft
    /// with it, unless a newer one is open.
    fn editor_closed(&mut self, id: DraftId, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor_popup.is_some_and(|(open, _)| open == id) {
            self.editor_popup = None;
        }
        self.editor.update(cx, |e, _| e.draft.closed(id));
        if !self.editor.read(cx).is_open() {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    /// Closes the popup of draft `id`, which is done.
    fn close_editor(&mut self, id: DraftId, cx: &mut Context<Self>) {
        if let Some((open, popup)) = self.editor_popup
            && open == id
        {
            self.editor_popup = None;
            self.host.close_popup(popup, cx);
        }
    }

    /// A press on an empty slot of the week: a new prompt there, sent once
    /// at that time unless another preset is chosen.
    pub(crate) fn new_at(
        &mut self,
        slot: Zoned,
        spot: Spot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut form = PromptForm::new(&self.new_node(cx), vec![]);
        form.schedule = ScheduleForm::at_slot(&slot);
        self.open(form, spot, window, cx);
    }

    /// The form's fields are gone from the page but one still holds the
    /// keyboard (the form was saved or left): the list takes it back.
    pub(crate) fn keys_to_list(&self, window: &mut Window, cx: &mut Context<Self>) {
        let editor = self.editor.read(cx);
        if !editor.is_open() && editor.has_keys(window, cx) {
            window.focus(&self.focus, cx);
        }
    }

    /// The page's keys: N a new prompt, T this week, the arrows the
    /// weeks before and after, A the week or the agenda.
    pub(crate) fn key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Typed into the search, a letter or an arrow is the search's.
        if event.keystroke.modifiers.modified()
            || self.editor.read(cx).is_open()
            || self.search.read(cx).is_focused(window)
        {
            return;
        }
        match event.keystroke.key.as_str() {
            "n" => self.new_prompt(cx),
            "t" => self.today(cx),
            "left" => self.step_week(-1, cx),
            "right" => self.step_week(1, cx),
            "a" => self.flip_look(cx),
            "down" => self.point(Window::focus_next, window, cx),
            "up" => self.point(Window::focus_prev, window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Moves the keyboard along the times shown, from outside them to the
    /// first or the last, and at either end not at all; Enter then opens
    /// the card of the one it is on.
    fn point(&self, step: fn(&mut Window, &mut App), window: &mut Window, cx: &mut Context<Self>) {
        let was = window.focused(cx);
        let among = self.times.contains_focused(window, cx) && !self.times.is_focused(window);
        let mut first = None;
        loop {
            step(window, cx);
            let now = window.focused(cx);
            if self.times.contains_focused(window, cx) {
                self.agenda_to_today.set(false);
                self.follow.set(true);
                break;
            }
            // Past an end of the times, or round the window without
            // meeting any: the keyboard stays where it was.
            if among || now.is_none() || now == first {
                if let Some(was) = &was {
                    window.focus(was, cx);
                }
                break;
            }
            first = first.or(now);
        }
        cx.notify();
    }

    /// The node a new prompt goes on: the chosen prompt's, else the first
    /// live one.
    fn new_node(&self, cx: &App) -> String {
        self.state
            .selected
            .as_ref()
            .map(|(n, _)| n.clone())
            .or_else(|| {
                self.host
                    .nodes(cx)
                    .first()
                    .map(|n| n.id.as_str().to_string())
            })
            .unwrap_or_default()
    }

    /// New prompt from N: against the head's New, sent once tomorrow at
    /// nine unless another preset is chosen.
    pub(crate) fn new_prompt(&mut self, cx: &mut Context<Self>) {
        self.new_prompt_for(self.new_node(cx), vec![], cx);
    }

    /// The same, on `node` to `targets`.
    fn new_prompt_for(&mut self, node: String, targets: Vec<Target>, cx: &mut Context<Self>) {
        let (page, host) = (cx.entity().downgrade(), self.host.clone());
        self.new_button.when_drawn(
            cx,
            move |spot, window, cx| {
                let _ = page.update(cx, |p, cx| p.open_new(&node, targets, spot, window, cx));
            },
            move |cx| {
                let words = "No new prompt: Operations was not drawn.";
                host.report(Status::failure(words), cx);
            },
        );
        cx.notify();
    }

    /// New prompt beside `spot` (the New pressed).
    pub(crate) fn new_prompt_at(
        &mut self,
        spot: Spot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let node = self.new_node(cx);
        self.open_new(&node, vec![], spot, window, cx);
    }

    fn open_new(
        &mut self,
        node: &str,
        targets: Vec<Target>,
        spot: Spot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut form = PromptForm::new(node, targets);
        // Once, at the next whole hour here: the nearest time that is not
        // already gone.
        let next = Zoned::now().with_time_zone(local()).round(
            jiff::ZonedRound::new()
                .smallest(jiff::Unit::Hour)
                .mode(jiff::RoundMode::Ceil),
        );
        if let Ok(next) = next {
            form.schedule = ScheduleForm::at_slot(&next);
        } else {
            form.schedule.mode = Mode::Once;
        }
        self.open(form, spot, window, cx);
    }

    /// The editor on a prompt, beside `spot`.
    pub(crate) fn edit(
        &mut self,
        node: &str,
        id: &str,
        spot: Spot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(prompt) = self.readings.prompt(node, id).cloned() {
            let form = PromptForm::edit(node, &prompt, self.readings.node_zone(node));
            self.open(form, spot, window, cx);
        }
    }

    /// Asks `node` to `save` draft `draft` of `editor`, which hears how it
    /// went: saved, the draft is done and the prompt is shown; refused, it
    /// stays as typed and says why. A copy is made first, then edited, so a
    /// retry after a refused edit edits that copy.
    pub(crate) fn save(
        &mut self,
        editor: WeakEntity<PromptEditor>,
        draft: DraftId,
        node: String,
        save: Save,
        cx: &mut Context<Self>,
    ) {
        let notice = match &save {
            Save::Edit(_) => "Prompt updated.",
            Save::Copy(..) => "Prompt duplicated, paused.",
            Save::Create(_) => "Prompt scheduled.",
        };
        let (at, saving) = (node.clone(), editor.clone());
        let done = move |page: &mut Self,
                         answer: Result<ScheduledPromptResult, String>,
                         cx: &mut Context<Self>| {
            match answer {
                Ok(saved) => {
                    // A new prompt goes on the node this one went on.
                    page.state.selected = Some((at.clone(), saved.scheduled_prompt.id.clone()));
                    let asks = page
                        .readings
                        .put(&at, saved.scheduled_prompt, Timestamp::now());
                    let _ = saving.update(cx, |e, cx| e.answered(draft, Ok(()), cx));
                    page.ask(asks, cx);
                    // The week shows it where it goes: no panel opens.
                    page.host.toast(notice, cx);
                }
                Err(e) => {
                    let _ = saving.update(cx, |editor, cx| editor.answered(draft, Err(e), cx));
                }
            }
            cx.notify();
        };
        match save {
            Save::Create(create) => self.change(
                &node,
                create,
                move |page, made, cx| done(page, made.map_err(|e| e.said("")), cx),
                cx,
            ),
            Save::Edit(mut edit) => {
                edit.reads = self.reads(&node);
                self.change(
                    &node,
                    edit,
                    move |page, edited, cx| done(page, edited.map_err(|e| e.said("")), cx),
                    cx,
                )
            }
            Save::Copy(copy, mut edit) => {
                let at = node.clone();
                self.change(
                    &node,
                    copy,
                    move |page, copied, cx| match copied {
                        Ok(copied) => {
                            let (id, name) =
                                (copied.scheduled_prompt.id, copied.scheduled_prompt.name);
                            let _ = editor.update(cx, |e, _| e.draft.copied(draft, &id));
                            page.read(&at, cx);
                            edit.id = id;
                            edit.reads = page.reads(&at);
                            page.change(
                                &at,
                                edit,
                                move |page, edited, cx| {
                                    done(
                                        page,
                                        edited.map_err(|e| {
                                            format!(
                                                "{name} is saved, paused. {}",
                                                e.said("Your changes were not saved")
                                            )
                                        }),
                                        cx,
                                    )
                                },
                                cx,
                            );
                        }
                        Err(e) => done(page, Err(e.said("")), cx),
                    },
                    cx,
                )
            }
        }
        cx.notify();
    }

    /// Pause, resume or send now.
    pub(crate) fn act(
        &mut self,
        node: &str,
        prompt: &ScheduledPrompt,
        act: Act,
        cx: &mut Context<Self>,
    ) {
        self.state.busy = true;
        self.state.error = None;
        self.panel_error = None;
        let (at, targets, on) = (node.to_string(), prompt.targets.len(), prompt.id.clone());
        let done = move |page: &mut Self,
                         answer: Result<(ScheduledPrompt, Option<SendEntry>), NotConfirmed>,
                         cx: &mut Context<Self>| {
            page.state.busy = false;
            let said = match answer {
                Ok((prompt, send)) => {
                    let asks = page.readings.put(&at, prompt, Timestamp::now());
                    page.ask(asks, cx);
                    Ok(match (act, &send) {
                        (Act::Send, Some(send)) => Scheduled::sent_words(send, targets),
                        (Act::Pause, _) => "Prompt paused.".into(),
                        _ => "Prompt resumed.".into(),
                    })
                }
                // Why it is held is said beside the prompt (the hold is
                // announced, so it reads again): not twice.
                Err(e)
                    if (e.not_done())
                        .is_some_and(|e| e.message.starts_with(ahjo_scheduled_contract::HELD)) =>
                {
                    let held = "Nothing was sent: the prompt is held.";
                    Err(Status::failure(held))
                }
                Err(e) => Err(Status::not_confirmed("", &e, &NodeId(at))),
            };
            page.say(&on, said, cx);
        };
        let (id, by) = (prompt.id.clone(), Some(USER.to_string()));
        let reads = self.reads(node);
        let prompt_only = |answer: Result<ScheduledPromptResult, NotConfirmed>| {
            answer.map(|done| (done.scheduled_prompt, None))
        };
        match act {
            Act::Send => self.change(
                node,
                ScheduledSend { id, by, reads },
                move |page, answer, cx| {
                    done(
                        page,
                        answer.map(|sent| (sent.scheduled_prompt, Some(sent.send))),
                        cx,
                    )
                },
                cx,
            ),
            Act::Pause => self.change(
                node,
                ScheduledPause { id, by, reads },
                move |page, answer, cx| done(page, prompt_only(answer), cx),
                cx,
            ),
            Act::Resume => self.change(
                node,
                ScheduledResume { id, by, reads },
                move |page, answer, cx| done(page, prompt_only(answer), cx),
                cx,
            ),
        }
        cx.notify();
    }

    /// Opens a form for a copy of the prompt, to change what should
    /// differ; the copy is saved, paused, only when the form is.
    pub(crate) fn duplicate(
        &mut self,
        node: &str,
        id: &str,
        spot: Spot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(prompt) = self.readings.prompt(node, id).cloned() else {
            return;
        };
        let form = PromptForm::duplicate(node, &prompt, self.readings.node_zone(node));
        self.open(form, spot, window, cx);
    }

    /// Opens `path` on `node` in Files in the window's panel, beside the
    /// week, at its line and column when it names them: a path in a
    /// prompt, a send's result or a timer's command. A refusal (no Files
    /// in this app) is said on the status line.
    pub(crate) fn open_path(
        &mut self,
        node: &str,
        path: &ahjo_app_kit::text::paths::Found,
        cx: &mut Context<Self>,
    ) {
        let node = ahjo_core::NodeId(node.to_string());
        let ask = match (path.line, path.column) {
            (Some(line), column) => ahjo_app_kit::Ask::Reveal {
                what: "path".into(),
                id: path.path.clone(),
                node: Some(node),
                part: Some(match column {
                    Some(column) => format!("{line}:{column}"),
                    None => line.to_string(),
                }),
                beside: true,
            },
            (None, _) => ahjo_app_kit::Ask::OpenPath {
                node,
                path: path.path.clone(),
                beside: true,
            },
        };
        if let Err(e) = self.host.ask(ask, cx) {
            self.host.report(Status::failure(e.message), cx);
        }
    }

    /// Says how an act on prompt `id` went: in its card while that is
    /// open on it, else in a toast, or on the status line when it failed.
    /// An answer for one prompt never shows on another's card.
    fn say(&mut self, id: &str, said: Result<String, Status>, cx: &mut Context<Self>) {
        let in_card = self.card.is_some() && self.chosen.as_ref().is_some_and(|k| k.id == id);
        match (in_card, said) {
            (true, Ok(notice)) => {
                self.state.notice = Some(notice);
                self.state.error = None;
            }
            (true, Err(e)) => self.state.error = Some(e.text),
            (false, Ok(notice)) => self.host.toast(&notice, cx),
            // Done from the panel, it is said there.
            (false, Err(e)) if self.host.panel_shows(PANEL, cx) => self.panel_error = Some(e.text),
            (false, Err(e)) => self.host.report(e, cx),
        }
        cx.notify();
    }

    /// Deletes the prompt; the menu that offers it has asked twice.
    pub(crate) fn delete(&mut self, node: &str, id: &str, cx: &mut Context<Self>) {
        if self.state.busy {
            return;
        }
        self.state.busy = true;
        self.state.error = None;
        self.panel_error = None;
        let (at, gone) = (node.to_string(), id.to_string());
        self.change(
            node,
            ScheduledDelete { id: id.to_string() },
            move |page, answer, cx| {
                page.state.busy = false;
                if answer.is_ok() {
                    let beside = page.panel.as_ref().map(|p| p.read(cx).editor.clone());
                    for editor in beside.into_iter().chain([page.editor.clone()]) {
                        editor.update(cx, |e, cx| e.deleted(&gone, cx));
                    }
                    if page.chosen.as_ref().is_some_and(|k| k.id == gone) {
                        page.close_card(cx);
                    }
                    let asks = page.readings.remove(&at, &gone, Timestamp::now());
                    page.ask(asks, cx);
                }
                let said = answer
                    .map(|_| "Prompt deleted.".to_string())
                    .map_err(|e| Status::not_confirmed("Not deleted", &e, &NodeId(at)));
                page.say(&gone, said, cx);
            },
            cx,
        );
        cx.notify();
    }
}

/// Which of an operation's times its card was opened from: a send or a
/// timer's start (its start), or a band's day (the day's first instant).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pressed {
    At(Timestamp),
    Day(Timestamp),
}

/// What a timer's failure logged last, as its card shows it.
pub(crate) struct FailureLog {
    /// When the activation that failed started, Unix ms.
    pub start: u64,
    /// Its lines, oldest first, or why they are not known; None while they
    /// are read.
    pub lines: Option<Result<Vec<String>, String>>,
}

/// How many of a failure's last lines its card shows.
const FAILURE_LINES: usize = 20;

/// The failure a card opened from `pressed` is about: the start pressed
/// when that failed, the newest of a pressed day, else the timer's newest.
fn failure_of(timer: &HostTimer, pressed: Option<Pressed>) -> Option<&HostTimerActivation> {
    let ms = |at: Timestamp| at.as_millisecond() as u64;
    timer
        .days
        .iter()
        .filter(|d| !matches!(pressed, Some(Pressed::Day(day)) if ms(day) != d.start))
        .flat_map(|d| &d.activations)
        .filter(|a| a.result == HostTimerResult::Failed)
        .filter(|a| !matches!(pressed, Some(Pressed::At(at)) if ms(at) != a.start))
        .max_by_key(|a| a.start)
}

/// What a prompt's head offers to do to it now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Send,
    Pause,
    Resume,
}

/// This computer's zone, which the week is drawn in.
pub(crate) fn local() -> jiff::tz::TimeZone {
    ahjo_core::zone::named(&crate::form::local_zone()).unwrap_or_else(jiff::tz::TimeZone::system)
}

/// The week now is in.
pub(crate) fn this_week() -> Days {
    Days::week_of(Timestamp::now(), local())
}

/// How far through its day now is.
fn now_fraction() -> f32 {
    this_week().time_of_day(Timestamp::now())
}

/// `reads` for a node that can do `capable`: changed sends where it gives
/// them, nothing (which every node knows) where not.
fn reads(capable: Capable) -> Option<Vec<String>> {
    capable
        .reads_changes
        .then(|| vec![CHANGED_SENDS.to_string()])
}
