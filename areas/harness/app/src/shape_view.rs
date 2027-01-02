//! The Agent view: what an agent started in a folder gets. The list picks
//! the folder (a typed path, the running sessions' folders, the recent
//! ones); the detail draws the agent's anatomy on the left (what it reads
//! at the start and later, the skills it sees, its hooks, settings and
//! servers) and on the right the one part opened, read or edited in place.

use crate::shape_state::{self as sh, Load, Pick, Shape};
use crate::{HarnessPage, tokens};
use ahjo_app_kit::column::Column;
use ahjo_app_kit::frame::Status;
use ahjo_app_kit::menu::MenuRow;
use ahjo_app_kit::popup::OpensPopup;
use ahjo_app_kit::theme::{Theme, size, theme};
use ahjo_app_kit::widgets::code::{Code, CodeEvent};
use ahjo_app_kit::widgets::field::{FieldEvent, TextField};
use ahjo_app_kit::widgets::kit::{self, Kind};
use ahjo_app_kit::widgets::{fit, markdown, pane, syntax};
use ahjo_core::NodeId;
use ahjo_core::unanswered::{NotConfirmed, UNANSWERED, UNREACHABLE};
use ahjo_harness_contract::commands::{
    AtNode, CreateHook, DeleteHook, EditHook, EditSetting, HookEdited, ReadFile, ShowShape,
    SwitchHook,
};
use gpui::{
    AnyElement, AppContext, Context, Div, Entity, Hsla, MouseButton, SharedString, Stateful,
    Window, div, prelude::*, px, relative,
};
use serde_json::Value;

/// The entities the Agent and Skills views type into, made once.
pub(crate) struct Inputs {
    pub folder: Entity<TextField>,
    pub reader: Entity<Code>,
    pub event: Entity<TextField>,
    pub matcher: Entity<TextField>,
    pub command: Entity<TextField>,
    pub timeout: Entity<TextField>,
    pub key: Entity<TextField>,
    pub value: Entity<TextField>,
    pub find: Entity<TextField>,
}

/// The list of the Harness page, as wide on Agent as on Skills.
pub(crate) const SHAPE_LIST: Column = Column::list("harness", size::LIST);

impl Inputs {
    pub fn new(window: &mut Window, cx: &mut Context<HarnessPage>) -> Self {
        let folder = cx.new(|cx| TextField::new(cx, "Folder, such as ~/project"));
        cx.subscribe_in(&folder, window, |page, field, event, _, cx| {
            if let FieldEvent::Submit = event {
                let dir = field.read(cx).text.trim().to_owned();
                if !dir.is_empty() {
                    page.shape_open(None, dir, None, cx);
                }
            }
        })
        .detach();
        // Instructions are prose with long lines: the editor wraps them, as
        // the Files editor does by default.
        let reader = cx.new(|cx| {
            let mut c = Code::new(cx);
            c.set_wrap(true, cx);
            c
        });
        cx.subscribe_in(&reader, window, |page, _, event, window, cx| match event {
            CodeEvent::Save => page.file_save(cx),
            CodeEvent::Escape => page.file_discard(window, cx),
            CodeEvent::Changed | CodeEvent::Moved => {}
        })
        .detach();
        let field = |cx: &mut Context<HarnessPage>, hint: &str| {
            let hint = hint.to_owned();
            cx.new(move |cx| TextField::new(cx, &hint))
        };
        let find = field(cx, "Find a skill");
        cx.subscribe_in(&find, window, |_, _, event, _, cx| {
            if let FieldEvent::Changed = event {
                cx.notify();
            }
        })
        .detach();
        let inputs = Self {
            folder,
            reader,
            event: field(cx, "PreToolUse"),
            matcher: field(cx, "Every one, or a tool such as Bash"),
            command: field(cx, "The command it runs"),
            timeout: field(cx, "Seconds, or the harness's own"),
            key: field(cx, "permissions.defaultMode"),
            value: field(cx, "A value, as words or JSON"),
            find,
        };
        let i = &inputs;
        form_keys(
            &[&i.event, &i.matcher, &i.command, &i.timeout],
            HarnessPage::hook_save,
            window,
            cx,
        );
        form_keys(&[&i.key, &i.value], HarnessPage::setting_save, window, cx);
        inputs
    }
}

/// Enter in any of a form's `fields` saves it, and Ctrl+Enter where Enter
/// starts a new line; Tab and Shift+Tab go to the
/// next and the one before, in the order given.
pub(crate) fn form_keys<P: 'static>(
    fields: &[&Entity<TextField>],
    save: fn(&mut P, &mut Context<P>),
    window: &mut Window,
    cx: &mut Context<P>,
) {
    let len = fields.len();
    for (n, field) in fields.iter().enumerate() {
        let next = fields[(n + 1) % len].clone();
        let before = fields[(n + len - 1) % len].clone();
        cx.subscribe_in(*field, window, move |page, _, event, window, cx| {
            let to = match event {
                FieldEvent::Submit | FieldEvent::SubmitAlt => return save(page, cx),
                FieldEvent::Tab => &next,
                FieldEvent::TabBack => &before,
                _ => return,
            };
            ahjo_app_kit::widgets::field::focus(to, window, cx);
        })
        .detach();
    }
}

/// What the head offers beside the folder's name.
#[derive(Clone, Copy)]
pub(crate) enum HeadAct {
    Harness(&'static str),
    Refresh,
}

impl HeadAct {
    fn words(self) -> &'static str {
        match self {
            HeadAct::Harness(id) => sh::harness(id).map_or(id, |h| h.name),
            HeadAct::Refresh => "Refresh",
        }
    }
}

/// A value as typed: JSON when it reads as JSON, otherwise the words.
fn typed(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_owned()))
}

/// The files a new hook can go in: settings files for Claude Code,
/// `hooks.json` files for Codex; the user's own and the project's,
/// never the managed ones, and none for a harness that is only shown.
pub(crate) fn hook_files(shape: &Shape) -> Vec<String> {
    if !sh::edits(&shape.harness) {
        return vec![];
    }
    shape
        .files
        .iter()
        .filter(|f| f.hooks && f.origin != sh::Origin::Managed)
        .map(|f| f.path.clone())
        .collect()
}

/// The files a setting can go in; none for a harness that is only shown.
pub(crate) fn setting_files(shape: &Shape) -> Vec<String> {
    if !sh::edits(&shape.harness) {
        return vec![];
    }
    shape
        .files
        .iter()
        .filter(|f| f.origin != sh::Origin::Managed && !f.path.ends_with("hooks.json"))
        .filter(|f| f.path.ends_with(".json") || f.path.ends_with(".toml"))
        .map(|f| f.path.clone())
        .collect()
}

/// How much room a column of the page has for its parts.
#[derive(Clone, Copy, PartialEq)]
enum Fit {
    /// A row's parts stand side by side.
    Wide,
    /// They stand one under the other, and words wrap.
    Narrow,
}

impl Fit {
    fn of(width: f32, least: f32) -> Fit {
        if width < least {
            Fit::Narrow
        } else {
            Fit::Wide
        }
    }

    fn narrow(self) -> bool {
        self == Fit::Narrow
    }

    /// The room at the column's sides.
    fn pad(self) -> f32 {
        match self {
            Fit::Wide => size::PAD,
            Fit::Narrow => size::HEAD_PAD,
        }
    }

    /// A section's title, or `short` where the whole has no room.
    fn title(self, whole: &'static str, short: &'static str) -> &'static str {
        match self {
            Fit::Wide => whole,
            Fit::Narrow => short,
        }
    }

    /// A named line: the name above its value where it has no room beside it.
    fn line(self, t: &Theme, name: impl Into<SharedString>, value: impl IntoElement) -> Div {
        match self {
            Fit::Wide => pane::line(t, name, value),
            Fit::Narrow => div()
                .flex()
                .flex_col()
                .child(div().text_color(t.text2).child(name.into()))
                .child(value),
        }
    }

    /// A section's head: its title, and what it offers beside it, or under it.
    fn head(self, t: &Theme, title: &'static str) -> Div {
        div()
            .flex()
            .items_center()
            .justify_between()
            .when(self.narrow(), |d| d.flex_wrap())
            .child(kit::group_label(t, title))
    }

    /// A row's one line of words: cut short, or whole on as many as it takes.
    fn cell(self, text: impl Into<SharedString>) -> Div {
        match self {
            Fit::Wide => pane::cell(text),
            Fit::Narrow => div().w_full().whitespace_normal().child(text.into()),
        }
    }
}

/// What holds for the agent besides its files: each fact, what it rests on
/// and how it is known.
fn facts(t: &Theme, shape: &Shape, fit: Fit) -> Div {
    let mut section = pane::section(t, "What it starts with");
    for (n, f) in shape.facts.iter().enumerate() {
        let known = match f.basis {
            sh::Basis::Observed => "seen in a run",
            sh::Basis::Inferred => "from its rules",
            sh::Basis::Unknown => "cannot be known",
        };
        let value = f.value.clone().unwrap_or_else(|| known.to_owned());
        let mut rests = vec![sh::short(&f.from, shape.root.as_deref(), &shape.home_dir)];
        rests.extend(f.value.is_some().then(|| known.to_owned()));
        rests.extend(sh::held(None, &f.modes));
        rests.extend(f.why.clone());
        section = section.child(
            fit.line(
                t,
                f.about.clone(),
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .when(f.value.is_none(), |d| d.text_color(t.text2))
                            .child(value),
                    )
                    .child(kit::note(t, rests.join(" · "), Some(t.dim))),
            )
            .debug_selector(move || format!("shape-fact-{n}")),
        );
    }
    section
}

/// What a hook's row is known by: its file and its place there, as two files
/// may hook one event, and one file may name two hooks at one place.
fn hook_id(h: &sh::Hook, shape: &Shape) -> String {
    let file = sh::short(&h.file, shape.root.as_deref(), &shape.home_dir);
    let at = &h.at;
    let name = (at.name.as_ref()).map_or_else(String::new, |name| format!("-{name}"));
    let off = if at.parked { "-off" } else { "" };
    format!(
        "shape-hook-{file}{name}-{}-{}-{}{off}",
        at.event, at.group, at.index
    )
}

/// A hook of a harness that is only shown, line by line.
fn hook_lines(h: &sh::Hook) -> Vec<(&'static str, String)> {
    let mut lines = vec![("In", h.file.clone()), ("When", h.event.clone())];
    lines.extend(h.matcher.clone().map(|m| ("Matching", m)));
    lines.push(("Run", h.run.clone()));
    lines.extend(h.timeout.map(|s| ("Timeout", format!("{s} s"))));
    lines.push(("On", if h.on { "yes" } else { "no" }.into()));
    lines.extend(sh::why(h.note.as_deref(), h.basis, &h.modes).map(|w| ("Note", w)));
    lines
}

/// As [`hook_lines`], for a setting.
fn setting_lines(s: &sh::Setting) -> Vec<(&'static str, String)> {
    let mut lines = vec![
        ("In", s.file.clone()),
        ("Key", s.key.clone()),
        ("Value", sh::value_words(&s.value)),
    ];
    if s.overridden {
        lines.push(("Wins", "no: a file read later sets it again".into()));
    }
    lines.extend(sh::why(s.why.as_deref(), s.basis, &s.modes).map(|w| ("Note", w)));
    lines
}

impl HarnessPage {
    /// Shows what an agent started in `dir` gets, by `harness` (the one
    /// shown, unless named), asking `node` (the first, unless named).
    pub(crate) fn shape_open(
        &mut self,
        node: Option<String>,
        dir: String,
        harness: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let v = &mut self.shape;
        let node = node
            .or_else(|| (!v.node.is_empty()).then(|| v.node.clone()))
            .or_else(|| self.host.first(cx).map(|n| n.to_string()));
        let Some(node) = node else {
            v.error = Some("No node is connected.".into());
            cx.notify();
            return;
        };
        let other_harness = harness.as_ref().is_some_and(|h| *h != v.harness);
        if (v.dir != dir || v.node != node || other_harness) && v.editing {
            self.host.report(
                Status::failure("Save or discard the open file first (Ctrl+S, Escape)"),
                cx,
            );
            return;
        }
        // Another folder or harness is not shown as the one before it
        // while it is read.
        if v.dir != dir || v.node != node || other_harness {
            v.shape = None;
            v.switching.clear();
        }
        if v.dir != dir || v.node != node {
            v.pick = Pick::None;
            v.file = None;
            v.editing = false;
            v.reading = false;
        }
        v.node = node;
        v.dir = dir.clone();
        if let Some(h) = harness {
            v.harness = h;
        }
        if v.harness.is_empty() {
            v.harness = "claude".into();
        }
        self.kept.harness = self.shape.harness.clone();
        let _ = self.host.set_setting(&self.kept, cx);
        self.shape_load(cx);
    }

    pub(crate) fn shape_load(&mut self, cx: &mut Context<Self>) {
        self.shape_read(true, cx);
    }

    /// [`Self::shape_load`]; `says` whether the status line tells of a node
    /// that does not answer, while what was read of it stays.
    fn shape_read(&mut self, says: bool, cx: &mut Context<Self>) {
        let v = &mut self.shape;
        if v.dir.is_empty() {
            return;
        }
        let read = v.next_read();
        v.asking = Some(read);
        let input = ShowShape {
            dir: v.dir.clone(),
            harness: Some(v.harness.clone()),
        };
        let node = v.node.clone();
        self.harness_call(&node, input, cx, move |page, answer, cx| {
            let v = &mut page.shape;
            // Another was asked for since, which sees what changed meanwhile.
            if v.asking != Some(read) {
                return;
            }
            v.asking = None;
            match answer {
                Ok(answer) => {
                    let mut shape = answer.result;
                    if let Some(shown) = &v.shape {
                        shape.hooks = sh::in_place(&shown.hooks, shape.hooks);
                    }
                    v.dir = shape.dir.clone();
                    // Only a folder that could be read is offered again.
                    sh::remember(&mut page.kept.recent, &shape.dir);
                    let _ = page.host.set_setting(&page.kept, cx);
                    let v = &mut page.shape;
                    // What the other harness, or the folder before a
                    // change on disk, had open is not this one's: the
                    // reader follows what is shown. A skill open in Skills
                    // may be one that only another harness sees.
                    let skill = page.sub == crate::Sub::Skills
                        && matches!(&v.pick, Pick::File(path)
                            if page.catalog.chosen.as_ref() == Some(path));
                    if !v.editing && !skill && !v.stays_open(&shape) {
                        v.pick = Pick::None;
                        v.file = None;
                    }
                    // The reader opens on what the folder itself tells its
                    // agent, rather than on an empty half.
                    let first = (v.pick == Pick::None && !v.editing)
                        .then(|| sh::opening(&shape))
                        .flatten();
                    v.error = None;
                    let before = page.value_shown();
                    page.shape.shape = Some(shape);
                    page.refill(before, cx);
                    if let Some(path) = first {
                        page.shape.pick = Pick::File(path.clone());
                        page.file_read(path, cx);
                    }
                }
                // The node did not answer: what was read of it stays.
                Err(e)
                    if v.shape.is_some() && matches!(e.code.as_str(), UNREACHABLE | UNANSWERED) =>
                {
                    if says {
                        page.host.report(Status::failure(e.message), cx)
                    }
                }
                Err(e) => {
                    v.shape = None;
                    v.error = Some(e.message);
                }
            }
            cx.notify();
        });
        cx.notify();
    }

    /// The open setting's value as its field is given it.
    fn value_shown(&self) -> Option<String> {
        self.shape.setting().map(|s| sh::value_words(&s.value))
    }

    /// Gives a value field that was left alone what the file has now, so that
    /// a save does not put the `before` back.
    fn refill(&mut self, before: Option<String>, cx: &mut Context<Self>) {
        let field = self.inputs.value.clone();
        if let (Some(old), Some(new)) = (before, self.value_shown())
            && old != new
            && field.read(cx).text == old
        {
            field.update(cx, |f, cx| f.set(&new, false, cx));
        }
    }

    pub(crate) fn shape_pick(&mut self, pick: Pick, window: &mut Window, cx: &mut Context<Self>) {
        if self.shape.editing && self.shape.pick != pick {
            self.host.report(
                Status::failure("Save or discard the open file first (Ctrl+S, Escape)"),
                cx,
            );
            return;
        }
        let set = |field: &Entity<TextField>, text: &str, cx: &mut Context<Self>| {
            field.update(cx, |f, cx| f.set(text, false, cx));
        };
        let i = &self.inputs;
        match &pick {
            Pick::File(path) => self.file_read(path.clone(), cx),
            Pick::Hook(..) => {
                self.shape.pick = pick.clone();
                if let Some(h) = self.shape.hook().cloned() {
                    let i = &self.inputs;
                    set(&i.event, &h.event, cx);
                    set(&i.matcher, h.matcher.as_deref().unwrap_or(""), cx);
                    set(&i.command, &h.run, cx);
                    set(
                        &i.timeout,
                        &h.timeout.map(|t| t.to_string()).unwrap_or_default(),
                        cx,
                    );
                }
            }
            Pick::NewHook(_) => {
                for f in [&i.matcher, &i.command, &i.timeout] {
                    set(f, "", cx);
                }
                let first = sh::events(&self.shape.harness).first();
                set(&self.inputs.event, first.unwrap_or(&""), cx);
                let command = self.inputs.command.clone();
                window.defer(cx, move |window, cx| {
                    ahjo_app_kit::widgets::field::focus(&command, window, cx)
                });
            }
            Pick::Setting(..) => {
                self.shape.pick = pick.clone();
                if let Some(s) = self.shape.setting().cloned() {
                    set(&self.inputs.key, &s.key, cx);
                    set(&self.inputs.value, &sh::value_words(&s.value), cx);
                }
            }
            Pick::NewSetting(_) => {
                set(&i.key, "", cx);
                set(&i.value, "", cx);
                let key = self.inputs.key.clone();
                window.defer(cx, move |window, cx| {
                    ahjo_app_kit::widgets::field::focus(&key, window, cx)
                });
            }
            Pick::None => {}
        }
        self.shape.reading = pick != Pick::None;
        self.shape.pick = pick;
        cx.notify();
    }

    pub(crate) fn file_read(&mut self, path: String, cx: &mut Context<Self>) {
        self.shape.file = None;
        self.shape.editing = false;
        let read = self.shape.next_read();
        self.shape.reading_file = Some(read);
        let node = self.shape.node.clone();
        self.harness_call(&node, ReadFile { path }, cx, move |page, answer, cx| {
            if page.shape.reading_file != Some(read) {
                return;
            }
            page.shape.reading_file = None;
            match answer {
                Ok(answer) => {
                    let text = answer.result;
                    let lang = syntax::lang(&text.path);
                    page.inputs.reader.update(cx, |c, cx| {
                        c.set_lang(lang, cx);
                        c.set(&text.text, cx);
                    });
                    page.shape.file = Some(text);
                }
                Err(e) => page
                    .host
                    .report(Status::failure(format!("Not read: {}", e.message)), cx),
            }
            cx.notify();
        });
    }

    pub(crate) fn file_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shape.file.is_none() {
            return;
        }
        self.shape.editing = true;
        let reader = self.inputs.reader.clone();
        reader.update(cx, |c, cx| c.edit(true, window, cx));
        Code::focus(&reader, window, cx);
        cx.notify();
    }

    pub(crate) fn file_discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A save under way answers first: it would end an edit begun since.
        if self.shape.saving {
            return;
        }
        self.inputs
            .reader
            .update(cx, |c, cx| c.edit(false, window, cx));
        self.shape.editing = false;
        // Read again, not put back: a save refused because the file changed
        // on disk would be refused again over the old text.
        if let Some(file) = &self.shape.file {
            self.file_read(file.path.clone(), cx);
        }
        cx.notify();
    }

    pub(crate) fn file_save(&mut self, cx: &mut Context<Self>) {
        let Some(file) = &self.shape.file else {
            return;
        };
        // Ctrl+S in a file that is only read changes nothing.
        if self.shape.saving || !self.shape.editing {
            return;
        }
        let text = self.inputs.reader.read(cx).text().to_owned();
        let body = sh::Write {
            path: file.path.clone(),
            text,
            etag: file.etag.clone(),
        };
        self.shape.saving = true;
        let node = self.shape.node.clone();
        let at = NodeId(node.clone());
        self.harness_change(&node, body, cx, move |page, answer, cx| {
            page.shape.saving = false;
            match answer {
                Ok(answer) => {
                    let text = answer.result;
                    let shown = match &page.shape.shape {
                        Some(sp) => sh::short(&text.path, sp.root.as_deref(), &sp.home_dir),
                        None => text.path.clone(),
                    };
                    page.host.toast(&format!("Saved {shown}"), cx);
                    page.shape.file = Some(text);
                    page.shape.editing = false;
                    page.shape.close_editor = true;
                    page.shape_load(cx);
                    page.catalog_load(cx);
                }
                Err(e) => {
                    let status = Status::not_confirmed("Not saved", &e, &at);
                    page.host.report(status, cx)
                }
            }
            cx.notify();
        });
        cx.notify();
    }

    /// Says why a hook or setting is not known to be changed, and reads the
    /// folder again when it may be: what is shown is where the user looks.
    fn not_changed(&mut self, node: &str, e: &NotConfirmed, failed: &str, cx: &mut Context<Self>) {
        let status = Status::not_confirmed(failed, e, &NodeId(node.into()));
        self.host.report(status, cx);
        if e.not_done().is_none() {
            // Failing too, it would take the place of what was just said.
            self.shape_read(false, cx);
        }
    }

    fn hook_send(&mut self, change: sh::HookChange, file: String, cx: &mut Context<Self>) {
        // The switch is on the hook's row, so what is open stays, unless it
        // is that hook. Every other change comes from the open form.
        let from_form = !matches!(change, sh::HookChange::Switch { .. });
        if from_form && std::mem::replace(&mut self.shape.sending, true) {
            return;
        }
        let mut switched = None;
        let closes = match &change {
            sh::HookChange::Switch { at, on, .. } => {
                let hook = (file.clone(), at.clone());
                if self.shape.switching.contains(&hook) {
                    return;
                }
                self.shape.switching.push(hook.clone());
                switched = Some((hook, *on));
                Pick::Hook(file.clone(), at.clone())
            }
            _ => self.shape.pick.clone(),
        };
        let harness = self.shape.harness.clone();
        let node = self.shape.node.clone();
        let at = node.clone();
        let done = move |page: &mut Self,
                         answer: Result<AtNode<HookEdited>, NotConfirmed>,
                         cx: &mut Context<Self>| {
            if from_form {
                page.shape.sending = false;
            }
            if let Some((hook, _)) = &switched {
                page.shape.switching.retain(|asked| asked != hook);
            }
            match answer {
                Ok(_) => {
                    if let Some(((file, at), on)) = &switched
                        && let Some(shape) = &mut page.shape.shape
                        && let Some(hook) =
                            (shape.hooks.iter_mut()).find(|h| h.file == *file && h.at == *at)
                    {
                        // Now, not once the folder is read again: a press
                        // before that asks for the other state, and the read
                        // rows find their places by it where two hooks are
                        // otherwise alike.
                        hook.on = *on;
                    }
                    page.shape.close(&closes);
                    page.shape_load(cx);
                }
                Err(e) => page.not_changed(&at, &e, "The hook was not changed", cx),
            }
            cx.notify();
        };
        match change {
            sh::HookChange::Add { hook } => self.harness_change(
                &node,
                CreateHook {
                    harness,
                    file,
                    event: hook.event,
                    matcher: hook.matcher,
                    command: hook.command.unwrap_or_default(),
                    timeout: hook.timeout,
                },
                cx,
                done,
            ),
            sh::HookChange::Set { at, was, hook } => self.harness_change(
                &node,
                EditHook {
                    harness,
                    file,
                    event: at.event,
                    group: at.group,
                    index: at.index,
                    parked: Some(at.parked),
                    was: was.run,
                    matcher: was.matcher,
                    new_event: Some(hook.event),
                    new_matcher: hook.matcher,
                    new_command: hook.command,
                    new_timeout: hook.timeout,
                },
                cx,
                done,
            ),
            sh::HookChange::Remove { at, was } => self.harness_change(
                &node,
                DeleteHook {
                    harness,
                    file,
                    event: at.event,
                    group: at.group,
                    index: at.index,
                    parked: Some(at.parked),
                    was: was.run,
                    matcher: was.matcher,
                },
                cx,
                done,
            ),
            sh::HookChange::Switch { at, was, on } => self.harness_change(
                &node,
                SwitchHook {
                    harness,
                    file,
                    event: at.event,
                    group: at.group,
                    index: at.index,
                    parked: Some(at.parked),
                    was: was.run,
                    matcher: was.matcher,
                    on,
                },
                cx,
                done,
            ),
        }
    }

    fn hook_save(&mut self, cx: &mut Context<Self>) {
        let read = |f: &Entity<TextField>, cx: &Context<Self>| f.read(cx).text.trim().to_owned();
        let i = &self.inputs;
        let (event, matcher, command, timeout) = (
            read(&i.event, cx),
            read(&i.matcher, cx),
            read(&i.command, cx),
            read(&i.timeout, cx),
        );
        if command.is_empty() {
            self.host
                .report(Status::failure("A hook needs a command to run"), cx);
            return;
        }
        let timeout = match timeout.parse::<u64>() {
            Ok(n) => Some(n),
            Err(_) if timeout.is_empty() => None,
            Err(_) => {
                self.host
                    .report(Status::failure("The timeout is a number of seconds"), cx);
                return;
            }
        };
        let mut hook = sh::HookSpec {
            event,
            matcher: (!matcher.is_empty()).then_some(matcher),
            command: Some(command),
            timeout,
        };
        match self.shape.pick.clone() {
            Pick::NewHook(file) => self.hook_send(sh::HookChange::Add { hook }, file, cx),
            Pick::Hook(file, at) => {
                let Some(now) = self.shape.hook() else {
                    return;
                };
                // What is left out stays as it is, so only what the user
                // changed is sent: a field that was emptied says that it goes.
                let had = now.matcher.as_deref().map(str::trim).unwrap_or_default();
                let matcher = hook.matcher.take().unwrap_or_default();
                hook.matcher = (matcher != had).then_some(matcher);
                hook.timeout = (hook.timeout != now.timeout).then(|| hook.timeout.unwrap_or(0));
                let was = self.shape.was(now);
                self.hook_send(sh::HookChange::Set { at, was, hook }, file, cx)
            }
            _ => {}
        }
    }

    fn setting_save(&mut self, cx: &mut Context<Self>) {
        let (Pick::Setting(_, file) | Pick::NewSetting(file)) = self.shape.pick.clone() else {
            return;
        };
        let key = self.inputs.key.read(cx).text.trim().to_owned();
        let value = typed(self.inputs.value.read(cx).text.trim());
        self.setting_send(file, key, value, cx);
    }

    fn setting_send(&mut self, file: String, key: String, value: Value, cx: &mut Context<Self>) {
        if key.is_empty() {
            self.host
                .report(Status::failure("A setting needs its key"), cx);
            return;
        }
        let unset = value.is_null();
        // The command accepts JSON text for CLI callers. Encode even strings
        // so words like "true" remain strings rather than changing type.
        let value = (!unset).then(|| Value::String(value.to_string()));
        let edit = EditSetting {
            harness: self.shape.harness.clone(),
            file,
            key,
            value,
            unset: Some(unset),
        };
        if std::mem::replace(&mut self.shape.sending, true) {
            return;
        }
        let closes = self.shape.pick.clone();
        let node = self.shape.node.clone();
        let at = node.clone();
        self.harness_change(&node, edit, cx, move |page, answer, cx| {
            page.shape.sending = false;
            match answer {
                Ok(_) => {
                    page.shape.close(&closes);
                    page.shape_load(cx);
                }
                Err(e) => page.not_changed(&at, &e, "The setting was not changed", cx),
            }
            cx.notify();
        });
    }

    /// The folders the list offers: running sessions' first, then recent.
    pub(crate) fn running(&self, cx: &Context<Self>) -> Vec<(String, String, String)> {
        let Some(list) = &self.sessions else {
            return vec![];
        };
        let mut out: Vec<(String, String, String)> = vec![];
        for s in &list.read(cx).sessions {
            // Its folder is on its own node.
            if !self.shape.node.is_empty() && s.node != self.shape.node {
                continue;
            }
            let Some(cwd) = &s.cwd else { continue };
            if out.iter().any(|(d, ..)| d == cwd) {
                continue;
            }
            let harness = s
                .command
                .as_deref()
                .and_then(sh::harness_of)
                .unwrap_or_default();
            out.push((cwd.clone(), s.name.clone(), harness.to_owned()));
        }
        out
    }

    pub(crate) fn render_shape(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if std::mem::take(&mut self.shape.close_editor) {
            self.inputs
                .reader
                .update(cx, |c, cx| c.edit(false, window, cx));
        }
        let t = theme(cx).clone();
        let list_head = pane::list_head(&t, Some(self.sub_switch(&t, cx).into_any_element()));
        let mut rows = div().flex().flex_col().child(
            div()
                .px(px(size::ROW_PAD))
                .pb(px(size::HEAD_GAP))
                .debug_selector(|| "shape-folder".into())
                .child(self.inputs.folder.clone()),
        );
        let page = cx.entity().downgrade();
        let nodes = kit::node_choice(
            &t,
            "shape-node",
            &self.host.followed(cx),
            &self.shape.node,
            move |node, _, cx| {
                let _ = page.update(cx, |s, cx| {
                    let dir = s.shape.dir.clone();
                    s.shape_open(Some(node.to_string()), dir, None, cx)
                });
            },
        );
        rows = rows.children(nodes.map(|row| row.px(px(size::ROW_PAD)).pb(px(size::HEAD_GAP))));
        let running = self.running(cx);
        let home = self
            .shape
            .shape
            .as_ref()
            .map(|s| s.home_dir.clone())
            .unwrap_or_default();
        let folder_row = |page: &Self,
                          d: &str,
                          meta: String,
                          colour: Option<Hsla>,
                          cx: &mut Context<Self>,
                          harness: Option<String>| {
            let name = std::path::Path::new(d)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| d.to_owned());
            let chosen = page.shape.dir == d;
            let dir = d.to_owned();
            let selector = format!("shape-dir-{d}");
            pane::row(&t, SharedString::from(selector.clone()), chosen)
                .debug_selector(move || selector)
                .tooltip(kit::tip(sh::short(d, None, &home)))
                .child(pane::cell(name))
                .child(pane::meta(&t, meta, colour))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.shape_open(None, dir.clone(), harness.clone(), cx)
                }))
        };
        if !running.is_empty() {
            rows = rows.child(pane::label(&t, "Running"));
            for (d, session, harness) in &running {
                let h = (!harness.is_empty()).then(|| harness.clone());
                let colour = h.as_ref().map(|_| t.running);
                rows = rows.child(folder_row(self, d, session.clone(), colour, cx, h));
            }
        }
        let recent: Vec<String> = self
            .kept
            .recent
            .iter()
            .filter(|d| !running.iter().any(|(r, ..)| r == *d))
            .cloned()
            .collect();
        if !recent.is_empty() {
            rows = rows.child(pane::label(&t, "Recent"));
            for d in &recent {
                let parent = std::path::Path::new(d)
                    .parent()
                    .map(|p| sh::short(&p.to_string_lossy(), None, &home))
                    .unwrap_or_default();
                rows = rows.child(folder_row(self, d, parent, None, cx, None));
            }
        }
        let list = pane::list(&t, "shape-list", list_head, rows);
        let list = (self.host).column(SHAPE_LIST, list, window, cx);
        let detail = self.shape_detail(&t, window, cx);
        pane::page(&t, list, detail)
            .text_color(t.text)
            .into_any_element()
    }

    /// The head's harnesses, then Refresh once there is a folder to read.
    fn head_choices(&self) -> Vec<HeadAct> {
        let harnesses = sh::HARNESSES.iter().filter(|h| h.reads);
        harnesses
            .map(|h| HeadAct::Harness(h.id))
            .chain((!self.shape.dir.is_empty()).then_some(HeadAct::Refresh))
            .collect()
    }

    fn head_run(&mut self, act: HeadAct, cx: &mut Context<Self>) {
        match act {
            HeadAct::Harness(id) if self.shape.dir.is_empty() => {
                self.shape.harness = id.to_owned();
                cx.notify();
            }
            HeadAct::Harness(id) => {
                self.shape_open(None, self.shape.dir.clone(), Some(id.to_owned()), cx)
            }
            HeadAct::Refresh => self.shape_load(cx),
        }
    }

    fn head_acts(&self, t: &Theme, cx: &mut Context<Self>) -> Div {
        let acts = self.head_choices().into_iter().map(|act| {
            let button = match act {
                HeadAct::Harness(id) => {
                    let selector = format!("shape-harness-{id}");
                    let name = SharedString::from(selector.clone());
                    kit::button(t, name, act.words(), Kind::Quiet)
                        .debug_selector(move || selector)
                        .when(self.shape.harness_id() == id, |b| {
                            b.text_color(t.accent).border_color(t.divider)
                        })
                }
                HeadAct::Refresh => pane::act(t, "shape-refresh", act.words())
                    .debug_selector(|| "shape-refresh".into())
                    .tooltip(kit::tip("Read the folder again")),
            };
            let run = cx.listener(move |s, _, _, cx| s.head_run(act, cx));
            (act, button.on_click(run))
        });
        pane::folding(&self.head_fold, acts.collect())
    }

    /// "…": what had no room in the head, or all of it when all has room.
    fn head_more(&self, t: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let fold = self.head_fold.clone();
        pane::act(t, "shape-more", "…")
            .debug_selector(|| "shape-more".into())
            .tooltip(kit::tip("The other harnesses"))
            .on_popup(
                MouseButton::Left,
                self.host
                    .menu_from(cx.entity().downgrade(), move |page, _, cx| {
                        let chosen = page.shape.harness_id().to_owned();
                        let me = cx.entity().downgrade();
                        let row = |act: HeadAct| {
                            let me = me.clone();
                            MenuRow::new(act.words(), move |_, cx| {
                                let _ = me.update(cx, |page, cx| page.head_run(act, cx));
                            })
                            .checked(matches!(act, HeadAct::Harness(id) if id == chosen))
                        };
                        let folded = fold.menu(row, vec![]);
                        if folded.is_empty() {
                            page.head_choices().into_iter().map(row).collect()
                        } else {
                            folded
                        }
                    }),
            )
    }

    fn shape_detail(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let v = &self.shape;
        let mut head = pane::head(t).px(px(size::PAD));
        let title = match &v.shape {
            Some(s) => sh::short(&s.dir, None, &s.home_dir),
            None if !v.dir.is_empty() => v.dir.clone(),
            None => "What an agent gets".into(),
        };
        head = head.child(pane::title(t, title).flex_basis(px(tokens::FOLDER_LEAST)));
        head = head
            .child(self.head_acts(t, cx))
            .child(self.head_more(t, cx));
        let Some(shape) = v.shape.clone() else {
            let words = if let Some(e) = &v.error {
                e.clone()
            } else if v.asking.is_some() {
                "Reading what an agent there gets…".into()
            } else {
                "Pick a folder: what an agent started there reads, sees and runs.".into()
            };
            let colour = v.error.as_ref().map(|_| t.error);
            return pane::detail_frame(
                head,
                pane::vacant(t, words, None).when_some(colour, |d, c| {
                    d.text_color(c).debug_selector(|| "shape-error".into())
                }),
            );
        };
        // Too narrow for both columns (a small window, the app zoomed in):
        // one at a time, the part picked read in place of the anatomy.
        let side = self.host.side_room(cx);
        let room = f32::from(window.viewport_size().width)
            - side
            - self.host.column_width(SHAPE_LIST, window, cx);
        if room < tokens::ANATOMY_MIN + tokens::READER_MIN {
            let fit = Fit::of(room, tokens::ROWS_MIN);
            let body = if self.shape.reading {
                let fit = Fit::of(room, tokens::READER_MIN);
                div()
                    .size_full()
                    .bg(t.surface)
                    .flex()
                    .flex_col()
                    .child(self.reader_pane(t, &shape, Some(fit), window, cx))
            } else {
                div().size_full().child(
                    pane::scroll("shape-anatomy")
                        .size_full()
                        .p(px(fit.pad()))
                        .gap(px(size::SECTION_GAP))
                        .child(self.anatomy(t, &shape, fit, cx)),
                )
            };
            return pane::detail_frame(head, body);
        }
        let width = (room * tokens::ANATOMY).max(tokens::ANATOMY_MIN);
        let fit = Fit::of(width, tokens::ROWS_MIN);
        let anatomy = self.anatomy(t, &shape, fit, cx);
        let reader = self.reader_pane(t, &shape, None, window, cx);
        let body = div()
            .size_full()
            .flex()
            .child(
                pane::scroll("shape-anatomy")
                    .w(relative(tokens::ANATOMY))
                    .min_w(px(tokens::ANATOMY_MIN))
                    .h_full()
                    .p(px(fit.pad()))
                    .gap(px(size::SECTION_GAP))
                    .child(anatomy),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(tokens::READER_MIN))
                    .h_full()
                    .border_l_1()
                    .border_color(t.divider)
                    .bg(t.surface)
                    .flex()
                    .flex_col()
                    .child(reader),
            );
        pane::detail_frame(head, body)
    }

    /// The agent's anatomy: what it costs at the start, then each part.
    fn anatomy(&self, t: &Theme, shape: &Shape, fit: Fit, cx: &mut Context<Self>) -> Div {
        let at_start = sh::about(sh::start_tokens(shape));
        // What cannot be known is in its section, and in no count.
        let skills = |load| {
            let counts = |s: &&sh::SeenSkill| s.load == load && sh::certain(s.basis);
            shape.skills.iter().filter(counts).count()
        };
        let (seen, later) = (skills(Load::Start), skills(Load::Later));
        let hooks_on = shape
            .hooks
            .iter()
            .filter(|h| h.on && sh::certain(h.basis))
            .count();
        let untrusted = shape
            .hooks
            .iter()
            .filter(|h| h.on && h.note.is_some())
            .count();
        let servers_on = shape
            .servers
            .iter()
            .filter(|s| s.on && sh::certain(s.basis))
            .count();
        let plural = |n: usize, one: &'static str| -> &'static str {
            match (n, one) {
                (1, _) => one,
                (_, "skill") => "skills",
                (_, "hook") => "hooks",
                _ => "servers",
            }
        };
        let glance = |value: String, unit: &str, colour: Option<Hsla>, selector: &str| {
            let selector = selector.to_owned();
            div().debug_selector(move || selector).child(kit::glance(
                t,
                value,
                unit.to_owned(),
                colour,
            ))
        };
        // The number alone would read as all that a start costs.
        let estimate = div()
            .flex()
            .flex_col()
            .gap(px(tokens::P4))
            .child({
                let selector = format!("shape-tokens-{at_start}");
                let unit = "tokens in instruction files";
                // In a narrow column the words go below the number, whole.
                div()
                    .debug_selector(move || selector)
                    .child(kit::glance(t, at_start, unit, None).flex_wrap())
            })
            .child(
                kit::note(
                    t,
                    "Estimated from the size of those read at the start, memory included. The harness's own prompt, its tools, the list of skills and what hooks print come on top.",
                    None,
                )
                .debug_selector(|| "shape-tokens-note".into()),
            );
        let glances = div()
            .flex()
            .flex_wrap()
            .gap_x(px(size::SECTION_GAP))
            .gap_y(px(size::HEAD_GAP))
            .child(glance(
                seen.to_string(),
                &match later {
                    0 => plural(seen, "skill").to_owned(),
                    // Not in the prompt, and still to be had.
                    n => format!("{} at the start, {n} later", plural(seen, "skill")),
                },
                None,
                "shape-skills",
            ))
            .child(glance(
                hooks_on.to_string(),
                plural(hooks_on, "hook"),
                (untrusted > 0).then_some(t.needs),
                "shape-hooks",
            ))
            .child(glance(
                servers_on.to_string(),
                plural(servers_on, "server"),
                None,
                "shape-servers",
            ));
        let mut out = div()
            .flex()
            .flex_col()
            .gap(px(size::SECTION_GAP))
            .child(estimate)
            .child(glances);
        if !shape.notes.is_empty() {
            let mut notes = div().flex().flex_col().gap(px(tokens::P4));
            for n in &shape.notes {
                notes = notes.child(kit::note(t, n.clone(), Some(t.needs)));
            }
            out = out.child(notes);
        }
        if !sh::edits(&shape.harness) || sh::inferred(shape) {
            out = out.child(kit::note(t, self.what_is_shown(shape), None));
        }
        if !shape.facts.is_empty() {
            out = out.child(facts(t, shape, fit));
        }
        out = out.child(self.instruction_stack(t, shape, fit, cx));
        out = out.child(self.hook_section(t, shape, fit, cx));
        out = out.child(self.skill_section(t, shape, fit, cx));
        out = out.child(self.setting_section(t, shape, fit, cx));
        if !shape.servers.is_empty() {
            let mut servers = pane::section(t, "Servers");
            for s in &shape.servers {
                let why = sh::why(s.why.as_deref(), s.basis, &s.modes)
                    .map(|why| kit::note(t, sh::at_home(&why, &shape.home_dir), None));
                // One that is off is dimmed, but not the reason why.
                let dimmed = |d: Div| d.when(!s.on, |d| d.opacity(tokens::DIMMED));
                let origin = pane::meta(t, s.origin.word(), None);
                let on = s.on && sh::certain(s.basis);
                let dot = kit::state_dot(if on { t.running } else { t.dim });
                let run = fit.cell(s.run.clone()).text_color(t.text2);
                let row = div().flex().flex_col().py(px(tokens::P4));
                servers = servers.child(match fit {
                    // Why it is off goes below it, whole: in line with it the
                    // end was cut off, which says what is wrong.
                    Fit::Wide => row
                        .child(dimmed(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(size::HEAD_GAP))
                                .child(dot)
                                .child(div().flex_none().child(s.name.clone()))
                                .child(run)
                                .child(origin),
                        ))
                        .children(why),
                    Fit::Narrow => row
                        .child(dimmed(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(size::HEAD_GAP))
                                .child(dot)
                                .child(div().min_w_0().child(s.name.clone())),
                        ))
                        .child(dimmed(run))
                        .child(why.unwrap_or_else(|| dimmed(origin))),
                });
            }
            out = out.child(servers);
        }
        out
    }

    /// How far the page goes for this harness: only shown, and how it is
    /// known.
    fn what_is_shown(&self, shape: &Shape) -> String {
        let name = self.shape.harness_name();
        let mut words = vec![];
        if !sh::edits(&shape.harness) {
            words.push(format!(
                "Ahjo shows what {name} gets and changes none of it."
            ));
        }
        if sh::inferred(shape) {
            words.push(format!(
                "Part of it is worked out from {name}'s own rules, not seen in a run."
            ));
        }
        words.join(" ")
    }

    /// One row of the anatomy: picked on a click, quiet fill when picked.
    fn part(
        &self,
        t: &Theme,
        id: SharedString,
        pick: Pick,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let chosen = self.shape.pick == pick;
        let selector = id.to_string();
        div()
            .id(id)
            .debug_selector(move || selector)
            .flex()
            .items_center()
            .gap(px(size::HEAD_GAP))
            .min_h(px(size::ROW))
            .px(px(tokens::P4))
            .rounded(px(size::RADIUS))
            .cursor_pointer()
            .when(chosen, |d| d.bg(t.raised))
            .hover(|d| d.bg(t.accent_soft()))
            .on_click(cx.listener(move |s, _, window, cx| s.shape_pick(pick.clone(), window, cx)))
    }

    fn instruction_stack(&self, t: &Theme, shape: &Shape, fit: Fit, cx: &mut Context<Self>) -> Div {
        let most = shape
            .instructions
            .iter()
            .map(|i| i.bytes)
            .max()
            .unwrap_or(1)
            .max(1);
        let root = shape.root.as_deref();
        let mut stack = pane::section(
            t,
            fit.title("Instructions, in the order it reads them", "Instructions"),
        );
        let mut shown_later = false;
        // What it reads at the start, in order; then the rest, in order.
        let mut order: Vec<(usize, &sh::Instruction)> =
            shape.instructions.iter().enumerate().collect();
        order.sort_by_key(|(_, i)| i.load != Load::Start);
        for (n, i) in order {
            if i.load != Load::Start && !shown_later {
                shown_later = true;
                stack = stack.child(div().pt(px(size::HEAD_GAP)).child(kit::label(
                    t,
                    fit.title("Later, or not at all", "Later or not"),
                )));
            }
            let share = i.bytes as f32 / most as f32;
            let row = self
                .part(
                    t,
                    SharedString::from(format!("shape-instruction-{n}")),
                    Pick::File(i.path.clone()),
                    cx,
                )
                .when(i.load != Load::Start, |d| d.opacity(tokens::DIMMED));
            let origin = div()
                .flex_none()
                .text_size(px(size::SMALL))
                .text_color(t.text2)
                .child(i.origin.word());
            let name = div()
                .debug_selector(move || format!("shape-instruction-{n}-name"))
                .whitespace_normal()
                .child(sh::short(&i.path, root, &shape.home_dir));
            let why = sh::why(i.why.as_deref(), i.basis, &i.modes).map(|w| {
                div()
                    .text_size(px(size::SMALL))
                    .text_color(if i.load == Load::Off { t.needs } else { t.dim })
                    .child(w)
            });
            let bar = div()
                .h(px(tokens::BAR_H))
                .flex_none()
                .rounded(px(tokens::BAR_H))
                .bg(t.raised)
                .child(
                    div()
                        .h_full()
                        .rounded(px(tokens::BAR_H))
                        .w(relative(share.max(0.02)))
                        .bg(t.chart),
                );
            let cost = pane::meta(
                t,
                format!("{} tok", sh::tokens_words(sh::tokens(i.bytes))),
                None,
            );
            let row = match fit {
                Fit::Wide => row
                    .child(origin.w(px(tokens::ORIGIN_W)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(name)
                            .children(why),
                    )
                    .child(bar.w(px(tokens::BAR_W)))
                    .child(
                        div()
                            .w(px(tokens::SIZE_W))
                            .flex_none()
                            .flex()
                            .justify_end()
                            .child(cost),
                    ),
                Fit::Narrow => row
                    .flex_col()
                    .items_stretch()
                    .gap_0()
                    .py(px(tokens::P4))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .justify_between()
                            .child(origin)
                            .child(cost),
                    )
                    .child(name)
                    .children(why)
                    .child(bar.w_full().mt(px(tokens::P4))),
            };
            stack = stack.child(row);
        }
        if shape.instructions.is_empty() {
            stack = stack.child(kit::note(
                t,
                "No instruction file reaches this folder.",
                None,
            ));
        }
        stack
    }

    fn hook_section(&self, t: &Theme, shape: &Shape, fit: Fit, cx: &mut Context<Self>) -> Div {
        let files = hook_files(shape);
        let mut head = fit.head(t, fit.title("Hooks: when it happens, what runs", "Hooks"));
        if let Some(file) = files.first().cloned() {
            head = head.child(
                pane::act(t, "shape-hook-add", "Add")
                    .debug_selector(|| "shape-hook-add".into())
                    .on_click(cx.listener(move |s, _, window, cx| {
                        s.shape_pick(Pick::NewHook(file.clone()), window, cx)
                    })),
            );
        }
        let mut section = div()
            .flex()
            .flex_col()
            .child(head.pb(px(size::LABEL_BOTTOM)));
        if shape.hooks.is_empty() {
            section = section.child(kit::note(t, "No hooks: nothing runs on its events.", None));
        }
        for (event, hooks) in sh::by_event(&shape.harness, &shape.hooks) {
            let words = sh::event_words(&event);
            let selector = format!("shape-event-{event}");
            section = section.child(
                div()
                    .pt(px(size::HEAD_GAP))
                    .flex()
                    .when(fit.narrow(), |d| d.flex_wrap())
                    .gap_x(px(size::HEAD_GAP))
                    .items_baseline()
                    .child(
                        div()
                            .debug_selector(move || selector)
                            .max_w_full()
                            .text_color(t.text)
                            .child(if words.is_empty() {
                                event.clone()
                            } else {
                                words.to_owned()
                            }),
                    )
                    .child(pane::meta(t, event.clone(), None)),
            );
            for h in hooks {
                let at = h.at.clone();
                let id = hook_id(h, shape);
                let switch = {
                    let (file, at, was, on) = (h.file.clone(), at.clone(), self.shape.was(h), h.on);
                    kit::toggle(t, SharedString::from(format!("{id}-switch")), on)
                        .debug_selector({
                            let s = format!("{id}-switch");
                            move || s
                        })
                        .tooltip(kit::tip(if on {
                            "On: switch it off, kept to switch back on"
                        } else {
                            "Off: switch it back on"
                        }))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            cx.stop_propagation();
                            s.hook_send(
                                sh::HookChange::Switch {
                                    at: at.clone(),
                                    was: was.clone(),
                                    on: !on,
                                },
                                file.clone(),
                                cx,
                            );
                        }))
                };
                let row = self
                    .part(
                        t,
                        SharedString::from(id.clone()),
                        Pick::Hook(h.file.clone(), at),
                        cx,
                    )
                    .debug_selector(move || id)
                    .items_start()
                    .py(px(tokens::P4))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .when(!h.on, |d| d.opacity(tokens::DIMMED))
                            .child(
                                div()
                                    .flex()
                                    .when(fit.narrow(), |d| d.flex_wrap())
                                    .gap_x(px(size::HEAD_GAP))
                                    .items_center()
                                    .children(h.matcher.clone().filter(|m| !m.is_empty()).map(
                                        |m| {
                                            kit::badge(
                                                t,
                                                SharedString::from(format!(
                                                    "m-{}-{}-{}-{}-{}",
                                                    h.file,
                                                    h.at.event,
                                                    h.at.parked,
                                                    h.at.group,
                                                    h.at.index
                                                )),
                                                m,
                                                "Its matcher".into(),
                                            )
                                            .when(
                                                fit.narrow(),
                                                |d| {
                                                    d.block()
                                                        .max_w_full()
                                                        .h_auto()
                                                        .whitespace_normal()
                                                },
                                            )
                                        },
                                    ))
                                    .child(fit.cell(h.run.clone())),
                            )
                            .child(
                                div().text_size(px(size::SMALL)).text_color(t.dim).child(
                                    sh::short(&h.file, shape.root.as_deref(), &shape.home_dir),
                                ),
                            )
                            .children(sh::why(h.note.as_deref(), h.basis, &h.modes).map(|n| {
                                div()
                                    .text_size(px(size::SMALL))
                                    .text_color(t.needs)
                                    .child(n)
                            })),
                    )
                    .when(sh::edits(&shape.harness), |d| d.child(switch));
                section = section.child(row);
            }
        }
        section
    }

    fn skill_section(&self, t: &Theme, shape: &Shape, fit: Fit, cx: &mut Context<Self>) -> Div {
        let off = shape.skills.iter().filter(|s| s.load == Load::Off).count();
        let mut head = fit
            .head(t, fit.title("Skills it sees", "Skills"))
            .pb(px(size::LABEL_BOTTOM));
        if off > 0 {
            let showing = self.shape.show_off_skills;
            head = head.child(
                pane::act(
                    t,
                    "shape-skills-off",
                    match (showing, fit) {
                        (true, Fit::Wide) => "Hide those it does not see".to_owned(),
                        (true, Fit::Narrow) => "Hide unseen".to_owned(),
                        (false, Fit::Wide) => format!("{off} it does not see"),
                        (false, Fit::Narrow) => format!("{off} unseen"),
                    },
                )
                .on_click(cx.listener(|s, _, _, cx| {
                    s.shape.show_off_skills = !s.shape.show_off_skills;
                    cx.notify();
                })),
            );
        }
        let mut section = div().flex().flex_col().child(head);
        for (n, s) in shape.skills.iter().enumerate() {
            if s.load == Load::Off && !self.shape.show_off_skills {
                continue;
            }
            let row = self
                .part(
                    t,
                    SharedString::from(format!("shape-skill-{n}")),
                    Pick::File(s.path.clone()),
                    cx,
                )
                .when(s.load == Load::Off, |d| d.opacity(tokens::DIMMED));
            let why = sh::why(s.why.as_deref(), s.basis, &s.modes)
                .map(|why| sh::at_home(&why, &shape.home_dir));
            // The whole description, wrapped: it is how the agent decides to
            // use the skill.
            let about = div()
                .debug_selector(move || format!("shape-skill-{n}-about"))
                .min_w_0()
                .whitespace_normal()
                .text_color(if s.load == Load::Off {
                    t.needs
                } else {
                    t.text2
                })
                .child(match (why, s.load) {
                    (Some(why), Load::Off) => div().child(why),
                    // It can be used, so what it is for counts too.
                    (why, _) => div()
                        .when(!s.description.is_empty(), |d| {
                            d.child(s.description.clone())
                        })
                        .children(why.map(|why| kit::note(t, why, None))),
                });
            let origin = pane::meta(t, s.origin.word(), None);
            let row = match fit {
                Fit::Wide => row
                    // A description that wraps keeps the name on its first line.
                    .items_start()
                    .child(
                        div()
                            .flex_none()
                            .w(px(tokens::SKILL_W))
                            .py(px(size::LABEL_BOTTOM))
                            .whitespace_normal()
                            .child(s.name.clone()),
                    )
                    .child(about.flex_1().py(px(size::LABEL_BOTTOM)))
                    .child(div().py(px(size::LABEL_BOTTOM)).child(origin)),
                Fit::Narrow => row
                    .flex_col()
                    .items_stretch()
                    .gap_0()
                    .py(px(tokens::P4))
                    .child(fit.cell(s.name.clone()))
                    .child(about)
                    .child(origin),
            };
            section = section.child(row);
        }
        if shape.skills.is_empty() {
            section = section.child(kit::note(t, "No skills reach this folder.", None));
        }
        section
    }

    fn setting_section(&self, t: &Theme, shape: &Shape, fit: Fit, cx: &mut Context<Self>) -> Div {
        let mut head = fit.head(t, "Settings").pb(px(size::LABEL_BOTTOM));
        if let Some(file) = setting_files(shape).first().cloned() {
            head = head.child(
                pane::act(t, "shape-setting-add", "Add")
                    .debug_selector(|| "shape-setting-add".into())
                    .on_click(cx.listener(move |s, _, window, cx| {
                        s.shape_pick(Pick::NewSetting(file.clone()), window, cx)
                    })),
            );
        }
        let mut section = div().flex().flex_col().child(head);
        for (n, s) in shape.settings.iter().enumerate() {
            let row = self
                .part(
                    t,
                    SharedString::from(format!("shape-setting-{n}")),
                    Pick::Setting(s.key.clone(), s.file.clone()),
                    cx,
                )
                .debug_selector(move || format!("shape-setting-{n}"))
                .when(s.overridden, |d| d.opacity(tokens::DIMMED));
            let value = fit.cell(sh::value_words(&s.value));
            let why = match sh::why(s.why.as_deref(), s.basis, &s.modes) {
                Some(why) => format!("{}, {why}", s.origin.word()),
                None if s.overridden => format!("{}, overridden", s.origin.word()),
                None => s.origin.word().to_owned(),
            };
            let row = match fit {
                Fit::Wide => row
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(tokens::KEY_W))
                            .text_color(t.text2)
                            .child(fit::words(s.key.clone(), vec![], t.accent)),
                    )
                    .child(value)
                    .child(pane::meta(t, why, None)),
                Fit::Narrow => row
                    .flex_col()
                    .items_stretch()
                    .gap_0()
                    .py(px(tokens::P4))
                    .child(fit.cell(s.key.clone()).text_color(t.text2))
                    .child(value)
                    .child(kit::note(t, why, Some(t.dim))),
            };
            section = section.child(row);
        }
        if shape.settings.is_empty() {
            section = section.child(kit::note(t, "Nothing set: the harness's defaults.", None));
        }
        section
    }

    /// The reader beside the anatomy: the part picked, read or edited.
    /// `alone`: it stands in place of the anatomy, with this much room, and
    /// offers the way back.
    fn reader_pane(
        &mut self,
        t: &Theme,
        shape: &Shape,
        alone: Option<Fit>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let v = &self.shape;
        let fit = alone.unwrap_or(Fit::Wide);
        // Its title is whole, on lines of its own where it needs them.
        let title = |words: String| match fit {
            Fit::Wide => pane::title(t, words),
            Fit::Narrow => pane::title_whole(t, words),
        };
        let bar = |cx: &mut Context<Self>| {
            div()
                .flex_none()
                .map(|d| match fit {
                    Fit::Wide => d.h(px(size::TAB_BAR)),
                    Fit::Narrow => d.min_h(px(size::TAB_BAR)).flex_wrap().py(px(tokens::P4)),
                })
                .px(px(fit.pad()))
                .flex()
                .items_center()
                .gap(px(size::HEAD_GAP))
                .border_b_1()
                .border_color(t.divider)
                .when(alone.is_some(), |d| {
                    d.child(
                        pane::act(t, "shape-back", "‹ Back")
                            .debug_selector(|| "shape-back".into())
                            .tooltip(kit::tip("Back to everything the agent gets"))
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.shape.reading = false;
                                cx.notify();
                            })),
                    )
                })
        };
        let short = |p: &str| sh::short(p, shape.root.as_deref(), &shape.home_dir);
        match v.pick.clone() {
            Pick::None => div().size_full().child(pane::vacant(
                t,
                if sh::edits(&shape.harness) {
                    "Open an instruction, skill, hook or setting to read or change it here."
                } else {
                    "Open an instruction, skill, hook or setting to read it here."
                },
                None,
            )),
            Pick::Hook(..) | Pick::Setting(..) if !sh::edits(&shape.harness) => {
                let (shown, lines) = match (v.hook(), v.setting()) {
                    (Some(h), _) => ("Hook", hook_lines(h)),
                    (_, Some(s)) => ("Setting", setting_lines(s)),
                    (None, None) => {
                        return div().size_full().child(pane::vacant(
                            t,
                            "That is gone: it changed on disk.",
                            None,
                        ));
                    }
                };
                let mut body = div()
                    .p(px(fit.pad()))
                    .flex()
                    .flex_col()
                    .gap(px(size::HEAD_GAP));
                for (label, words) in lines {
                    body = body.child(fit.line(t, label, words));
                }
                let head = bar(cx)
                    .debug_selector(move || format!("shape-shown-{shown}"))
                    .child(title(shown.into()));
                div().flex().flex_col().size_full().child(head).child(body)
            }
            Pick::File(path) => {
                let opened = format!("shape-open-{path}");
                let mut head = bar(cx)
                    .debug_selector(move || opened)
                    .child(title(short(&path)));
                let Some(file) = &v.file else {
                    return div()
                        .flex()
                        .flex_col()
                        .size_full()
                        .child(head)
                        .child(pane::empty(t, "Reading…", None));
                };
                let target = file.target.clone().filter(|x| x != &file.path);
                if v.editing {
                    let save = if v.saving {
                        "shape-saving"
                    } else {
                        "shape-save"
                    };
                    head = head
                        .child(
                            kit::button(
                                t,
                                "shape-save",
                                if v.saving { "Saving…" } else { "Save" },
                                Kind::Primary,
                            )
                            .debug_selector(move || save.into())
                            .on_click(cx.listener(|s, _, _, cx| s.file_save(cx))),
                        )
                        .child(
                            pane::act(t, "shape-discard", "Discard")
                                .debug_selector(|| "shape-discard".into())
                                .on_click(
                                    cx.listener(|s, _, window, cx| s.file_discard(window, cx)),
                                ),
                        );
                } else if sh::edits(&shape.harness) {
                    head = head.child(
                        pane::act(t, "shape-edit", "Edit")
                            .debug_selector(|| "shape-edit".into())
                            .tooltip(kit::tip("Change it here; Ctrl+S saves"))
                            .on_click(cx.listener(|s, _, window, cx| s.file_edit(window, cx))),
                    );
                }
                let mut out = div().flex().flex_col().size_full().child(head);
                if let Some(target) = target {
                    let words = if sh::edits(&shape.harness) {
                        format!("A link to {}; saving changes that file.", short(&target))
                    } else {
                        format!("A link to {}.", short(&target))
                    };
                    out = out.child(
                        div()
                            .px(px(fit.pad()))
                            .pt(px(size::HEAD_GAP))
                            .child(kit::note(t, words, None)),
                    );
                }
                if v.editing || !path.ends_with(".md") {
                    return out.child(div().flex_1().min_h_0().child(self.inputs.reader.clone()));
                }
                let look = markdown::Look {
                    t,
                    refs: false,
                    on_link: None,
                    select: None,
                };
                let blocks = markdown::parse(sh::without_front_matter(&file.text));
                out.child(
                    pane::scroll("shape-read")
                        .flex_1()
                        .p(px(fit.pad()))
                        .font_family(t.ty.reading)
                        .text_size(px(t.ty.read))
                        .child(
                            markdown::render(&look, "shape-prose", &blocks)
                                .max_w(px(size::READING)),
                        ),
                )
            }
            Pick::Hook(file, _) | Pick::NewHook(file) => {
                let new = matches!(v.pick, Pick::NewHook(_));
                let hook = v.hook().cloned();
                if !new && hook.is_none() {
                    return div().size_full().child(pane::vacant(
                        t,
                        "That hook is gone: it changed on disk.",
                        None,
                    ));
                }
                let mut head = bar(cx).child(title(if new { "New hook" } else { "Hook" }.into()));
                if let (Some(h), false) = (&hook, new) {
                    let (file, at, was) = (h.file.clone(), h.at.clone(), v.was(h));
                    head = head.child(
                        pane::act(t, "shape-hook-remove", "Remove")
                            .debug_selector(|| "shape-hook-remove".into())
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.hook_send(
                                    sh::HookChange::Remove {
                                        at: at.clone(),
                                        was: was.clone(),
                                    },
                                    file.clone(),
                                    cx,
                                )
                            })),
                    );
                }
                head = head.child(
                    kit::button(t, "shape-hook-save", "Save", Kind::Primary)
                        .debug_selector(|| "shape-hook-save".into())
                        .on_click(cx.listener(|s, _, _, cx| s.hook_save(cx))),
                );
                let i = &self.inputs;
                let mut body = div()
                    .p(px(fit.pad()))
                    .flex()
                    .flex_col()
                    .gap(px(size::HEAD_GAP));
                if new {
                    body = body.child(self.file_choice(t, &file, shape, true, fit, cx));
                } else {
                    body = body.child(fit.line(
                        t,
                        "In",
                        div().child(ahjo_app_kit::widgets::select::words(short(&file))),
                    ));
                }
                let events = sh::events(&shape.harness).join(", ");
                for (label, field, hint) in [
                    ("When", &i.event, events),
                    ("Matching", &i.matcher, "Empty matches every one".to_owned()),
                    ("Run", &i.command, String::new()),
                    ("Timeout", &i.timeout, String::new()),
                ] {
                    let selector = format!("shape-hook-field-{label}");
                    body = body.child(
                        fit.line(
                            t,
                            label,
                            div()
                                .flex()
                                .flex_col()
                                .child(div().debug_selector(move || selector).child(field.clone()))
                                .when(!hint.is_empty(), |d| {
                                    d.child(kit::note(t, hint, Some(t.dim)))
                                }),
                        ),
                    );
                }
                if let Some(n) = hook.as_ref().and_then(|h| h.note.clone()) {
                    body = body.child(kit::note(t, n, Some(t.needs)));
                }
                if shape.harness == "claude" {
                    body = body.child(kit::note(
                        t,
                        "Claude Code has no switch of its own: a hook switched off is kept by Ahjo and put back when switched on.",
                        Some(t.dim),
                    ));
                } else {
                    body = body.child(kit::note(
                        t,
                        "Codex runs a new or changed hook only once you trust it in its /hooks.",
                        Some(t.dim),
                    ));
                }
                div().flex().flex_col().size_full().child(head).child(body)
            }
            Pick::Setting(_, file) | Pick::NewSetting(file) => {
                let new = matches!(v.pick, Pick::NewSetting(_));
                let current = v.setting().cloned();
                let mut head =
                    bar(cx).child(title(if new { "New setting" } else { "Setting" }.into()));
                if let (Some(s), false) = (&current, new) {
                    let (file, key) = (s.file.clone(), s.key.clone());
                    head = head.child(
                        pane::act(t, "shape-setting-unset", "Take out")
                            .debug_selector(|| "shape-setting-unset".into())
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.setting_send(file.clone(), key.clone(), Value::Null, cx)
                            })),
                    );
                }
                head = head.child(
                    kit::button(t, "shape-setting-save", "Save", Kind::Primary)
                        .debug_selector(|| "shape-setting-save".into())
                        .on_click(cx.listener(|s, _, _, cx| s.setting_save(cx))),
                );
                let i = &self.inputs;
                let mut body = div()
                    .p(px(fit.pad()))
                    .flex()
                    .flex_col()
                    .gap(px(size::HEAD_GAP));
                if new {
                    body = body.child(self.file_choice(t, &file, shape, false, fit, cx));
                } else {
                    body = body.child(fit.line(
                        t,
                        "In",
                        div().child(ahjo_app_kit::widgets::select::words(short(&file))),
                    ));
                }
                for (label, field) in [("Key", &i.key), ("Value", &i.value)] {
                    let selector = format!("shape-setting-field-{label}");
                    body = body.child(fit.line(
                        t,
                        label,
                        div().debug_selector(move || selector).child(field.clone()),
                    ));
                }
                body = body.child(kit::note(
                    t,
                    "A dotted key reaches inside: env.NAME. A new name with a dot in it goes in quotes: profiles.\"gpt-5.6\".model. A value reads as JSON when it can (true, 3, [\"a\"]), otherwise as words.",
                    Some(t.dim),
                ));
                div().flex().flex_col().size_full().child(head).child(body)
            }
        }
    }

    /// Which file a new hook or setting goes in.
    fn file_choice(
        &self,
        t: &Theme,
        chosen: &str,
        shape: &Shape,
        hook: bool,
        fit: Fit,
        cx: &mut Context<Self>,
    ) -> Div {
        let files = if hook {
            hook_files(shape)
        } else {
            setting_files(shape)
        };
        let mut choices = div().flex().flex_wrap().gap(px(tokens::P4));
        for (n, f) in files.iter().enumerate() {
            let on = f == chosen;
            let file = f.clone();
            choices = choices.child(
                kit::button(
                    t,
                    SharedString::from(format!("shape-into-{n}")),
                    sh::short(f, shape.root.as_deref(), &shape.home_dir),
                    Kind::Quiet,
                )
                .when(fit.narrow(), |b| {
                    b.block().max_w_full().h_auto().whitespace_normal()
                })
                .debug_selector(move || format!("shape-into-{n}"))
                .when(on, |b| b.text_color(t.accent).border_color(t.divider))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.shape.pick = if hook {
                        Pick::NewHook(file.clone())
                    } else {
                        Pick::NewSetting(file.clone())
                    };
                    cx.notify();
                })),
            );
        }
        fit.line(t, "Into", choices)
    }
}
