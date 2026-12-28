//! The editor as a thing of its own: its fields, its one draft and what is
//! done in them. Operations has one in its popup and the panel another, so
//! a draft in one never takes the place of a draft in the other. How it
//! looks is in [`crate::editor`]; the node is asked by the page, which
//! keeps what the nodes answered.

use ahjo_app_kit::Host;
use ahjo_app_kit::hub::now_ms;
use ahjo_app_kit::widgets::field::{self, FieldEvent, TextField};
use ahjo_app_kit::widgets::finder::{Finder, FinderEvent};
use ahjo_scheduled_contract::Target;
use ahjo_terminals_contract::SessionList;
use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, WeakEntity, Window,
};
use jiff::Timestamp;

use crate::draft::{DraftId, Editor};
use crate::editor::target_of;
use crate::form::{Mode, PromptForm, ScheduleForm};
use crate::page::ScheduledPage;
use crate::quick::Quick;
use crate::tokens::{CRON_TEXT, TIME_TEXT};

/// The editor's text fields.
pub(crate) struct Fields {
    pub prompt: Entity<TextField>,
    /// Who the prompt goes to: the kit's finder over the sessions.
    pub send_to: Entity<Finder>,
    pub every: Entity<TextField>,
    pub time: Entity<TextField>,
    pub day: Entity<TextField>,
    pub cron: Entity<TextField>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Prompt,
    Every,
    Time,
    Day,
    Cron,
}

/// A session a prompt may send to, as a node's terminals list it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Session {
    /// The server's id for it (tmux's `$3`): what a prompt's target was
    /// chosen as.
    pub id: String,
    pub name: String,
    pub user: Option<String>,
}

impl Session {
    pub fn target(&self) -> Target {
        Target {
            session_name: self.name.clone(),
            unix_user: self.user.clone().unwrap_or_default(),
        }
    }
}

/// Where an editor stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    /// Beside the time pressed on the week, in the popup's frame.
    Popup,
    /// In the panel, as a card, for the session in front.
    Panel,
}

/// A draft is done: saved, or its prompt deleted.
pub(crate) struct Done(pub DraftId);

pub(crate) struct PromptEditor {
    pub host: Host,
    page: WeakEntity<ScheduledPage>,
    /// The sessions the Sessions page hears, across nodes.
    pub sessions: Option<Entity<SessionList>>,
    pub fields: Fields,
    pub draft: Editor,
    pub place: Place,
    /// The quick time the draft goes at; none once a time is typed. In an
    /// hour moves on with the clock ([`PromptEditor::keep_time`]).
    pub quick: Option<Quick>,
    /// Repeat was pressed: its choices are shown while it goes once too.
    pub is_repeat_open: bool,
    /// How far the wheel turned over the time since its last step.
    wheel: f32,
    /// When the limit of the draft's session resets, as the panel read it.
    pub reset: Option<Timestamp>,
}

impl EventEmitter<Done> for PromptEditor {}

impl PromptEditor {
    pub fn new(
        host: Host,
        page: WeakEntity<ScheduledPage>,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let send_to = {
            let finder = cx.new(|cx| {
                Finder::new("send-to", "to which session?", cx)
                    .several()
                    .typed_only()
                    .rows(6)
            });
            cx.subscribe_in(&finder, window, |editor, finder, ev, window, cx| {
                editor.sent_to(finder, ev, window, cx)
            })
            .detach();
            let query = finder.read(cx).query.clone();
            // Ctrl+Enter saves from here too, as from every field.
            cx.subscribe(&query, |editor, _, ev: &FieldEvent, cx| {
                if *ev == FieldEvent::SubmitAlt {
                    editor.save(cx);
                }
            })
            .detach();
            finder
        };
        let mut make = |which: Field, placeholder: &str| {
            let f = cx.new(|cx| {
                // The card draws the field's edge and its focus.
                let f = TextField::new(cx, placeholder).bare();
                match which {
                    Field::Prompt => f.prose(),
                    Field::Time | Field::Every => f.text_size(TIME_TEXT),
                    Field::Cron => f.text_size(CRON_TEXT),
                    Field::Day => f,
                }
            });
            cx.subscribe_in(&f, window, move |editor, f, ev, window, cx| match ev {
                FieldEvent::Changed => {
                    let text = f.read(cx).text.clone();
                    if which == Field::Time {
                        editor.quick = None;
                    }
                    editor.draft.change(|form| match which {
                        Field::Prompt => form.prompt = text,
                        Field::Every => form.schedule.every_value = text,
                        Field::Time => form.schedule.type_time(&text, Timestamp::now()),
                        Field::Day => form.schedule.day_of_month = text.trim().parse().unwrap_or(0),
                        Field::Cron => form.schedule.cron = text,
                    });
                    cx.notify();
                }
                // Ctrl+Enter saves from any field; Enter does from the
                // one-line ones.
                FieldEvent::SubmitAlt | FieldEvent::Submit => editor.save(cx),
                FieldEvent::Tab => editor.step_field(f, false, window, cx),
                FieldEvent::TabBack => editor.step_field(f, true, window, cx),
                // Come to by a click too, what is typed replaces it.
                FieldEvent::Focused if which == Field::Time => {
                    f.update(cx, |f, cx| f.select_everything(cx))
                }
                FieldEvent::Up if which == Field::Time => editor.step_time(true, true, cx),
                FieldEvent::Down if which == Field::Time => editor.step_time(false, true, cx),
                _ => {}
            })
            .detach();
            f
        };
        let fields = Fields {
            prompt: make(Field::Prompt, "What should they be told?"),
            send_to,
            every: make(Field::Every, "30"),
            time: make(Field::Time, "9:00"),
            day: make(Field::Day, "1"),
            cron: make(Field::Cron, "minute hour day month weekday"),
        };
        let sessions = host.model::<SessionList>(cx);
        if let Some(sessions) = &sessions {
            cx.observe(sessions, |_, _, cx| cx.notify()).detach();
        }
        PromptEditor {
            host,
            page,
            sessions,
            fields,
            draft: Editor::new(place == Place::Panel),
            place,
            quick: None,
            is_repeat_open: false,
            wheel: 0.,
            reset: None,
        }
    }

    pub fn is_open(&self) -> bool {
        self.draft.is_open()
    }

    /// The prompt's field, where the keyboard goes as it opens.
    pub fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.fields.prompt.focus_handle(cx)
    }

    /// Whether one of its fields has the keyboard.
    pub fn has_keys(&self, window: &Window, cx: &App) -> bool {
        let f = &self.fields;
        [
            &f.prompt,
            &f.every,
            &f.time,
            &f.day,
            &f.cron,
            &f.send_to.read(cx).query,
        ]
        .iter()
        .any(|field| field.read(cx).is_focused(window))
    }

    /// Opens `form`, sent at `quick` when one is given, in place of the
    /// draft open now if that may be left ([`Editor::open`]).
    pub fn open(
        &mut self,
        form: PromptForm,
        quick: Option<Quick>,
        cx: &mut Context<Self>,
    ) -> Option<(DraftId, Option<DraftId>)> {
        cx.notify();
        let opened = self.draft.open(form, now_ms())?;
        self.is_repeat_open = false;
        self.set_quick(quick);
        self.fill(cx);
        Some(opened)
    }

    pub fn may_leave(&mut self, cx: &mut Context<Self>) -> bool {
        cx.notify();
        self.draft.may_leave(now_ms())
    }

    /// The draft let go by its Cancel, which asks as leaving does.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.may_leave(cx)
            && let Some(id) = self.draft.draft.take().map(|d| d.id)
        {
            cx.emit(Done(id));
        }
    }

    /// The draft holds something of the user's: written words, an edit
    /// begun, or a save on its way.
    pub fn is_held(&self) -> bool {
        self.draft.is_held()
    }

    /// A draft nothing was written in yet is for `targets` on `node` now.
    pub fn aim(&mut self, node: &str, targets: Vec<Target>, cx: &mut Context<Self>) {
        self.draft.adjust(|form| {
            form.node = node.into();
            form.targets = targets;
        });
        // The reset was the other session's.
        if self.quick == Some(Quick::Reset) {
            self.set_quick(Some(Quick::InHour));
        }
        cx.notify();
    }

    /// A quick time chosen: the draft goes then.
    pub fn choose_quick(&mut self, quick: Quick, cx: &mut Context<Self>) {
        if !self.set_quick(Some(quick)) {
            self.draft
                .say("That time has passed. Choose another.".into());
            cx.notify();
            return;
        }
        // An edit is changed by it; a new prompt is still unwritten.
        if self.draft.form().is_some_and(|f| f.id.is_some()) {
            self.draft.change(|_| {});
        }
        self.fill(cx);
        cx.notify();
    }

    /// The draft goes at `quick`, or at the time it has. False where
    /// `quick` has no time now, and nothing changed.
    fn set_quick(&mut self, quick: Option<Quick>) -> bool {
        if let Some(quick) = quick {
            let Some(schedule) = self.schedule_at(quick) else {
                return false;
            };
            self.draft.adjust(|form| form.schedule = schedule);
        }
        self.quick = quick;
        true
    }

    /// The draft's schedule sent once at `quick`, on the clock its times
    /// are read on.
    fn schedule_at(&self, quick: Quick) -> Option<ScheduleForm> {
        let mut schedule = self.draft.form()?.schedule.clone();
        let now = schedule.clock(Timestamp::now());
        schedule.set_once(quick.at(&now, self.reset)?.datetime());
        Some(schedule)
    }

    /// In an hour moves on with the clock. Every other quick time stays the
    /// one that was chosen: where its button now means another time, or is
    /// gone, the draft keeps its time as one typed. So no prompt goes at a
    /// time its user was not shown.
    fn keep_quick(&mut self) {
        let Some(quick) = self.quick else {
            return;
        };
        if quick == Quick::InHour {
            self.set_quick(Some(quick));
        } else if self.schedule_at(quick).as_ref() != self.draft.form().map(|f| &f.schedule) {
            self.quick = None;
        }
    }

    /// Brings the time up to the clock, and writes it in its field while
    /// nobody is typing there. What could not be read stays as typed.
    pub fn keep_time(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.keep_quick();
        let Some(schedule) = self.draft.form().map(|f| &f.schedule) else {
            return;
        };
        let time = &self.fields.time;
        let is_typed = time.read(cx).is_focused(window) && self.quick.is_none();
        if schedule.unread.is_none() && !is_typed {
            let shown = schedule.time_shown(Timestamp::now());
            self.write_time(&shown, window, cx);
        }
    }

    fn write_time(&self, shown: &str, window: &Window, cx: &mut Context<Self>) {
        let time = &self.fields.time;
        if time.read(cx).text != shown {
            // Selected where the keyboard is, so typing replaces it.
            let select = time.read(cx).is_focused(window);
            time.update(cx, |f, cx| f.set(shown, select, cx));
        }
    }

    /// The time a quarter on, or back; `select`ed where the keyboard did it,
    /// so that typing replaces it.
    fn step_time(&mut self, later: bool, select: bool, cx: &mut Context<Self>) {
        let now = Timestamp::now();
        let Some(mut schedule) = self.draft.form().map(|f| f.schedule.clone()) else {
            return;
        };
        if !schedule.step_time(later, now) {
            return;
        }
        let shown = schedule.time_shown(now);
        self.quick = None;
        self.draft.change(|f| f.schedule = schedule);
        self.fields
            .time
            .update(cx, |f, cx| f.set(&shown, select, cx));
        cx.notify();
    }

    /// The wheel turned over the time, `lines` up or down: a quarter for
    /// each line, which a touchpad reaches by small moves.
    pub fn turn_time(&mut self, lines: f32, cx: &mut Context<Self>) {
        self.wheel += lines;
        // One turn of a wheel is several lines, and one quarter.
        if self.wheel.abs() >= 1. {
            let later = self.wheel > 0.;
            self.wheel = 0.;
            self.step_time(later, false, cx);
        }
    }

    /// A Repeat choice made: the form takes its days from the day it had,
    /// and the fields follow.
    pub fn repeat(&mut self, mode: Mode, cx: &mut Context<Self>) {
        let now = Timestamp::now();
        self.quick = None;
        let typed = self.fields.time.read(cx).text.clone();
        self.draft.change(|f| {
            f.choose(mode, now);
            // What one choice could not read, another may.
            if f.schedule.unread.is_some() {
                f.schedule.type_time(&typed, now);
            }
        });
        if let Some(f) = self.draft.form() {
            let pairs = [
                (self.fields.day.clone(), f.schedule.day_of_month.to_string()),
                (self.fields.cron.clone(), f.schedule.cron.clone()),
            ];
            for (field, text) in pairs {
                field.update(cx, |f, cx| f.set(&text, false, cx));
            }
        }
        cx.notify();
    }

    /// Saves the draft: the page asks the node, and tells this editor how
    /// it went ([`PromptEditor::answered`]).
    pub fn save(&mut self, cx: &mut Context<Self>) {
        self.keep_quick();
        if let Some((draft, node, save)) = self.draft.submit(Timestamp::now()) {
            let me = cx.entity().downgrade();
            let _ = self
                .page
                .update(cx, |page, cx| page.save(me, draft, node, save, cx));
        }
        cx.notify();
    }

    /// The node's answer to draft `id`'s save ([`Editor::answered`]).
    pub fn answered(&mut self, id: DraftId, answer: Result<(), String>, cx: &mut Context<Self>) {
        if self.draft.answered(id, answer) {
            cx.emit(Done(id));
        }
        cx.notify();
    }

    /// `prompt` is gone, and a draft editing it with it.
    pub fn deleted(&mut self, prompt: &str, cx: &mut Context<Self>) {
        if let Some(id) = self.draft.deleted(prompt) {
            cx.emit(Done(id));
        }
        cx.notify();
    }

    /// The sessions on `node` a prompt may send to, by name.
    pub fn sessions_on(&self, node: &str, cx: &App) -> Vec<Session> {
        sessions_on(self.sessions.as_ref(), node, cx)
    }

    /// Whether sessions are looked for here: in the panel only while none
    /// is chosen, as it starts from the one in front.
    pub fn has_finder(&self, form: &PromptForm) -> bool {
        self.place == Place::Popup || form.targets.is_empty()
    }

    /// Fills the fields from the form just opened.
    fn fill(&mut self, cx: &mut Context<Self>) {
        let Some(f) = self.draft.form() else {
            return;
        };
        let fields = &self.fields;
        let pairs = [
            (fields.prompt.clone(), f.prompt.clone()),
            (fields.every.clone(), f.schedule.every_value.clone()),
            (fields.time.clone(), f.schedule.time_shown(Timestamp::now())),
            (fields.day.clone(), f.schedule.day_of_month.to_string()),
            (fields.cron.clone(), f.schedule.cron.clone()),
        ];
        for (field, text) in pairs {
            field.update(cx, |f, cx| f.set(&text, false, cx));
        }
    }

    /// Tab goes on to the form's next field and Shift+Tab to the one
    /// before, round the ones shown: the prompt, the sessions, then what
    /// the chosen schedule asks for.
    fn step_field(
        &mut self,
        from: &Entity<TextField>,
        back: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = self.draft.form() else {
            return;
        };
        let fields = &self.fields;
        let sessions = fields.send_to.read(cx).query.clone();
        let mut order = vec![&fields.prompt];
        if self.has_finder(form) {
            order.push(&sessions);
        }
        order.extend(match form.schedule.mode {
            Mode::Every => vec![&fields.every],
            Mode::Once | Mode::Daily | Mode::Weekdays | Mode::Weekly => vec![&fields.time],
            Mode::Monthly => vec![&fields.time, &fields.day],
            Mode::Cron => vec![&fields.cron],
        });
        let at = order.iter().position(|f| *f == from).unwrap_or(0);
        let step = if back { order.len() - 1 } else { 1 };
        let to = order[(at + step) % order.len()];
        if *to == sessions {
            ahjo_app_kit::widgets::finder::focus(&fields.send_to, window, cx);
            return;
        }
        field::focus(to, window, cx);
        if *to == fields.prompt {
            return;
        }
        // A short value is selected, so typing replaces it; a prompt is
        // gone back to for a word of it.
        to.update(cx, |f, cx| {
            let text = f.text.clone();
            f.set(&text, true, cx);
        });
    }

    /// What the user did in the sessions' finder: a session taken or
    /// marked is added, or let go when it was chosen; done there, the
    /// keyboard goes on to the next field, or back to the one before.
    fn sent_to(
        &mut self,
        finder: &Entity<Finder>,
        ev: &FinderEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ids: Vec<gpui::SharedString> = match ev {
            FinderEvent::Take(id) | FinderEvent::Mark(id) => vec![id.clone()],
            FinderEvent::MarkAll(ids) => ids.clone(),
            FinderEvent::Leave | FinderEvent::Back => {
                let from = finder.read(cx).query.clone();
                self.step_field(&from, matches!(ev, FinderEvent::Back), window, cx);
                return;
            }
        };
        for id in ids {
            if let Some((node, target)) = target_of(&id) {
                self.pick(&node, &target, cx);
            }
        }
        if matches!(ev, FinderEvent::Take(_)) {
            finder.update(cx, |f, cx| f.clear(cx));
        }
    }

    /// Adds or removes a session as a target. A session of another node
    /// moves a new prompt there, with its sessions; an edited prompt stays on
    /// its node.
    pub fn pick(&mut self, node: &str, target: &Target, cx: &mut Context<Self>) {
        let target = target.clone();
        let Some(form) = self.draft.form() else {
            return;
        };
        if form.node != node {
            if form.id.is_some() {
                let named = self.host.node_name(&form.node.clone(), cx);
                self.draft.say(format!(
                    "This prompt is kept on {named}; its sessions are there."
                ));
                cx.notify();
                return;
            }
            let moved = !form.targets.is_empty();
            self.draft.change(|f| {
                f.node = node.to_string();
                f.targets = vec![target];
            });
            if moved {
                let named = self.host.node_name(node, cx);
                self.draft.say(format!(
                    "A prompt sends into one node's sessions: now {named}."
                ));
            }
            cx.notify();
            return;
        }
        self.draft.change(|f| f.toggle(target));
        cx.notify();
    }
}

/// The sessions on `node` a prompt may send to, by name.
pub(crate) fn sessions_on(
    list: Option<&Entity<SessionList>>,
    node: &str,
    cx: &App,
) -> Vec<Session> {
    let Some(list) = list else {
        return vec![];
    };
    let mut sessions: Vec<Session> = list
        .read(cx)
        .sessions
        .iter()
        .filter(|s| s.node == node)
        .map(|s| Session {
            id: s.id.clone(),
            name: s.name.clone(),
            user: s.user.clone(),
        })
        .collect();
    sessions.sort_by(|a, b| a.name.cmp(&b.name));
    sessions
}
