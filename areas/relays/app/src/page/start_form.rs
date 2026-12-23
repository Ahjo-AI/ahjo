//! The start form: what a run of one relay on one node is given before it
//! starts, in a popup beside what asked for it, and the start it sends.
//!
//! The Relays page opens it from a relay's Start, an Input card's ▶, a
//! step's Run this step and a finished run's Run again; the Relays panel
//! opens it for any relay on any node. It never reads either: whoever opens
//! it says which node and relay, where the run starts, and what the node
//! offers (its earlier runs and its repositories), and hears back through
//! [`StartEvent`] when the run started or the form closed.
use super::*;

use ahjo_app_kit::frame::Status;
use ahjo_app_kit::theme::Theme;
use ahjo_relays_contract::{
    Relay, RunProjection,
    commands::{RelayRun, RelayStarted},
};
use gpui::{AnyElement, App, EventEmitter, Focusable, SharedString, Subscription};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Where in its relay a run starts.
pub(crate) enum StartFrom {
    /// At an Input card, by its id.
    Input(String),
    /// At one step, by its id, given only a brief.
    Step(String),
}

/// What the form opens beside.
pub(crate) enum StartAt {
    /// What was pressed.
    Spot(Spot),
    /// A thing its opener draws, as it is next drawn (a start asked for
    /// from another page opens beside the relay's Start).
    Opener(popup::Opener),
}

/// The relay's revision as it is now, if it is read.
pub(crate) type RevNow = Rc<dyn Fn(&App) -> Option<i64>>;

/// What a start is for, as whoever opens the form knows it.
pub(crate) struct StartAsk {
    pub(crate) node: String,
    pub(crate) slug: String,
    /// The relay as read, and its etag: the start says it expects them.
    pub(crate) relay: Relay,
    pub(crate) etag: String,
    pub(crate) from: StartFrom,
    /// The node's runs, which offer earlier outputs and folders.
    pub(crate) runs: Vec<RunProjection>,
    /// The repositories the node's config names; none while being read.
    pub(crate) repositories: Option<Vec<String>>,
    /// The relay's revision now, asked as Start is pressed: a relay
    /// changed since the form opened is not started.
    pub(crate) rev_now: RevNow,
}

/// What the form tells whoever opened it.
pub(crate) enum StartEvent {
    /// The node started the run.
    Started { node: String, run: String },
    /// The form closed without starting one.
    Closed,
}

pub(crate) struct StartForm {
    host: Host,
    node: String,
    slug: String,
    definition: Option<(Relay, String)>,
    /// The Input card it starts at; none for a step's run.
    start_card: Option<String>,
    /// The step it runs alone, if any.
    target: Option<String>,
    runs: Vec<RunProjection>,
    repositories: Option<Vec<String>>,
    rev_now: RevNow,
    starting: bool,
    /// Its popup, while it is open.
    popup: Option<PopupId>,
    keys_ready: bool,
    subs: Vec<Subscription>,
    request_id: String,
    /// A start sent with no answer yet, or none that said what happened:
    /// a retry sends it again as it was.
    uncertain: Option<RelayRun>,
    busy: bool,
    fields: BTreeMap<String, Entity<TextField>>,
    cwd: Entity<TextField>,
    repository: Entity<TextField>,
    base: Entity<TextField>,
    issue: Entity<TextField>,
    paths: Entity<TextField>,
    keep_sessions: bool,
    /// It shows its rarely needed fields.
    start_more: bool,
    missing_input: Option<String>,
    fields_scroll: popup::FormScroll,
    error: Option<String>,
    findings: Vec<String>,
}

impl EventEmitter<StartEvent> for StartForm {}

impl StartForm {
    pub(crate) fn new(host: Host, cx: &mut Context<Self>) -> Self {
        let cwd = cx.new(|cx| TextField::new(cx, "Working folder"));
        // The form says where files will go as the folder is typed.
        cx.observe(&cwd, |_, _, cx| cx.notify()).detach();
        Self {
            host,
            node: String::new(),
            slug: String::new(),
            definition: None,
            start_card: None,
            target: None,
            runs: Vec::new(),
            repositories: None,
            rev_now: Rc::new(|_| None),
            starting: false,
            popup: None,
            keys_ready: false,
            subs: Vec::new(),
            request_id: uuid::Uuid::new_v4().to_string(),
            uncertain: None,
            busy: false,
            fields: BTreeMap::new(),
            cwd,
            repository: cx.new(|cx| TextField::new(cx, "Repository")),
            base: cx.new(|cx| TextField::new(cx, "Base")),
            issue: cx.new(|cx| TextField::new(cx, "Issue reference")),
            paths: cx.new(|cx| TextField::new(cx, "Context paths, one per line").prose()),
            keep_sessions: false,
            start_more: false,
            missing_input: None,
            fields_scroll: Default::default(),
            error: None,
            findings: vec![],
        }
    }

    /// Fills the form for `ask`, empty but for the last folder chosen, and
    /// opens it `at`; an open form takes the new start in place.
    pub(crate) fn prepare(&mut self, ask: StartAsk, at: StartAt, cx: &mut Context<Self>) {
        let StartAsk {
            node,
            slug,
            relay,
            etag,
            from,
            runs,
            repositories,
            rev_now,
        } = ask;
        let (card, target) = match from {
            StartFrom::Input(card) => (Some(card), None),
            StartFrom::Step(step) => (None, Some(step)),
        };
        // Each input's name, the words in its empty field, and whether it
        // takes prose; a step's run takes a brief.
        let fields: Vec<(String, String, bool)> = match &card {
            Some(card) => match relay.input_cards.iter().find(|c| c.id == *card) {
                Some(input) if !input.inputs.is_empty() => input
                    .inputs
                    .iter()
                    .map(|i| {
                        (
                            i.name.clone(),
                            i.name.clone(),
                            i.kind.effective() == ahjo_relays_contract::PortKind::Text,
                        )
                    })
                    .collect(),
                _ => vec![("brief".into(), "brief".into(), true)],
            },
            None => vec![("brief".into(), "Brief".into(), true)],
        };
        self.node = node;
        self.slug = slug;
        self.runs = runs;
        self.repositories = repositories;
        self.rev_now = rev_now;
        self.clear_context(cx);
        self.definition = Some((relay, etag));
        self.target = target;
        self.start_card = card;
        self.request_id = uuid::Uuid::new_v4().to_string();
        self.uncertain = None;
        self.fields = fields
            .into_iter()
            .map(|(name, placeholder, prose)| {
                let field = cx.new(|cx| {
                    let field = TextField::new(cx, &placeholder);
                    if prose { field.prose() } else { field }
                });
                (name, field)
            })
            .collect();
        self.findings.clear();
        self.error = None;
        self.keys_ready = false;
        self.starting = true;
        self.open(at, cx);
        cx.notify();
    }

    /// Puts `values` in the inputs they name, and `folder`, unless empty,
    /// in the folder.
    pub(crate) fn fill(&mut self, values: &[(String, String)], folder: &str, cx: &mut App) {
        if !folder.is_empty() {
            self.cwd
                .update(cx, |field, cx| field.set(folder, false, cx));
        }
        for (name, field) in &self.fields {
            if let Some((_, value)) = values.iter().find(|(given, _)| given == name) {
                field.update(cx, |field, cx| field.set(value, false, cx));
            }
        }
    }

    /// The node's runs as they are now, so what it offers from them
    /// stays current while it is open.
    pub(crate) fn set_runs(&mut self, runs: Vec<RunProjection>, cx: &mut Context<Self>) {
        self.runs = runs;
        cx.notify();
    }

    /// The node's repositories, once read.
    pub(crate) fn set_repositories(
        &mut self,
        repositories: Option<Vec<String>>,
        cx: &mut Context<Self>,
    ) {
        self.repositories = repositories;
        cx.notify();
    }

    /// Says `message` in the form, as a start's own error is said.
    pub(crate) fn say(&mut self, message: String, cx: &mut Context<Self>) {
        self.error = Some(message);
        cx.notify();
    }

    /// The node it starts on.
    pub(crate) fn node(&self) -> &str {
        &self.node
    }

    /// A start was sent and what came of it is not known.
    pub(crate) fn uncertain(&self) -> bool {
        self.uncertain.is_some()
    }

    /// What closing it now would lose, if anything.
    pub(crate) fn unsaved(&self, cx: &App) -> Option<String> {
        if self.uncertain.is_some() {
            return Some("Unconfirmed run start".into());
        }
        if self.starting
            && (self.fields.values().any(|f| !f.read(cx).text.is_empty())
                || self.cwd.read(cx).text != self.last_folder().unwrap_or_default()
                || self.keep_sessions
                || [&self.repository, &self.base, &self.issue, &self.paths]
                    .iter()
                    .any(|f| !f.read(cx).text.is_empty()))
        {
            return Some("Run input".into());
        }
        None
    }

    /// The form is done with: it closes, keeping nothing open.
    pub(crate) fn close(&mut self, cx: &mut App) {
        self.starting = false;
        if let Some(id) = self.popup.take() {
            self.host.close_popup(id, cx);
        }
    }

    fn clear_context(&mut self, cx: &mut App) {
        self.keep_sessions = false;
        self.missing_input = None;
        self.fields_scroll = Default::default();
        for field in [&self.repository, &self.base, &self.issue, &self.paths] {
            field.update(cx, |field, cx| field.set("", false, cx));
        }
        let folder = self.last_folder().unwrap_or_default();
        self.cwd
            .update(cx, |field, cx| field.set(&folder, false, cx));
    }

    /// The node's runs, newest first.
    fn node_runs(&self) -> Vec<&RunProjection> {
        let mut runs: Vec<&RunProjection> = self.runs.iter().collect();
        runs.sort_by(|a, b| b.started_at.cmp(&a.started_at));
        runs
    }

    /// The folder last chosen for a run of this relay, else for any run.
    fn last_folder(&self) -> Option<String> {
        let runs = self.node_runs();
        let chosen = |run: &&&RunProjection| !run.cwd.is_empty() && !made_for(run);
        runs.iter()
            .filter(chosen)
            .find(|run| run.relay_slug == self.slug)
            .or_else(|| runs.iter().find(chosen))
            .map(|run| run.cwd.clone())
    }

    /// Where a run's files go, said before it starts.
    fn files_go(&self, cx: &App) -> String {
        let repository = self.repository.read(cx).text.trim().to_owned();
        let folder = self.cwd.read(cx).text.trim().to_owned();
        if !repository.is_empty() {
            return format!(
                "Files go to a new branch of {repository}, in a checkout Ahjo makes for this run."
            );
        }
        if !folder.is_empty() {
            // The folder field already says where.
            return String::new();
        }
        // Ahjo makes a folder named after the run; where earlier ones are
        // shows where.
        match self
            .node_runs()
            .into_iter()
            .find(|run| made_for(run))
            .and_then(|run| run.cwd.rsplit_once('/').map(|(root, _)| root.to_owned()))
        {
            Some(root) => format!("Files go to a new folder for this run in {root}."),
            None => "Files go to a new folder Ahjo makes for this run.".into(),
        }
    }

    /// Its fields in the order Tab goes through them.
    fn start_order(&self) -> Vec<Entity<TextField>> {
        let mut order: Vec<Entity<TextField>> = self
            .definition
            .as_ref()
            .and_then(|(relay, _)| {
                relay
                    .input_cards
                    .iter()
                    .find(|card| self.start_card.as_deref() == Some(card.id.as_str()))
            })
            .map(|card| {
                card.inputs
                    .iter()
                    .filter_map(|input| self.fields.get(&input.name).cloned())
                    .collect()
            })
            .unwrap_or_default();
        if order.is_empty() {
            order.extend(self.fields.values().cloned());
        }
        order.extend([
            self.issue.clone(),
            self.cwd.clone(),
            self.repository.clone(),
            self.base.clone(),
            self.paths.clone(),
        ]);
        order
    }

    fn setup_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.starting || self.keys_ready {
            return;
        }
        self.keys_ready = true;
        self.subs.clear();
        let order = self.start_order();
        for (index, field) in order.iter().enumerate() {
            let order = order.clone();
            self.subs.push(cx.subscribe_in(
                field,
                window,
                move |form, _, event: &FieldEvent, window, cx| match event {
                    FieldEvent::Submit | FieldEvent::SubmitAlt => form.start(window, cx),
                    FieldEvent::Changed if form.missing_input.is_some() => cx.notify(),
                    FieldEvent::Tab => ahjo_app_kit::widgets::field::focus(
                        &order[(index + 1) % order.len()],
                        window,
                        cx,
                    ),
                    FieldEvent::TabBack => ahjo_app_kit::widgets::field::focus(
                        &order[(index + order.len() - 1) % order.len()],
                        window,
                        cx,
                    ),
                    _ => {}
                },
            ));
        }
    }

    /// Opens beside what started it, or its opener's thing as next drawn,
    /// the keyboard in its first field. A press outside leaves what was
    /// typed; Escape or Cancel closes it, but not while its start is
    /// unanswered.
    fn open(&mut self, at: StartAt, cx: &mut Context<Self>) {
        if self.popup.is_some() {
            return;
        }
        let opener = match at {
            StartAt::Spot(spot) => return self.open_at(spot, cx),
            StartAt::Opener(opener) => opener,
        };
        let (open, missed) = (cx.entity().downgrade(), cx.entity().downgrade());
        opener.when_drawn(
            cx,
            move |spot, _, cx| {
                let _ = open.update(cx, |form, cx| {
                    if form.popup.is_none() {
                        form.open_at(spot, cx)
                    }
                });
            },
            move |cx| {
                let _ = missed.update(cx, |form, cx| {
                    form.starting = false;
                    form.fields.clear();
                    let words = "The start form did not open: the relay's Start was not shown.";
                    form.host.report(Status::failure(words), cx);
                    cx.emit(StartEvent::Closed);
                    cx.notify();
                });
            },
        );
        cx.notify();
    }

    fn open_at(&mut self, spot: Spot, cx: &mut Context<Self>) {
        let view = popup::drawn(
            &cx.entity(),
            |form: &mut Self, window, cx| form.render_form(window, cx),
            cx,
        );
        let (asked, closed) = (cx.entity().downgrade(), cx.entity().downgrade());
        let mut start = Popup::beside(spot, view)
            .outside(Outside::Keep)
            .may_close(move |_, cx| {
                asked
                    .read_with(cx, |form, _| !form.busy && form.uncertain.is_none())
                    .unwrap_or(true)
            })
            .on_dismiss(move |_, cx| {
                let _ = closed.update(cx, |form, cx| form.closed(cx));
            });
        if let Some(first) = self.start_order().first() {
            start = start.focus(first.read(cx).focus_handle(cx));
        }
        self.popup = self.host.popup(start, cx);
    }

    /// Its popup closed: what was typed goes.
    fn closed(&mut self, cx: &mut Context<Self>) {
        if self.popup.take().is_none() {
            return;
        }
        self.starting = false;
        self.fields.clear();
        self.error = None;
        self.findings.clear();
        cx.emit(StartEvent::Closed);
        cx.notify();
    }

    /// Start pressed: the run is asked for, unless a required input is
    /// empty or the relay changed since the form opened. A start whose
    /// outcome is unknown sends the same request again.
    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some((m, etag)) = self.definition.as_ref() else {
            return;
        };
        self.missing_input = None;
        if self.uncertain.is_none() && (self.rev_now)(cx) != Some(m.rev) {
            self.findings = vec!["The relay changed since this dialog opened. Cancel and start again to see what would run.".into()];
            cx.notify();
            return;
        }
        let etag = etag.clone();
        let target = self.target.clone();
        let input_card_id = if target.is_none() {
            self.start_card.clone().unwrap_or_default()
        } else {
            String::new()
        };
        // An uncertain start must retry its exact body. For a fresh start,
        // tell the user about missing required inputs before sending it.
        let input = m.input_cards.iter().find(|card| card.id == input_card_id);
        if self.uncertain.is_none()
            && target.is_none()
            && let Some(card) = input
        {
            let required: Vec<&str> = if card.inputs.is_empty() {
                vec!["brief"]
            } else {
                card.inputs
                    .iter()
                    .filter(|i| i.required)
                    .map(|i| i.name.as_str())
                    .collect()
            };
            if let Some(name) = required.into_iter().find(|name| {
                self.fields
                    .get(*name)
                    .is_none_or(|field| field.read(cx).text.trim().is_empty())
            }) {
                self.missing_input = Some(name.to_owned());
                if let Some(field) = self.fields.get(name) {
                    ahjo_app_kit::widgets::field::focus(field, window, cx);
                }
                self.fields_scroll.reveal(name, window, cx);
                self.findings.clear();
                self.error = None;
                cx.notify();
                return;
            }
        }
        let values = self
            .fields
            .iter()
            .filter_map(|(name, field)| {
                let value = &field.read(cx).text;
                if value.trim().is_empty() {
                    return None;
                }
                let kind = input
                    .and_then(|card| card.inputs.iter().find(|i| i.name == *name))
                    .map(|i| i.kind.as_str())
                    .unwrap_or("text");
                Some((
                    name.clone(),
                    if matches!(kind, "file" | "folder") {
                        value.trim().to_owned()
                    } else {
                        value.clone()
                    },
                ))
            })
            .collect();
        let start = RelayRun {
            relay: self.slug.clone(),
            input: (!input_card_id.is_empty()).then_some(input_card_id),
            from: target,
            expected_rev: Some(m.rev),
            expected_etag: Some(etag),
            inputs: values,
            actor: Some("user".into()),
            request_id: Some(self.request_id.clone()),
            rerun_of: None,
            cwd: Some(self.cwd.read(cx).text.clone()),
            repository: Some(self.repository.read(cx).text.clone()),
            base: Some(self.base.read(cx).text.clone()),
            keep_sessions: self.keep_sessions,
            issue: Some(self.issue.read(cx).text.clone()),
            context_paths: self
                .paths
                .read(cx)
                .text
                .lines()
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(str::to_owned)
                .collect(),
        };
        let start = self.uncertain.clone().unwrap_or(start);
        self.uncertain = Some(start.clone());
        self.busy = true;
        self.error = None;
        self.findings.clear();
        let node = self.node.clone();
        let request_id = self.request_id.clone();
        let asked = self.host.call(NodeId(node.clone()), start, cx);
        cx.spawn(async move |this, cx| {
            let result = asked.await;
            let _ = this.update(cx, |form, cx| {
                // A form filled for another start since takes no answer
                // for this one.
                if form.request_id != request_id {
                    return;
                }
                form.busy = false;
                match start_answer(result) {
                    StartAnswer::Started(run) => {
                        form.uncertain = None;
                        cx.emit(StartEvent::Started { node, run });
                    }
                    StartAnswer::Refused(error) => {
                        form.uncertain = None;
                        form.refused(error);
                    }
                    StartAnswer::Unknown(reason) => {
                        form.error = Some(format!(
                            "Start outcome unknown: {reason}. Retry the same request."
                        ))
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The node would not start the run: why, each finding under the card
    /// it is about.
    fn refused(&mut self, error: ahjo_core::Error) {
        let Some(findings) = ahjo_relays_contract::admission_findings(&error) else {
            self.error = Some(error.message);
            return;
        };
        self.error = Some(if findings.is_empty() {
            format!("The run could not start: {}", error.message)
        } else {
            "The run could not start:".into()
        });
        let relay = self.definition.as_ref().map(|(relay, _)| relay);
        self.findings = findings
            .iter()
            .map(|finding| {
                if finding.card_id.is_empty() {
                    finding.message.clone()
                } else {
                    let name = relay
                        .map(|m| m.card_name(&finding.card_id))
                        .unwrap_or(&finding.card_id);
                    format!("{name}: {}", finding.message)
                }
            })
            .collect();
    }

    /// Where an input's value can come from besides typing: a file picked
    /// on this device, or what an earlier run produced.
    fn input_sources(
        &self,
        t: &Theme,
        name: &str,
        kind: &str,
        field: &Entity<TextField>,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let mut row = div().flex().flex_wrap().items_center().gap(px(TAB_GAP));
        let mut any = kind == "file";
        if kind == "file" {
            let field = field.clone();
            let selector = format!("run-input-{name}-choose");
            row = row.child(
                kit::button(
                    t,
                    SharedString::from(selector.clone()),
                    "Choose file…",
                    Kind::Quiet,
                )
                .debug_selector(move || selector.clone())
                .on_click(cx.listener(move |form, _, window, cx| {
                    let field = field.clone();
                    ahjo_app_kit::widgets::path_picker::pick(
                        form.host.clone(),
                        "Choose a file",
                        window,
                        cx,
                        move |_, paths, cx| {
                            if let Some(path) = paths.first() {
                                let path = path.to_string_lossy().into_owned();
                                field.update(cx, |f, cx| f.set(&path, false, cx));
                            }
                            cx.notify();
                        },
                    );
                })),
            );
        }
        let runs = crate::store::run_state::earlier_outputs(self.runs.iter(), kind, &self.slug, 6);
        if !runs.is_empty() {
            any = true;
            row = row.child(kit::note(t, "From earlier runs:", None));
        }
        for (index, (label, value)) in runs.into_iter().enumerate() {
            let field = field.clone();
            let selector = format!("run-input-{name}-earlier-{index}");
            let tip = value.clone();
            row = row.child(
                kit::button(t, SharedString::from(selector.clone()), label, Kind::Quiet)
                    .debug_selector(move || selector.clone())
                    // Held inside the form; the whole value is in its tip.
                    .max_w_full()
                    .justify_start()
                    .truncate()
                    .tooltip(kit::tip(tip))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        field.update(cx, |f, cx| f.set(&value, false, cx));
                        cx.notify();
                    })),
            );
        }
        any.then_some(row)
    }

    /// The form, in its popup.
    fn render_form(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.setup_keys(window, cx);
        let t = &theme(cx).clone();
        if !self.starting {
            return None;
        }
        let title = self
            .definition
            .as_ref()
            .map(|(m, _)| {
                if m.title.trim().is_empty() {
                    m.slug.clone()
                } else {
                    m.title.clone()
                }
            })
            .unwrap_or_default();
        let mut form = div().p(px(PAD)).flex().flex_col().gap(px(TAB_GAP)).child(
            div()
                .pb(px(TAB_GAP))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(format!("Start {title}")),
        );
        let declared = self.definition.as_ref().and_then(|(relay, _)| {
            relay
                .input_cards
                .iter()
                .find(|card| self.start_card.as_deref() == Some(card.id.as_str()))
        });
        let names: Vec<&str> = match declared {
            Some(card) if self.target.is_none() && !card.inputs.is_empty() => card
                .inputs
                .iter()
                .map(|input| input.name.as_str())
                .collect(),
            _ => self.fields.keys().map(String::as_str).collect(),
        };
        for name in names {
            let Some(field) = self.fields.get(name) else {
                continue;
            };
            let input =
                declared.and_then(|card| card.inputs.iter().find(|input| input.name == name));
            let required =
                input.is_some_and(|input| input.required) || (name == "brief" && input.is_none());
            let description = input
                .map(|input| input.description.as_str())
                .or_else(|| declared.map(|card| card.input_hint.as_str()))
                .unwrap_or("");
            let kind = input
                .map(|input| input.kind.as_str())
                .filter(|kind| !kind.is_empty())
                .unwrap_or("text");
            let selector = format!("run-input-{name}");
            let label = kit::label(
                t,
                format!("{name}{}", if required { "" } else { " (optional)" }),
            );
            form = form.child(self.fields_scroll.field(name, label));
            if self.missing_input.as_deref() == Some(name) && field.read(cx).text.trim().is_empty()
            {
                let error_selector = format!("run-required-{name}");
                form = form.child(
                    div()
                        .text_color(t.error)
                        .debug_selector(move || error_selector.clone())
                        .child(ahjo_app_kit::widgets::select::label(
                            format!("required-{name}"),
                            format!("{name} is required."),
                        )),
                );
            }
            form = form.child(
                div()
                    .debug_selector(move || selector.clone())
                    .child(field.clone()),
            );
            if !description.is_empty() {
                form = form.child(div().text_color(t.dim).child(description.to_owned()));
            }
            form = form.children(self.input_sources(t, name, kind, field, cx));
        }
        let cwd = self.cwd.clone();
        form = form
            .child(kit::label(t, "Folder"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(TAB_GAP))
                    .child(div().flex_1().min_w_0().child(self.cwd.clone()))
                    .child(
                        kit::button(t, "run-cwd-choose", "Choose…", Kind::Quiet)
                            .debug_selector(|| "run-cwd-choose".into())
                            .on_click(cx.listener(move |form, _, window, cx| {
                                let cwd = cwd.clone();
                                ahjo_app_kit::widgets::path_picker::pick_folder(
                                    form.host.clone(),
                                    "Choose the working folder",
                                    window,
                                    cx,
                                    move |_, paths, cx| {
                                        if let Some(path) = paths.first() {
                                            let path = path.to_string_lossy().into_owned();
                                            cwd.update(cx, |f, cx| f.set(&path, false, cx));
                                        }
                                        cx.notify();
                                    },
                                );
                            })),
                    ),
            )
            .child(
                div()
                    .when(self.files_go(cx).is_empty(), |d| d.hidden())
                    .debug_selector(|| "run-files-go".into())
                    .text_size(px(size::SMALL))
                    .text_color(t.dim)
                    .child(self.files_go(cx)),
            );
        // What few runs need waits behind one line, open once any of it
        // holds something.
        let more = self.start_more
            || self.keep_sessions
            || !self.repository.read(cx).text.trim().is_empty()
            || !self.issue.read(cx).text.trim().is_empty()
            || !self.paths.read(cx).text.trim().is_empty();
        if !more {
            form = form.child(
                div().flex().pt(px(TAB_GAP)).child(
                    kit::button(t, "run-start-more", "More…", Kind::Quiet)
                        .debug_selector(|| "run-start-more".into())
                        .on_click(cx.listener(|form, _, _, cx| {
                            form.start_more = true;
                            cx.notify();
                        })),
                ),
            );
        } else {
            if self.repositories.as_ref().is_some_and(|r| !r.is_empty())
                || !self.repository.read(cx).text.trim().is_empty()
            {
                form = form.child(kit::label(t, "Repository")).child(
                    super::staffing::repository_picker(
                        t,
                        &self.repository,
                        self.repositories.as_deref(),
                        "run-repository",
                        cx,
                    ),
                );
            }
            // A base names where a repository's branch starts; without
            // one it means nothing.
            if !self.repository.read(cx).text.trim().is_empty() {
                form = form
                    .child(kit::label(t, "Base"))
                    .child(div().child(self.base.clone()));
            }
            form = form
                .child(kit::label(t, "Issue"))
                .child(div().child(self.issue.clone()))
                .child(kit::label(t, "Context paths"))
                .child(
                    div()
                        .debug_selector(|| "run-context-paths".into())
                        .child(self.paths.clone()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(TAB_GAP))
                        .child(
                            kit::toggle(t, "run-keep-sessions", self.keep_sessions)
                                .debug_selector(|| "run-keep-sessions".into())
                                .on_click(cx.listener(|form, _, _, cx| {
                                    if !form.busy && form.uncertain.is_none() {
                                        form.keep_sessions = !form.keep_sessions;
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(kit::label(t, "Keep seat sessions after the run")),
                );
        }
        if self.uncertain.is_some() && !self.busy {
            form = form.child("Retry sends the same start request and its original values.");
        }
        form = form.when_some(self.error.clone(), |d, e| {
            let message = self
                .definition
                .as_ref()
                .map(|(relay, _)| crate::store::validation::readable_message(relay, &e))
                .unwrap_or(e);
            d.child(
                div()
                    .text_color(t.error)
                    .child(ahjo_app_kit::widgets::select::label("start-error", message)),
            )
        });
        for (i, finding) in self.findings.iter().enumerate() {
            let selector = format!("run-finding-{i}-{finding}");
            let display = self
                .definition
                .as_ref()
                .map(|(relay, _)| crate::store::validation::readable_message(relay, finding))
                .unwrap_or_else(|| finding.clone());
            form = form.child(
                div()
                    .debug_selector(move || selector.clone())
                    .text_color(t.error)
                    .child(display),
            );
        }
        let mut actions = div()
            .p(px(PAD))
            .flex_none()
            .flex()
            .justify_end()
            .gap(px(PAD))
            .debug_selector(|| "run-start-actions".into());
        if !self.busy && self.uncertain.is_none() {
            actions = actions.child(
                kit::button(t, "run-cancel", "Cancel", Kind::Quiet)
                    .debug_selector(|| "run-cancel".into())
                    .on_click(cx.listener(|form, _, _, cx| {
                        if let Some(id) = form.popup {
                            form.host.close_popup(id, cx);
                        }
                    })),
            );
        }
        actions = actions.child(
            kit::button(t, "run-start", "Start", Kind::Primary)
                .debug_selector(|| "run-start".into())
                .on_click(cx.listener(|form, _, window, cx| form.start(window, cx))),
        );
        let dialog = self
            .fields_scroll
            .form("start-fields", form, actions)
            .debug_selector(|| "start-dialog".into())
            .w(px(size::NOTICE))
            .max_h(px(START_FORM_MAX));
        Some(dialog.into_any_element())
    }
}

enum StartAnswer {
    Started(String),
    Refused(ahjo_core::Error),
    Unknown(String),
}
fn start_answer(result: Result<RelayStarted, ahjo_core::Error>) -> StartAnswer {
    match result {
        Ok(answer) if !answer.run_id.is_empty() => StartAnswer::Started(answer.run_id),
        Ok(_) => StartAnswer::Unknown("the node did not name the run".into()),
        Err(error)
            if matches!(
                error.code.as_str(),
                "unreachable" | "unanswered" | "invalid_response"
            ) =>
        {
            StartAnswer::Unknown(error.message)
        }
        Err(error) => StartAnswer::Refused(error),
    }
}
/// A run in the folder Ahjo made for it, named after the run.
fn made_for(run: &RunProjection) -> bool {
    run.repository.is_empty() && run.cwd.ends_with(&format!("/{}", run.run_id))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_start_without_an_answer_stays_unknown_until_the_node_answers() {
        assert!(matches!(
            start_answer(Err(ahjo_core::Error::new("unanswered", "lost"))),
            StartAnswer::Unknown(_)
        ));
        assert!(matches!(
            start_answer(Err(ahjo_core::Error::new(
                "invalid_response",
                "bad response"
            ))),
            StartAnswer::Unknown(_)
        ));
        assert!(
            matches!(start_answer(Ok(RelayStarted { node: "n".into(), run_id: "run_1".into() })), StartAnswer::Started(id) if id == "run_1")
        );
        assert!(matches!(
            start_answer(Err(ahjo_core::Error::new("conflict", "changed"))),
            StartAnswer::Refused(_)
        ));
    }
}
