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
use jiff::{Timestamp, Zoned};

use crate::draft::{DraftId, Editor};
use crate::editor::target_of;
use crate::form::{Mode, PromptForm, ScheduleForm};
use crate::page::{ScheduledPage, local};
use crate::quick::Quick;

/// The editor's text fields.
pub(crate) struct Fields {
    pub prompt: Entity<TextField>,
    /// Who the prompt goes to: the kit's finder over the sessions.
    pub send_to: Entity<Finder>,
    pub every: Entity<TextField>,
    pub time: Entity<TextField>,
    pub date: Entity<TextField>,
    pub day: Entity<TextField>,
    pub cron: Entity<TextField>,
}

#[derive(Clone, Copy)]
enum Field {
    Prompt,
    Every,
    Time,
    Date,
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

/// Where an editor stands, which decides how it asks when to send.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    /// Beside the time pressed on the week, whose day it takes.
    Popup,
    /// In the panel: no time was pressed, so the quick times come first.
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
    /// The quick time chosen, which moves with the clock until it is saved;
    /// none while the time is picked by hand.
    pub quick: Option<Quick>,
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
        let mut make = |which: Field, placeholder: &str, prose: bool| {
            let f = cx.new(|cx| {
                let f = TextField::new(cx, placeholder);
                if prose { f.prose() } else { f }
            });
            cx.subscribe_in(&f, window, move |editor, f, ev, window, cx| match ev {
                FieldEvent::Changed => {
                    let text = f.read(cx).text.clone();
                    editor.draft.change(|form| match which {
                        Field::Prompt => form.prompt = text,
                        Field::Every => form.schedule.every_value = text,
                        Field::Time => form.schedule.time = text,
                        Field::Date => form.schedule.date = text,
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
                _ => {}
            })
            .detach();
            f
        };
        let fields = Fields {
            prompt: make(Field::Prompt, "What should they be told?", true),
            send_to,
            every: make(Field::Every, "30", false),
            time: make(Field::Time, "HH:MM", false),
            date: make(Field::Date, "YYYY-MM-DD", false),
            day: make(Field::Day, "1", false),
            cron: make(Field::Cron, "minute hour day month weekday", false),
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
            &f.date,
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

    /// The quick time chosen, or a time to be picked by hand, which starts
    /// from the one that was.
    pub fn choose_quick(&mut self, quick: Option<Quick>, cx: &mut Context<Self>) {
        if !self.set_quick(quick) {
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

    /// The draft goes at `quick`, or at a time picked by hand from the one
    /// it had. False where `quick` has no time now, and nothing changed.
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

    fn schedule_at(&self, quick: Quick) -> Option<ScheduleForm> {
        let now = Zoned::now().with_time_zone(local());
        Some(ScheduleForm::at_slot(&quick.at(&now, self.reset)?))
    }

    /// In an hour moves on with the clock. Every other quick time stays the
    /// one that was chosen: where its button now means another time, or is
    /// gone, the draft keeps its time as one picked by hand. So no prompt
    /// goes at a time its user was not shown.
    pub fn keep_quick(&mut self) {
        let Some(quick) = self.quick else {
            return;
        };
        if quick == Quick::InHour {
            self.set_quick(Some(quick));
        } else if self.schedule_at(quick).as_ref() != self.draft.form().map(|f| &f.schedule) {
            self.quick = None;
        }
    }

    /// Saves the draft: the page asks the node, and tells this editor how
    /// it went ([`PromptEditor::answered`]).
    pub fn save(&mut self, cx: &mut Context<Self>) {
        self.keep_quick();
        if let Some((draft, node, save)) = self.draft.submit() {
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
            (fields.time.clone(), f.schedule.time.clone()),
            (fields.date.clone(), f.schedule.date.clone()),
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
            Mode::Once if self.place == Place::Panel => match self.quick {
                Some(_) => vec![],
                None => vec![&fields.date, &fields.time],
            },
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
