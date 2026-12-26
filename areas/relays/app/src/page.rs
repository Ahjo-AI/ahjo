mod activity;
mod attempts_grid;
mod board_links;
mod canvas;
mod card_panel;
mod comments;
mod editor_diff;
mod edits;
mod end_wire_panel;
mod flow_view;
mod gate_panel;
mod manage;
mod navigator;
mod relays_panel;
mod run;
mod run_card;
mod run_conversation;
mod run_panel;
mod run_step;
mod run_summary;
mod run_timeline;
mod run_view;
mod staffing;
mod start_form;
mod step_columns;
mod text_panel;
mod validation;
mod waiting;
use crate::store::{Frame, Store, canvas as board, undo};
use ahjo_app_kit::popup::{self, OpensPopupOnClick, Outside, Popup, PopupId, Spot};
use ahjo_app_kit::{
    Host, Page,
    theme::{size, theme},
    widgets::{
        field::{FieldEvent, TextField},
        kit::{self, Kind},
        pane,
    },
};
use ahjo_core::{Error, NodeId};
use ahjo_relays_contract::commands::{
    LayoutEdit, LayoutShow, RelayComment, RelayDefinition, RelayReply, RelayShow, RelayShown,
};
use ahjo_relays_contract::flow;
use ahjo_relays_contract::{EditLayout, Formation, RelayChange, WATCH, WATCH_RUNS};
use gpui::{
    AppContext, Context, Div, Entity, FocusHandle, FontWeight, IntoElement, KeyDownEvent,
    MouseButton, Render, SystemNotification, Window, div, prelude::*, px,
};

const PAD: f32 = 12.;
const START_FORM_MAX: f32 = 680.;
const TAB_GAP: f32 = 6.;
const EDGE: f32 = 2.;
/// How long after the last keystroke the drawer applies an edit.
const APPLY_AFTER: std::time::Duration = std::time::Duration::from_millis(600);
/// How long a relay is read before the page says that it is.
const READING_SAID: std::time::Duration = std::time::Duration::from_millis(400);
/// Flow, the relay in words, as a panel beside its board.
const FLOW_W: f32 = 380.;
/// The least a detail opens with Flow beside the board in: the board keeps
/// room to show a relay's shape. Narrower, Flow waits behind its toggle.
const FLOW_AT: f32 = FLOW_W + 680.;
pub struct RelaysPage {
    host: Host,
    me: gpui::WeakEntity<Self>,
    /// The Relays panel, made the first time Ctrl+Shift+R opens it, so it
    /// keeps its view while put away.
    relays_panel: Option<Entity<relays_panel::RelaysPanel>>,
    /// The open card's panel, made the first time a card opens, and
    /// whether it is lent to the window's edge panel now.
    card_panel: Option<Entity<card_panel::CardPanel>>,
    is_panel_lent: bool,
    /// A card was chosen since the panel was lent: its tab comes forward,
    /// over what else was opened there.
    is_card_chosen: bool,
    /// The details card open on a run's board, and the card it is about.
    details: Option<(PopupId, String)>,
    details_opened: u64,
    details_focus: FocusHandle,
    /// The lent card panel stands in columns (a step on a run).
    is_panel_wide: bool,
    focus: FocusHandle,
    state: Store,
    validation: crate::store::validation::Validation,
    navigator: navigator::Navigator,
    manage: manage::Manage,
    canvas: canvas::View,
    /// The board's pan, card or wire while the pointer holds it.
    board_drag: ahjo_app_kit::widgets::drag::Held<canvas::Drag>,
    /// The board drawn last frame, a run's or the relay's, if any.
    board_shown: Option<bool>,
    /// Flow beside the board, as the user last left it; until then,
    /// open when the detail is wide enough for both.
    flow_open: Option<bool>,
    /// The panel shows Flow, the relay in words, instead of Activity.
    flow_words: bool,
    /// The relay's head as last drawn, for what goes into its menu.
    head_fold: pane::Fold<flow_view::HeadAct>,
    activity: activity::ActivityUi,
    /// The cards the change chosen in Activity touched, marked on the board.
    activity_marks: Vec<String>,
    /// The list of what a relay still lacks, under its board.
    todo_open: bool,
    /// The card chosen in Flow or on the board, marked on both, and the
    /// Delete key's once no panel is open.
    flow_focus: Option<String>,
    /// What was done to the board while a write was under way, each with
    /// what to call it, and that write's own change.
    waiting: std::collections::VecDeque<(String, waiting::Waiting)>,
    in_flight: Option<waiting::Waiting>,
    /// What was refused since the last change made with nothing being saved,
    /// each said once, with how many times it was.
    refused: Vec<(String, usize)>,
    flow_scroll: gpui::ScrollHandle,
    /// Where each step stood in Flow at the last draw, to scroll to it.
    flow_places: std::rc::Rc<std::cell::RefCell<std::collections::HashMap<String, f32>>>,
    /// The step editor shows what few steps need.
    editor_more: bool,
    /// The window the page is in, for a field's Tab to move the keyboard.
    window: gpui::AnyWindowHandle,
    comments_ui: comments::CommentsUi,
    run: run::RunUi,
    generation: u64,
    editor: Option<Editor>,
    title: Entity<TextField>,
    goal: Entity<TextField>,
    extra: Entity<TextField>,
    repository: Entity<TextField>,
    issue: Entity<TextField>,
    files: Entity<TextField>,
    links: Entity<TextField>,
    check: Entity<TextField>,
    check_version: Entity<TextField>,
    check_value: Entity<TextField>,
    history: undo::History,
    writing: bool,
    agents: Option<ahjo_harness_contract::agents::ListedSavedAgents>,
    /// The sessions the Sessions page hears, so an open seat's screen is
    /// read while its session writes.
    sessions: Option<Entity<ahjo_terminals_contract::SessionList>>,
    /// The repositories the node's config names, for a step's Repository.
    repositories: Option<Vec<String>>,
    agent: Entity<TextField>,
    harness: Entity<TextField>,
    model: Entity<TextField>,
    effort: Entity<TextField>,
    seat: Option<String>,
    comment_draft: Entity<TextField>,
    comments: Option<ahjo_relays_contract::document::CommentsDocument>,
    port_label: Entity<TextField>,
    port_kind: Entity<TextField>,
    port: Option<String>,
    limit: Option<String>,
    limit_title: Entity<TextField>,
    limit_attempts: Entity<TextField>,
    limit_seconds: Entity<TextField>,
    limit_warn: Entity<TextField>,
    limit_tokens: Entity<TextField>,
    limit_spent: Entity<TextField>,
    reply_id: Option<String>,
    comment_base: String,
    comments_etag: Option<String>,
    comment_saving: bool,
    wanted: Option<Wanted>,
    /// A run output on its way into the start form of the relay opening.
    carry: Option<(String, String)>,
    /// A step to inspect in the run shown once its board is read: an attempt
    /// link pressed on a board not yet open.
    pub(super) inspect_when_read: Option<String>,
    reveal_card: Option<String>,
    /// A step or End being added: once it exists, wire it from this port
    /// (if any); a step then opens in the editor.
    new_step: Option<(board::Kind, Option<String>)>,
    /// The write under way wires a card just added: one Undo takes both.
    wires_new: bool,
    /// The user asked to run this relay while it could not: what it
    /// still lacks now reads as a problem rather than as a to-do.
    run_tried: bool,
    /// The card or a run's step whose panel this very click on the page
    /// closed: a step it adds comes after that card, and the way back to a
    /// run it leaves remembers that step.
    card_left: Option<String>,
    /// The step just added, for Ctrl+Z in its fields ([`Self::undo_added`]).
    step_added: Option<String>,
    /// That step's panel is on its way, and its Title takes the keyboard.
    names_step: bool,
    /// That click while the card's edits are being saved: its panel closes
    /// once they are, and then what was clicked happens.
    leaving: Option<Leaving>,
    /// The last press was on Undo or Redo: they work on the open card,
    /// which stays.
    history_pressed: bool,
    /// The open relay's layout is on its way: its board waits for it.
    layout_reading: bool,
    /// The relay has been read for long enough to say so.
    is_reading_slow: bool,
    /// The head's "…" button, where a key's question about the relay opens.
    head_more: popup::Opener,
    /// What was picked for each seat while another write was in flight, one
    /// entry per seat, put on that seat in turn as writes end.
    staff_pending: Vec<staffing::StaffPick>,
    seen_run_snapshots: std::collections::BTreeSet<String>,
    /// What each model costs, as the user keeps it in Settings.
    prices: crate::store::prices::Prices,
}
#[derive(Clone, Copy)]
enum EditKind {
    Step,
    Input,
    Gate,
    End,
}
impl EditKind {
    /// What card `id` of `relay` is, if it has it.
    fn of(relay: &ahjo_relays_contract::Relay, id: &str) -> Option<Self> {
        if relay.steps.iter().any(|c| c.id == id) {
            Some(Self::Step)
        } else if relay.input_cards.iter().any(|c| c.id == id) {
            Some(Self::Input)
        } else if relay.gates.iter().any(|c| c.id == id) {
            Some(Self::Gate)
        } else if relay.ends.iter().any(|c| c.id == id) {
            Some(Self::End)
        } else {
            None
        }
    }
    fn word(self) -> &'static str {
        match self {
            Self::Step => "Step",
            Self::Input => "Input",
            Self::Gate => "Gate",
            Self::End => "End",
        }
    }
}
#[derive(Clone, Copy)]
enum WriteMode {
    Edit,
    /// Written after a write it waited for: the notice that write left
    /// stays.
    Queued,
}
/// A value each run supplies, as an input's panel edits it.
struct InputDraft {
    name: Entity<TextField>,
    description: Entity<TextField>,
    kind: Entity<TextField>,
    required: bool,
}
struct OutputDraft {
    name: Entity<TextField>,
    description: Entity<TextField>,
    kind: Entity<TextField>,
    required: bool,
    from: Entity<TextField>,
}
#[derive(Clone, Debug)]
struct Wanted {
    what: String,
    id: String,
    node: Option<NodeId>,
    part: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct EditorSnapshot {
    fields: Vec<String>,
    inputs: Vec<(String, String, String, bool)>,
    outputs: Vec<(String, String, String, bool, String)>,
}
impl EditorSnapshot {
    fn accept_fields(&mut self, submitted: &Self, range: std::ops::Range<usize>) {
        self.fields[range.clone()].clone_from_slice(&submitted.fields[range]);
    }
}
struct Editor {
    kind: EditKind,
    id: String,
    rev: i64,
    etag: String,
    busy: bool,
    error: Option<String>,
    deleting: bool,
    baseline: Option<EditorSnapshot>,
    inputs: Vec<InputDraft>,
    outputs: Vec<OutputDraft>,
    /// The save under way applies an edit and leaves the drawer open.
    keep_open: bool,
    /// Counts edits, so only the last of a burst saves.
    edits: u64,
}
type Next = Box<dyn FnOnce(&mut RelaysPage, &mut Context<RelaysPage>)>;
/// A card left by a click elsewhere while its edits are saved.
#[derive(Default)]
struct Leaving {
    /// They were sent, so an error now is theirs.
    is_saving: bool,
    /// Something was refused since: the card stays.
    is_refused: bool,
    /// What that click asks for, once they are.
    next: Option<Next>,
}
impl RelaysPage {
    fn prices_kept(host: &Host, cx: &gpui::App) -> crate::store::prices::Prices {
        let kept: serde_json::Value = host.setting(cx).unwrap_or_default();
        crate::store::prices::Prices::read(&kept)
    }
    pub fn new(host: Host, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let run = run::RunUi::new(host.clone(), cx);
        let prices = Self::prices_kept(&host, cx);
        let page = Self {
            prices,
            host,
            me: cx.weak_entity(),
            relays_panel: None,
            card_panel: None,
            is_panel_lent: false,
            is_card_chosen: false,
            details: None,
            details_opened: 0,
            details_focus: cx.focus_handle(),
            is_panel_wide: false,
            focus: cx.focus_handle(),
            state: Store::default(),
            validation: Default::default(),
            navigator: navigator::Navigator::new(cx),
            manage: manage::Manage::default(),
            canvas: canvas::View::default(),
            board_drag: ahjo_app_kit::widgets::drag::Held::new(cx),
            board_shown: None,
            flow_open: None,
            flow_words: false,
            head_fold: Default::default(),
            activity: activity::ActivityUi::default(),
            activity_marks: vec![],
            todo_open: false,
            editor_more: false,
            window: window.window_handle(),
            comments_ui: comments::CommentsUi::default(),
            run,
            generation: 0,
            editor: None,
            title: cx.new(|cx| TextField::new(cx, "Step title")),
            goal: cx.new(|cx| TextField::new(cx, "Description").prose()),
            extra: cx.new(|cx| TextField::new(cx, "Environment or outcome")),
            repository: cx.new(|cx| TextField::new(cx, "Repository")),
            issue: cx.new(|cx| TextField::new(cx, "Issue reference")),
            files: cx.new(|cx| TextField::new(cx, "One file per line").prose()),
            links: cx.new(|cx| TextField::new(cx, "One link per line").prose()),
            check: cx.new(|cx| TextField::new(cx, "Check profile")),
            check_version: cx.new(|cx| TextField::new(cx, "Profile version")),
            check_value: cx.new(|cx| TextField::new(cx, "Check value")),
            history: undo::History::default(),
            writing: false,
            agents: None,
            sessions: None,
            repositories: None,
            agent: cx.new(|cx| TextField::new(cx, "Saved agent id")),
            harness: cx.new(|cx| TextField::new(cx, "Harness")),
            model: cx.new(|cx| TextField::new(cx, "Model")),
            effort: cx.new(|cx| TextField::new(cx, "Effort")),
            seat: None,
            comment_draft: cx
                .new(|cx| ahjo_app_kit::widgets::comment::text(comments::COMMENT_KEYS, cx)),
            comments: None,
            port_label: cx.new(|cx| TextField::new(cx, "Port label")),
            port_kind: cx.new(|cx| TextField::new(cx, "text, file, or folder")),
            port: None,
            limit: None,
            limit_title: cx.new(|cx| TextField::new(cx, "Limit name")),
            limit_attempts: cx.new(|cx| TextField::new(cx, "Attempts")),
            limit_seconds: cx.new(|cx| TextField::new(cx, "Seconds")),
            limit_warn: cx.new(|cx| TextField::new(cx, "Warn after seconds")),
            limit_tokens: cx.new(|cx| TextField::new(cx, "Tokens")),
            limit_spent: cx.new(|cx| TextField::new(cx, "fail or best")),
            reply_id: None,
            comment_base: String::new(),
            comments_etag: None,
            comment_saving: false,
            wanted: None,
            carry: None,
            inspect_when_read: None,
            reveal_card: None,
            flow_focus: None,
            flow_scroll: Default::default(),
            flow_places: Default::default(),
            new_step: None,
            wires_new: false,
            run_tried: false,
            card_left: None,
            waiting: Default::default(),
            in_flight: None,
            refused: Vec::new(),
            step_added: None,
            names_step: false,
            leaving: None,
            history_pressed: false,
            layout_reading: false,
            is_reading_slow: false,
            head_more: Default::default(),
            staff_pending: Vec::new(),
            seen_run_snapshots: Default::default(),
        };
        for field in [
            &page.title,
            &page.goal,
            &page.extra,
            &page.repository,
            &page.issue,
            &page.files,
            &page.links,
            &page.check,
            &page.check_version,
            &page.check_value,
            &page.agent,
            &page.harness,
            &page.model,
            &page.effort,
            &page.port_label,
            &page.port_kind,
            &page.limit_title,
            &page.limit_attempts,
            &page.limit_seconds,
            &page.limit_warn,
            &page.limit_tokens,
            &page.limit_spent,
            &page.comment_draft,
        ] {
            Self::watch_editor_field(field, cx);
        }
        cx.subscribe(
            &page.comment_draft,
            |page, field, event: &FieldEvent, cx| {
                // Ctrl+Enter keeps the comment, as it sends everywhere else.
                if matches!(event, FieldEvent::SubmitAlt) {
                    page.send_comment_draft(false, cx);
                    return;
                }
                if matches!(event, FieldEvent::Changed)
                    && page.comments_etag.is_none()
                    && field.read(cx).text != page.comment_base
                {
                    page.comments_etag =
                        page.comments.as_ref().map(|comments| comments.etag.clone());
                }
            },
        )
        .detach();
        page.host.channel(WATCH_RUNS, true, cx);
        host_guard(&page.host, cx);
        let mut page = page;
        page.watch_sessions(cx);
        page
    }
    fn report_new_asks(
        &mut self,
        node: &NodeId,
        runs: &[ahjo_relays_contract::RunProjection],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let initial = self.seen_run_snapshots.insert(node.to_string());
        if initial {
            return;
        }
        for run in runs {
            let previous = self
                .state
                .nodes
                .get(node.as_str())
                .and_then(|feed| feed.runs.get(&run.run_id));
            if previous.is_some_and(|old| old.event_count >= run.event_count) || run.r#final {
                continue;
            }
            for gate in &run.waiting_gates {
                if previous.is_some_and(|old| {
                    old.waiting_gates
                        .iter()
                        .any(|g| g.gate_id == gate.gate_id && g.requested_seq == gate.requested_seq)
                }) {
                    continue;
                }
                if !window.is_window_active() {
                    let page = cx.entity().downgrade();
                    let run_id = run.run_id.clone();
                    let run_node = node.clone();
                    self.host.notify(
                        SystemNotification {
                            tag: format!("relay-{}-{}-{}", node, run.run_id, gate.requested_seq)
                                .into(),
                            // Only a run an older node left at a user gate
                            // waits for a person; there it is true.
                            title: format!("{} waits for you", run.relay_slug).into(),
                            body: format!("Gate {} is waiting for your answer", gate.gate_id)
                                .into(),
                            actions: vec![],
                        },
                        move |_, cx| {
                            let _ = page.update(cx, |page, cx| {
                                page.host.show(cx);
                                page.wanted = Some(Wanted {
                                    what: "run".into(),
                                    id: run_id.clone(),
                                    node: Some(run_node.clone()),
                                    part: None,
                                });
                                page.resolve_wanted(cx);
                            });
                        },
                        cx,
                    );
                }
            }
            let blocked_seq = |run: &ahjo_relays_contract::RunProjection| {
                run.events
                    .iter()
                    .rev()
                    .find(|event| event.kind == "run_blocked")
                    .map(|event| event.seq)
            };
            if run.status == "blocked"
                && previous.is_none_or(|old| {
                    old.status != "blocked" || blocked_seq(old) != blocked_seq(run)
                })
                && !window.is_window_active()
            {
                let page = cx.entity().downgrade();
                let run_id = run.run_id.clone();
                let run_node = node.clone();
                self.host.notify(
                    SystemNotification {
                        tag: format!("relay-{}-{}-blocked-{}", node, run.run_id, run.event_count)
                            .into(),
                        title: format!("{} is blocked", run.relay_slug).into(),
                        body: crate::store::run_state::points(run)
                            .first()
                            .map(|p| p.reason.clone())
                            .filter(|why| !why.is_empty())
                            .unwrap_or_else(|| "The run stopped; open it to see why.".into())
                            .into(),
                        actions: vec![],
                    },
                    move |_, cx| {
                        let _ = page.update(cx, |page, cx| {
                            page.host.show(cx);
                            page.wanted = Some(Wanted {
                                what: "run".into(),
                                id: run_id.clone(),
                                node: Some(run_node.clone()),
                                part: None,
                            });
                            page.resolve_wanted(cx);
                        });
                    },
                    cx,
                );
            }
        }
    }
    fn watch_editor_field(field: &Entity<TextField>, cx: &mut Context<Self>) {
        cx.subscribe(field, |page, field, event: &FieldEvent, cx| {
            if matches!(event, FieldEvent::Changed) && page.wanted.is_some() {
                page.resolve_wanted(cx);
            }
            if matches!(event, FieldEvent::Changed) && field != page.comment_draft {
                page.apply_soon(cx);
            }
            match event {
                FieldEvent::Tab => page.focus_beside(&field, 1, cx),
                FieldEvent::TabBack => page.focus_beside(&field, -1, cx),
                // Ctrl+Enter is Done; in a comment it keeps the comment.
                FieldEvent::SubmitAlt if field != page.comment_draft => page.save_step(cx),
                _ => {}
            }
        })
        .detach();
    }
    /// The open card's fields as its panel shows them, from the top.
    fn card_order(&self) -> Vec<Entity<TextField>> {
        let Some(ed) = &self.editor else {
            return Vec::new();
        };
        let relay = self.state.relay.as_ref();
        let runs_command = relay
            .and_then(|m| m.step(&ed.id))
            .is_some_and(|step| step.is_command());
        let more = self.editor_more;
        let mut order = vec![&self.title];
        if !matches!(ed.kind, EditKind::End) && !runs_command {
            order.push(&self.goal);
        }
        for input in &ed.inputs {
            order.extend([&input.name, &input.description, &input.kind]);
        }
        match ed.kind {
            EditKind::Step if more => {
                if !runs_command {
                    order.push(&self.extra);
                }
                order.extend([&self.repository, &self.issue, &self.files, &self.links]);
                order.extend([&self.port_label, &self.port_kind]);
            }
            EditKind::Gate
                if relay
                    .and_then(|m| m.gates.iter().find(|g| g.id == ed.id))
                    .is_some_and(|g| g.kinds.contains(&ahjo_relays_contract::GateKind::Code)) =>
            {
                order.extend([&self.check, &self.check_value]);
                if more {
                    order.extend([&self.check_version, &self.files]);
                }
            }
            _ => {}
        }
        if self.limit.is_some()
            && (matches!(ed.kind, EditKind::Input) || (matches!(ed.kind, EditKind::Step) && more))
        {
            order.extend([
                &self.limit_title,
                &self.limit_attempts,
                &self.limit_seconds,
                &self.limit_warn,
                &self.limit_tokens,
                &self.limit_spent,
            ]);
        }
        for output in &ed.outputs {
            order.extend([
                &output.name,
                &output.description,
                &output.kind,
                &output.from,
            ]);
        }
        if self.comments.is_some() && (more || !matches!(ed.kind, EditKind::Step)) {
            order.push(&self.comment_draft);
        }
        order.into_iter().cloned().collect()
    }
    /// The keyboard goes to the open card's field `by` places from `field`.
    fn focus_beside(&self, field: &Entity<TextField>, by: isize, cx: &mut Context<Self>) {
        let order = self.card_order();
        let Some(at) = order.iter().position(|f| f == field) else {
            return;
        };
        let to = (at as isize + by).rem_euclid(order.len() as isize) as usize;
        let (to, window) = (order[to].clone(), self.window);
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                ahjo_app_kit::widgets::field::focus(&to, window, cx)
            });
        });
    }
    /// The open card as the relay has it now: a draft that cannot be saved
    /// is let go, and the card stays open unless the relay lost it.
    fn discard_card(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.editor.as_ref().filter(|ed| !ed.busy) else {
            return;
        };
        if self.writing {
            return;
        }
        let id = ed.id.clone();
        let base = ed.baseline.as_ref().map(|b| b.fields.clone());
        for (field, text) in self.card_fields().into_iter().zip(base.unwrap_or_default()) {
            field.update(cx, |field, cx| field.set(&text, false, cx));
        }
        self.staff_pending.clear();
        self.state.error = None;
        self.new_change();
        self.editor = None;
        self.load_card(&id, cx);
        cx.notify();
        self.resolve_wanted(cx);
    }
    /// The drawer applies what is typed at once, as staffing does: shortly
    /// after the last keystroke, without closing.
    fn apply_soon(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        editor.edits += 1;
        let (id, edits) = (editor.id.clone(), editor.edits);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(APPLY_AFTER).await;
            let _ = this.update(cx, |page, cx| page.apply_now(&id, edits, cx));
        })
        .detach();
    }
    fn apply_now(&mut self, id: &str, edits: u64, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else {
            return;
        };
        if editor.id != id || editor.edits != edits || editor.deleting {
            return;
        }
        if editor.busy || self.writing {
            // A save is under way; try again once it has had time to land.
            self.apply_soon(cx);
            return;
        }
        let dirty = editor
            .baseline
            .as_ref()
            .is_some_and(|base| *base != self.editor_snapshot(editor, cx));
        if dirty {
            if let Some(editor) = &mut self.editor {
                editor.keep_open = true;
            }
            self.save_editor_merged(cx);
        }
    }
    /// What closing the window would lose: a draft, or what waits for a save
    /// under way.
    fn lost_on_close(&self, cx: &gpui::App) -> Option<String> {
        self.unsaved(cx).or_else(|| self.not_written_yet())
    }
    fn unsaved(&self, cx: &gpui::App) -> Option<String> {
        if let Some(reason) = self.manage_unsaved(cx) {
            return Some(reason);
        }
        if let Some(editor) = &self.editor
            && self.is_editor_dirty(cx)
        {
            return Some(format!("Relay card {}", editor.id));
        }
        if self.comment_saving {
            return Some("Saving a comment".into());
        }
        if self.comment_draft.read(cx).text != self.comment_base {
            return Some("Comment draft".into());
        }
        self.run_unsaved(cx)
    }
    /// The fields every card shares, in the order a snapshot keeps them.
    fn card_fields(&self) -> [Entity<TextField>; 22] {
        [
            &self.title,
            &self.goal,
            &self.extra,
            &self.repository,
            &self.issue,
            &self.files,
            &self.links,
            &self.check,
            &self.check_version,
            &self.check_value,
            &self.agent,
            &self.harness,
            &self.model,
            &self.effort,
            &self.port_label,
            &self.port_kind,
            &self.limit_title,
            &self.limit_attempts,
            &self.limit_seconds,
            &self.limit_warn,
            &self.limit_tokens,
            &self.limit_spent,
        ]
        .map(Entity::clone)
    }
    fn editor_snapshot(&self, editor: &Editor, cx: &gpui::App) -> EditorSnapshot {
        let fields = self
            .card_fields()
            .iter()
            .map(|field| field.read(cx).text.clone())
            .collect();
        let outputs = editor
            .outputs
            .iter()
            .map(|o| {
                (
                    o.name.read(cx).text.clone(),
                    o.description.read(cx).text.clone(),
                    o.kind.read(cx).text.clone(),
                    o.required,
                    o.from.read(cx).text.clone(),
                )
            })
            .collect();
        let inputs = editor
            .inputs
            .iter()
            .map(|i| {
                (
                    i.name.read(cx).text.clone(),
                    i.description.read(cx).text.clone(),
                    i.kind.read(cx).text.clone(),
                    i.required,
                )
            })
            .collect();
        EditorSnapshot {
            fields,
            inputs,
            outputs,
        }
    }
    fn resolve_wanted(&mut self, cx: &mut Context<Self>) {
        let Some(wanted) = self.wanted.clone() else {
            return;
        };
        if self.writing
            || self.editor.as_ref().is_some_and(|e| e.busy)
            || self.unsaved(cx).is_some()
        {
            self.state.error =
                Some("Save or discard the current draft before opening the requested item.".into());
            cx.notify();
            return;
        }
        let live: Vec<String> = self
            .host
            .nodes(cx)
            .into_iter()
            .map(|n| n.id.to_string())
            .collect();
        let Some((node, slug)) = self.state.find_reveal(
            &wanted.what,
            &wanted.id,
            wanted.node.as_ref().map(NodeId::as_str),
            &live,
        ) else {
            return;
        };
        self.wanted = None;
        self.open(node.clone(), slug.clone(), cx);
        if self.state.selected.as_ref() != Some(&(node, slug)) {
            self.wanted = Some(wanted);
            return;
        }
        if wanted.what == "run" {
            self.reveal_run(wanted.id, wanted.part, cx);
        } else {
            self.reveal_card = wanted.part;
            cx.notify();
        }
    }
    /// Whether the page may leave what it shows; when not, it says why.
    fn can_leave(&mut self, cx: &mut Context<Self>) -> bool {
        if self.start_uncertain(cx) {
            let words = "The start outcome is unknown. Retry it before leaving.";
            self.run
                .start
                .update(cx, |form, cx| form.say(words.into(), cx));
        } else if self.unsaved(cx).is_some() {
            self.state.error = Some("Save or discard the current draft before leaving it.".into());
        } else if self.run.busy {
            self.state.error =
                Some("A gate answer is being sent; open it again once it is answered.".into());
        } else if self.writing || self.editor.as_ref().is_some_and(|e| e.busy) {
            self.state.error = Some("The relay is being saved; open it again once saved.".into());
        } else {
            return true;
        }
        cx.notify();
        false
    }
    fn open(&mut self, node: String, slug: String, cx: &mut Context<Self>) {
        if !self.can_leave(cx) {
            return;
        }
        self.navigator.back = None;
        self.reset_run(cx);
        if self.state.selected.as_ref() != Some(&(node.clone(), slug.clone())) {
            self.canvas = canvas::View::default();
            self.board_drag.let_go(cx);
            self.flow_focus = None;
            self.run_tried = false;
            self.todo_open = false;
            self.refused.clear();
        }
        self.reveal_card = None;
        self.leaving = None;
        self.waiting.clear();
        self.in_flight = None;
        self.generation += 1;
        self.state.selected = Some((node.clone(), slug.clone()));
        self.agents = None;
        self.read_agents(node.clone(), cx);
        // Read now, so a form that offers them does not reflow as it opens.
        self.read_repositories(node.clone(), cx);
        self.state.relay = None;
        self.state.relay_etag = None;
        self.validation.clear();
        self.state.clear_layout();
        self.editor = None;
        self.history = undo::History::default();
        self.comments = None;
        self.reply_id = None;
        self.comment_base.clear();
        self.comments_etag = None;
        self.comments_ui = comments::CommentsUi::default();
        self.activity = activity::ActivityUi::default();
        self.activity_marks.clear();
        self.comment_draft
            .update(cx, |field, cx| field.set("", false, cx));
        self.state.error = None;
        self.load_comments(node.clone(), slug.clone(), cx);
        self.load_history(node.clone(), slug.clone(), cx);
        self.read_relay(node.clone(), slug.clone(), cx);
        self.read_layout(node, slug, cx);
        // Most reads are over before words about them could be read.
        self.is_reading_slow = false;
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(READING_SAID).await;
            let _ = this.update(cx, |page, cx| {
                if page.generation == generation && page.state.relay.is_none() {
                    page.is_reading_slow = true;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
    /// Reads the open relay's definition. Why it could not is said in
    /// `unread`, which the page shows with its own Try again.
    fn read_relay(&mut self, node: String, slug: String, cx: &mut Context<Self>) {
        let generation = self.generation;
        self.state.unread.relay = None;
        let relay = read_definition(&self.host, NodeId(node), slug, cx);
        cx.spawn(async move |this, cx| {
            let relay = relay.await;
            let _ = this.update(cx, |page, cx| {
                if page.generation != generation {
                    return;
                }
                match relay {
                    Ok(v) => {
                        page.state.relay_etag = Some(v.etag);
                        page.state.relay = Some(v.relay);
                        if let Some(step) = page.inspect_when_read.take() {
                            page.open_run_card(&step, cx);
                        }
                        if let Some((value, folder)) = page.carry.take() {
                            page.start_with(&value, &folder, cx);
                        }
                    }
                    Err(error) => page.state.unread.relay = Some(error.message),
                }
                cx.notify();
            });
        })
        .detach();
    }
    /// Reads the open relay's layout, as [`Self::read_relay`] does the rest.
    fn read_layout(&mut self, node: String, slug: String, cx: &mut Context<Self>) {
        let generation = self.generation;
        self.state.unread.layout = None;
        self.layout_reading = true;
        let layout = self.host.call(NodeId(node), LayoutShow { relay: slug }, cx);
        cx.spawn(async move |this, cx| {
            let layout = layout.await;
            let _ = this.update(cx, |page, cx| {
                if page.generation != generation {
                    return;
                }
                page.layout_reading = false;
                match layout {
                    Ok(v) => page.state.set_layout(v.layout, v.etag),
                    Err(error) => page.state.unread.layout = Some(error.message),
                }
                cx.notify();
            });
        })
        .detach();
    }
    /// Asks again for what of the open relay could not be read, and for
    /// nothing else: a draft may stand on the part that was. The run shown
    /// over it stays.
    fn retry_unread(&mut self, cx: &mut Context<Self>) {
        let Some((node, slug)) = self.state.selected.clone() else {
            return;
        };
        if self.state.unread.relay.is_some() {
            self.read_relay(node.clone(), slug.clone(), cx);
        }
        if self.state.unread.layout.is_some() {
            self.canvas.invalidate_fit();
            self.read_layout(node, slug, cx);
        }
        cx.notify();
    }
    /// A file edited outside Ahjo can keep its version: once the node says a
    /// relay changed, the open one is read again and shown if it is not the
    /// one shown.
    fn refresh_if_edited(&mut self, cx: &mut Context<Self>) {
        let Some((node, slug)) = self.state.selected.clone() else {
            return;
        };
        let shown = self.state.relay_etag.clone();
        if shown.is_none() || !self.can_refresh(cx) {
            return;
        }
        let generation = self.generation;
        let reading = read_definition(&self.host, NodeId(node.clone()), slug.clone(), cx);
        cx.spawn(async move |this, cx| {
            // One that fails is the next change's, or the user's, to ask.
            let Ok(read) = reading.await else { return };
            let _ = this.update(cx, |page, cx| {
                // Saved here since, so this answer may be the older one.
                let is_current = page.generation == generation && page.state.relay_etag == shown;
                // A file put back from Git can carry a lower version.
                let is_edited = shown.as_ref() != Some(&read.etag);
                if is_current && is_edited && page.can_refresh(cx) {
                    page.open_again(node, slug, cx);
                }
            });
        })
        .detach();
    }
    /// Nothing of the user's stands on the open relay that reading it again
    /// would drop.
    fn can_refresh(&self, cx: &Context<Self>) -> bool {
        self.editor.is_none()
            && !self.writing
            && self.unsaved(cx).is_none()
            && !self.is_showing_run()
    }
    /// A newer version listed reloads the relay, unless a draft is open
    /// over it: a rename being saved brings its own version back.
    fn refresh_selected_if_newer(&mut self, cx: &mut Context<Self>) {
        if self.can_refresh(cx)
            && let Some((node, slug)) = self.state.selected.clone()
            && let Some(relay) = &self.state.relay
            && let Some(listing) = self
                .state
                .nodes
                .get(&node)
                .and_then(|feed| feed.relays.as_ref())
                .and_then(|list| list.iter().find(|item| item.slug == slug))
            && ((!listing.id.is_empty() && listing.id != relay.id)
                || listing.rev.is_some_and(|rev| rev > relay.rev))
        {
            self.open_again(node, slug, cx);
        } else {
            self.refresh_if_edited(cx);
        }
    }
    /// Opens the open relay as it is now. The user did not ask for it, so
    /// what was not saved stays said.
    fn open_again(&mut self, node: String, slug: String, cx: &mut Context<Self>) {
        let said = self.state.error.take();
        self.open(node, slug, cx);
        if self.state.error.is_none() {
            self.state.error = said;
        }
    }
    fn edit_step(&mut self, id: &str, cx: &mut Context<Self>) {
        // The card being edited stays in view beside the editor, and is
        // the one marked in Flow when the editor closes.
        self.canvas.follow(Some(id.to_owned()));
        self.flow_focus = Some(id.to_owned());
        let card = id.to_owned();
        if self.leaves_first(move |p, cx| p.edit_step(&card, cx)) {
            return;
        }
        if self.writing || self.editor.as_ref().is_some_and(|e| e.busy) {
            return;
        }
        if self.unsaved(cx).is_some() {
            self.state.error = Some("Save or discard the current draft first.".into());
            self.is_card_chosen = true;
            cx.notify();
            return;
        }
        self.canvas.wire = None;
        if self.comments_ui.open.is_some() {
            self.comments_ui = comments::CommentsUi::default();
            self.reply_id = None;
            self.comment_base.clear();
            self.comments_etag = None;
            self.comment_draft
                .update(cx, |field, cx| field.set("", false, cx));
        }
        self.load_card(id, cx);
    }
    /// The relay has a step, gate, end or input `id`.
    fn on_board(&self, id: &str) -> bool {
        (self.state.relay.as_ref()).is_some_and(|relay| EditKind::of(relay, id).is_some())
    }
    /// Opens card `id` with what the relay says of it.
    fn load_card(&mut self, id: &str, cx: &mut Context<Self>) {
        self.step_added = None;
        // A port or limit chosen on the card before is not this card's.
        self.leave_port(cx);
        self.leave_limit(cx);
        let Some(m) = &self.state.relay else {
            return;
        };
        let Some(etag) = self.state.relay_etag.clone() else {
            return;
        };
        let (kind, title, goal, extra, brief) = if let Some(f) = m.steps.iter().find(|f| f.id == id)
        {
            let brief = f.brief.clone().unwrap_or_default();
            (
                EditKind::Step,
                f.title.clone(),
                brief.goal.clone(),
                f.node.clone(),
                brief,
            )
        } else if let Some(c) = m.input_cards.iter().find(|c| c.id == id) {
            (
                EditKind::Input,
                c.title.clone(),
                c.goal.clone(),
                // How a run asks the user is chosen on the panel and
                // saved as chosen; no field holds it.
                String::new(),
                Default::default(),
            )
        } else if let Some(g) = m.gates.iter().find(|g| g.id == id) {
            (
                EditKind::Gate,
                g.title.clone(),
                g.criterion.clone(),
                // Who decides is chosen on the gate's panel and saved as
                // chosen; no field holds it.
                String::new(),
                Default::default(),
            )
        } else if let Some(e) = m.ends.iter().find(|e| e.id == id) {
            (
                EditKind::End,
                e.title.clone(),
                String::new(),
                // Done or rejected is chosen on the end's panel and saved
                // as chosen; no field holds it.
                String::new(),
                Default::default(),
            )
        } else {
            return;
        };
        self.title
            .update(cx, |field, cx| field.set(&title, false, cx));
        self.goal
            .update(cx, |field, cx| field.set(&goal, false, cx));
        self.extra
            .update(cx, |field, cx| field.set(&extra, false, cx));
        for (field, value) in [
            (&self.repository, brief.repository.clone()),
            (&self.issue, brief.issue.clone()),
            (&self.files, brief.files.join("\n")),
            (&self.links, brief.links.join("\n")),
        ] {
            field.update(cx, |f, cx| f.set(&value, false, cx));
        }
        if let Some(gate) = m.gates.iter().find(|g| g.id == id) {
            for (field, value) in [
                (&self.check, gate.check.clone()),
                (&self.check_version, gate.check_version.clone()),
                (&self.check_value, gate.check_value.clone()),
                (&self.files, gate.files.join("\n")),
            ] {
                field.update(cx, |f, cx| f.set(&value, false, cx));
            }
        }
        let inputs = m
            .input_cards
            .iter()
            .find(|c| c.id == id)
            .map(|c| {
                c.inputs
                    .iter()
                    .map(|i| {
                        let draft = Self::input_draft(cx);
                        draft.name.update(cx, |f, cx| f.set(&i.name, false, cx));
                        (draft.description).update(cx, |f, cx| f.set(&i.description, false, cx));
                        (draft.kind).update(cx, |f, cx| f.set(i.kind.as_str(), false, cx));
                        InputDraft {
                            required: i.required,
                            ..draft
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        let outputs = m
            .input_cards
            .iter()
            .find(|c| c.id == id)
            .map(|c| {
                c.outputs
                    .iter()
                    .map(|o| {
                        let mut draft = Self::output_draft(cx);
                        for (field, value) in [
                            (&draft.name, o.name.as_str()),
                            (&draft.description, o.description.as_str()),
                            (&draft.kind, o.kind.as_str()),
                            (&draft.from, o.from.as_str()),
                        ] {
                            field.update(cx, |f, cx| f.set(value, false, cx));
                        }
                        draft.required = o.required;
                        draft
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.is_card_chosen = true;
        self.editor = Some(Editor {
            kind,
            id: id.to_owned(),
            rev: m.rev,
            etag,
            busy: false,
            error: None,
            deleting: false,
            baseline: None,
            inputs,
            outputs,
            keep_open: false,
            edits: 0,
        });
        self.seat = m
            .steps
            .iter()
            .find(|f| f.id == id)
            .and_then(|f| f.seats.first())
            .map(|s| s.id.clone());
        if let Some(seat) = m
            .steps
            .iter()
            .find(|f| f.id == id)
            .and_then(|f| f.seats.first())
        {
            for (field, text) in [
                (&self.agent, seat.agent.as_str()),
                (&self.harness, seat.harness.as_str()),
                (&self.model, seat.model.as_str()),
                (&self.effort, seat.effort.as_str()),
            ] {
                field.update(cx, |field, cx| field.set(text, false, cx));
            }
        }
        if matches!(kind, EditKind::Step)
            && let Some((node, _)) = self.state.selected.clone()
        {
            self.read_agents(node.clone(), cx);
            self.read_repositories(node, cx);
        }
        let snapshot = self
            .editor
            .as_ref()
            .map(|editor| self.editor_snapshot(editor, cx));
        if let Some(editor) = &mut self.editor {
            editor.baseline = snapshot;
        }
        cx.notify();
    }
    fn write_board(&mut self, patch: RelayChange, mode: WriteMode, cx: &mut Context<Self>) {
        let sent = (self.editor.as_ref()).map(|ed| (ed.id.clone(), self.editor_snapshot(ed, cx)));
        if self.is_saving() {
            self.wait(waiting::Waiting::Board {
                patch: Box::new(patch),
                sent,
            });
            return;
        }
        if matches!(mode, WriteMode::Edit) {
            self.new_change();
        }
        self.write_board_sent(patch, mode, sent, cx);
    }
    /// `submitted` is the open card and its fields as they stood when the
    /// change was asked for: what is typed since is still to be saved.
    fn write_board_sent(
        &mut self,
        patch: RelayChange,
        mode: WriteMode,
        submitted: Option<(String, EditorSnapshot)>,
        cx: &mut Context<Self>,
    ) {
        let Some((node, slug)) = self.state.selected.clone() else {
            return;
        };
        let Some(relay) = self.state.relay.clone() else {
            return;
        };
        let Some(etag) = self.state.relay_etag.clone() else {
            return;
        };
        let layout = self
            .state
            .layout
            .as_ref()
            .map(|l| l.cards.as_slice())
            .unwrap_or(&[]);
        let reverse = undo::inverse_change(&relay, layout, &patch).unwrap_or_default();
        let saved_fields = match &patch {
            RelayChange::StaffSeat { .. } => Some(10..14),
            RelayChange::UpdateStep { node: Some(_), .. } => Some(2..3),
            RelayChange::AddPort { .. }
            | RelayChange::UpdatePort { .. }
            | RelayChange::RemovePort { .. } => Some(14..16),
            RelayChange::UpdateLimit(_) | RelayChange::DeleteLimit { .. } => Some(16..22),
            _ => None,
        };
        let deleted_card = waiting::deleted_card(&patch).map(str::to_owned);
        self.writing = true;
        self.in_flight = Some(waiting::Waiting::Board {
            patch: Box::new(patch.clone()),
            sent: None,
        });
        let request = edits::board_edit(slug, vec![patch.clone()], relay.rev, etag);
        let asked = self.host.call(NodeId(node), request, cx);
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let result = asked.await;
            let _ = this.update(cx, |page, cx| {
                if generation != page.generation {
                    return;
                }
                page.writing = false;
                page.in_flight = None;
                let wires_new = std::mem::take(&mut page.wires_new);
                match result {
                    Ok(v) => {
                        let steps = if reverse.is_empty() {
                            undo::answered(&patch, &relay, &v.definition.relay)
                        } else {
                            reverse
                        };
                        if steps.is_empty() {
                            page.history = undo::History::default();
                        }
                        let entry = undo::Entry {
                            label: "edit".into(),
                            steps,
                        };
                        page.history.wrote(undo::Version {
                            rev: v.definition.relay.rev,
                            layout: Some(v.layout_etag.clone()),
                        });
                        match mode {
                            WriteMode::Edit | WriteMode::Queued => page.history.record(entry),
                        }
                        if wires_new {
                            page.history.join_last();
                        }
                        if page
                            .editor
                            .as_ref()
                            .is_some_and(|ed| deleted_card.as_deref() == Some(ed.id.as_str()))
                        {
                            page.editor = None;
                        } else if let Some(ed) = &mut page.editor {
                            if let (Some(base), Some((id, sent)), Some(range)) =
                                (&mut ed.baseline, &submitted, &saved_fields)
                                && *id == ed.id
                            {
                                base.accept_fields(sent, range.clone());
                            }
                            ed.rev = v.definition.relay.rev;
                            ed.etag.clone_from(&v.definition.etag);
                        }
                        page.state.relay_etag = Some(v.definition.etag);
                        page.state.relay = Some(v.definition.relay);
                        page.state.set_layout(v.layout, v.layout_etag);
                        if matches!(mode, WriteMode::Edit) {
                            page.state.error = None;
                        }
                        // What an earlier save lacked is saved now.
                        if !page.is_editor_dirty(cx)
                            && let Some(ed) = &mut page.editor
                        {
                            ed.error = None;
                        }
                        page.created_step(&relay, cx);
                    }
                    Err(e) => {
                        page.new_step = None;
                        let error = format!("{}: {}", e.code, e.message);
                        if matches!(mode, WriteMode::Edit) {
                            page.state.error = None;
                        }
                        if matches!(mode, WriteMode::Queued) || !page.waiting.is_empty() {
                            let what = page.change_words(&patch);
                            page.say_not_saved(&what, &error);
                        } else {
                            page.say_refused(error);
                        }
                    }
                }
                page.staff_picked_meanwhile(cx);
                page.refresh_selected_if_newer(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    /// Choose a step where Flow and the board stand side by side: marked
    /// on both, and brought into view on the other one: chosen on the
    /// board, Flow scrolls to it; chosen in Flow, the board shows it.
    fn choose_in_flow(&mut self, id: &str, from_board: bool, cx: &mut Context<Self>) {
        self.flow_focus = Some(id.to_owned());
        if from_board {
            let top = self.flow_places.borrow().get(id).copied();
            if let Some(top) = top {
                let view = self.flow_scroll.bounds();
                let offset = self.flow_scroll.offset();
                let content = top - f32::from(view.origin.y) - f32::from(offset.y);
                let most = f32::from(self.flow_scroll.max_offset().y);
                let y = (content - size::PAD).clamp(0., most.max(0.));
                self.flow_scroll.set_offset(gpui::point(offset.x, px(-y)));
            }
        } else if let Some(m) = self.state.relay.as_ref() {
            let board = self.shown_board(m, false, cx);
            if let Some(card) = board.cards.iter().find(|c| c.id == id) {
                self.canvas.show((card.x, card.y, card.w, card.h));
            }
        }
        cx.notify();
    }
    /// Ctrl+Z in the fields of the step just added, with nothing written in
    /// them yet: it takes the step away again, as it does on the board.
    pub(crate) fn undo_added(&mut self, cx: &mut Context<Self>) -> bool {
        let is_untouched = (self.editor.as_ref())
            .is_some_and(|ed| ed.edits == 0 && self.step_added.as_deref() == Some(&ed.id));
        if is_untouched {
            self.step_history(false, cx);
        }
        is_untouched
    }
    fn undo(&mut self, redo: bool, cx: &mut Context<Self>) {
        self.step_history(redo, cx);
    }
    fn select_reply(&mut self, id: &str, text: &str, cx: &mut Context<Self>) {
        if self.comment_saving || self.comment_draft.read(cx).text != self.comment_base {
            self.state.error = Some("Save or discard the current comment draft first.".into());
            cx.notify();
            return;
        }
        self.reply_id = Some(id.to_owned());
        self.comment_base = text.to_owned();
        self.comments_etag = self.comments.as_ref().map(|comments| comments.etag.clone());
        self.comment_draft
            .update(cx, |f, cx| f.set(text, false, cx));
        cx.notify();
    }
    fn discard_comment_draft(&mut self, cx: &mut Context<Self>) {
        if self.comment_saving {
            return;
        }
        self.reply_id = None;
        self.comment_base.clear();
        self.comments_etag = None;
        self.comment_draft.update(cx, |f, cx| f.set("", false, cx));
        self.resolve_wanted(cx);
        cx.notify();
    }
    fn send_comment_draft(&mut self, delete: bool, cx: &mut Context<Self>) {
        if self.comment_saving {
            return;
        }
        let (Some((node, slug)), Some(comments)) =
            (self.state.selected.clone(), self.comments.as_ref())
        else {
            return;
        };
        let text = self.comment_draft.read(cx).text.clone();
        if text.trim().is_empty() && !delete {
            return;
        }
        let target = self
            .comments_ui
            .open
            .as_deref()
            .or_else(|| self.editor.as_ref().map(|e| e.id.as_str()))
            .unwrap_or("relay");
        let sent_text = text.clone();
        let sent_id = self.reply_id.clone();
        let author = Some(ahjo_relays_contract::USER.to_owned());
        let etag = Some(
            self.comments_etag
                .clone()
                .unwrap_or_else(|| comments.etag.clone()),
        );
        // Until the board has its own look for comments, what is written on
        // a thing answers its latest comment while that is open, and begins
        // a new comment otherwise.
        let answering = match &self.reply_id {
            Some(reply) => comments.comment_of(reply),
            None => comments
                .on_card(target)
                .last()
                .filter(|comment| comment.open),
        };
        let node = NodeId(node);
        self.comment_saving = true;
        let asked = match answering {
            Some(comment) => {
                let request = RelayReply {
                    relay: slug,
                    comment_id: comment.id.clone(),
                    text: (!delete).then_some(text),
                    reply_id: self.reply_id.clone(),
                    delete,
                    author,
                    etag,
                };
                self.host.call(node, request, cx)
            }
            None => {
                let request = RelayComment {
                    relay: slug,
                    text,
                    on: Some(target.to_owned()),
                    author,
                    etag,
                };
                self.host.call(node, request, cx)
            }
        };
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let result = asked.await;
            let _ = this.update(cx, |page, cx| {
                if generation != page.generation {
                    return;
                }
                page.comment_saving = false;
                match result {
                    Ok(n) => {
                        let next_etag = n.document.etag.clone();
                        page.comments = Some(n.document);
                        if page.comment_draft.read(cx).text == sent_text {
                            page.reply_id = None;
                            page.comment_base.clear();
                            page.comments_etag = None;
                            page.comment_draft.update(cx, |f, cx| f.set("", false, cx));
                            // In Flow a reply kept is read in place;
                            // the field goes. The board keeps its
                            // comments open.
                            if page.comments_ui.in_flow {
                                page.comments_ui.open = None;
                            }
                        } else if sent_id.is_some() && !delete {
                            page.reply_id = sent_id;
                            page.comment_base = sent_text;
                            page.comments_etag = Some(next_etag.clone());
                        } else {
                            page.reply_id = None;
                            page.comment_base.clear();
                            page.comments_etag = Some(next_etag);
                        }
                        page.resolve_wanted(cx);
                    }
                    Err(e) => page.state.error = Some(format!("{}: {}", e.code, e.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn group_is_dirty(&self, range: std::ops::Range<usize>, cx: &gpui::App) -> bool {
        let Some(ed) = &self.editor else {
            return false;
        };
        let Some(base) = &ed.baseline else {
            return false;
        };
        let now = self.editor_snapshot(ed, cx);
        range.into_iter().any(|i| base.fields[i] != now.fields[i])
    }
    fn accept_group(&mut self, range: std::ops::Range<usize>, cx: &gpui::App) {
        let current = self.editor.as_ref().map(|ed| self.editor_snapshot(ed, cx));
        if let (Some(ed), Some(current)) = (&mut self.editor, current)
            && let Some(base) = &mut ed.baseline
        {
            base.accept_fields(&current, range);
        }
    }
    /// No port is chosen, and its fields hold nothing unsaved.
    fn leave_port(&mut self, cx: &mut Context<Self>) {
        self.port = None;
        for field in [&self.port_label, &self.port_kind] {
            field.update(cx, |field, cx| field.set("", false, cx));
        }
        self.accept_group(14..16, cx);
    }
    /// No limit is chosen, and its fields hold nothing unsaved.
    fn leave_limit(&mut self, cx: &mut Context<Self>) {
        self.limit = None;
        for field in [
            &self.limit_title,
            &self.limit_attempts,
            &self.limit_seconds,
            &self.limit_warn,
            &self.limit_tokens,
            &self.limit_spent,
        ] {
            field.update(cx, |field, cx| field.set("", false, cx));
        }
        self.accept_group(16..22, cx);
    }
    /// Leaves the chosen port and limit where the relay no longer has them.
    fn leave_what_is_gone(&mut self, cx: &mut Context<Self>) {
        let Some(m) = &self.state.relay else {
            return;
        };
        let ports = |id: &String| {
            let mut all = (m.steps.iter()).flat_map(|s| s.inputs.iter().chain(&s.outputs));
            all.any(|p| p.id == *id)
        };
        let port_gone = self.port.as_ref().is_some_and(|id| !ports(id));
        let limit_gone =
            (self.limit.as_ref()).is_some_and(|id| !m.limits.iter().any(|l| l.id == *id));
        if port_gone {
            self.leave_port(cx);
        }
        if limit_gone {
            self.leave_limit(cx);
        }
    }
    fn select_port(&mut self, id: &str, label: &str, kind: &str, cx: &mut Context<Self>) {
        if self.group_is_dirty(14..16, cx) {
            if let Some(ed) = &mut self.editor {
                ed.error = Some("Save the port draft before selecting another port.".into());
            }
            cx.notify();
            return;
        }
        self.port = Some(id.to_owned());
        self.port_label.update(cx, |f, cx| f.set(label, false, cx));
        self.port_kind.update(cx, |f, cx| f.set(kind, false, cx));
        self.accept_group(14..16, cx);
        cx.notify();
    }
    fn select_seat(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.group_is_dirty(10..14, cx) {
            if let Some(ed) = &mut self.editor {
                ed.error = Some("Save this agent's staffing before choosing another.".into());
            }
            cx.notify();
            return;
        }
        let Some(ed) = &self.editor else {
            return;
        };
        let Some(seat) = self
            .state
            .relay
            .as_ref()
            .and_then(|m| m.steps.iter().find(|f| f.id == ed.id))
            .and_then(|f| f.seats.iter().find(|s| s.id == id))
        else {
            return;
        };
        for (field, text) in [
            (&self.agent, seat.agent.as_str()),
            (&self.harness, seat.harness.as_str()),
            (&self.model, seat.model.as_str()),
            (&self.effort, seat.effort.as_str()),
        ] {
            field.update(cx, |field, cx| field.set(text, false, cx));
        }
        self.seat = Some(id.to_owned());
        self.accept_group(10..14, cx);
        cx.notify();
    }
    fn port_edit(&mut self, op: &str, cx: &mut Context<Self>) {
        let Some(ed) = &self.editor else {
            return;
        };
        match edits::port_patch(
            op,
            &ed.id,
            self.port.as_deref(),
            &self.port_label.read(cx).text,
            &self.port_kind.read(cx).text,
        ) {
            Ok(Some(patch)) => self.write_board(patch, WriteMode::Edit, cx),
            Ok(None) => {}
            Err(error) => {
                self.state.error = Some(error);
                cx.notify();
            }
        }
    }
    fn select_limit(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.group_is_dirty(16..22, cx) {
            if let Some(ed) = &mut self.editor {
                ed.error = Some("Save the limit draft before selecting another limit.".into());
            }
            cx.notify();
            return;
        }
        let Some(limit) = self
            .state
            .relay
            .as_ref()
            .and_then(|m| m.limits.iter().find(|l| l.id == id))
        else {
            return;
        };
        let value = |n: Option<i64>| n.map(|n| n.to_string()).unwrap_or_default();
        for (field, text) in [
            (&self.limit_title, limit.title.clone()),
            (&self.limit_attempts, value(limit.attempts)),
            (&self.limit_seconds, value(limit.seconds)),
            (&self.limit_warn, value(limit.warn_seconds)),
            (&self.limit_tokens, value(limit.tokens)),
            (&self.limit_spent, limit.when_spent.as_str().to_owned()),
        ] {
            field.update(cx, |f, cx| f.set(&text, false, cx));
        }
        self.limit = Some(id.to_owned());
        self.accept_group(16..22, cx);
        cx.notify();
    }
    fn limit_action(&mut self, action: &str, cx: &mut Context<Self>) {
        let Some(ed) = &self.editor else {
            return;
        };
        if action == "create" {
            self.write_board(edits::add_limit_patch(&ed.id), WriteMode::Edit, cx);
            return;
        }
        let Some(id) = self.limit.clone() else {
            return;
        };
        if action == "delete" {
            self.write_board(edits::delete_limit_patch(&id), WriteMode::Edit, cx);
            self.limit = None;
            return;
        }
        let patch = edits::update_limit_patch(
            &id,
            &self.limit_title.read(cx).text,
            &self.limit_spent.read(cx).text,
            [
                &self.limit_attempts.read(cx).text,
                &self.limit_seconds.read(cx).text,
                &self.limit_warn.read(cx).text,
                &self.limit_tokens.read(cx).text,
            ],
        );
        match patch {
            Ok(patch) => self.write_board(patch, WriteMode::Edit, cx),
            Err(error) => {
                self.state.error = Some(error);
                cx.notify();
            }
        }
    }
    /// A blank value a run supplies, its fields watched as the editor's.
    fn input_draft(cx: &mut Context<Self>) -> InputDraft {
        let name = cx.new(|cx| TextField::new(cx, "Name"));
        let description = cx.new(|cx| TextField::new(cx, "What it is").prose().min_lines(1));
        let kind = cx.new(|cx| {
            let mut f = TextField::new(cx, "text, file, or folder");
            f.set("text", false, cx);
            f
        });
        for field in [&name, &description, &kind] {
            Self::watch_editor_field(field, cx);
        }
        InputDraft {
            name,
            description,
            kind,
            required: true,
        }
    }
    fn add_input(&mut self, cx: &mut Context<Self>) {
        let draft = Self::input_draft(cx);
        if let Some(ed) = &mut self.editor {
            ed.inputs.push(draft);
        }
        cx.notify();
    }
    /// A blank value a run gives, its fields watched as the editor's.
    fn output_draft(cx: &mut Context<Self>) -> OutputDraft {
        let name = cx.new(|cx| TextField::new(cx, "Name"));
        let description = cx.new(|cx| TextField::new(cx, "What it is").prose().min_lines(1));
        let kind = cx.new(|cx| {
            let mut f = TextField::new(cx, "text, file, or folder");
            f.set("text", false, cx);
            f
        });
        let from = cx.new(|cx| TextField::new(cx, "Source step:port"));
        for field in [&name, &description, &kind, &from] {
            Self::watch_editor_field(field, cx);
        }
        OutputDraft {
            name,
            description,
            kind,
            required: false,
            from,
        }
    }
    fn add_output(&mut self, cx: &mut Context<Self>) {
        let draft = Self::output_draft(cx);
        if let Some(ed) = &mut self.editor {
            ed.outputs.push(draft);
        }
        cx.notify();
    }
    fn set_formation(&mut self, kind: Formation, cx: &mut Context<Self>) {
        let Some(ed) = &self.editor else {
            return;
        };
        let patch =
            edits::step_formation_patch(&ed.id, kind, self.seat.as_deref().unwrap_or_default());
        self.write_board(patch, WriteMode::Edit, cx);
    }
    fn set_node(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = &self.editor else {
            return;
        };
        let patch = edits::node_patch(&ed.id, &self.extra.read(cx).text);
        self.write_board(patch, WriteMode::Edit, cx);
    }
    /// Arrange: the places go back to Arrange's own, so the board lays its
    /// cards out in reading rows for its room, in run order, each keeping
    /// room for its comments, and keeps doing so as the relay grows, until a
    /// card is placed by hand. Undone as a move is, and framed again.
    fn arrange(&mut self, cx: &mut Context<Self>) {
        if self.leaves_first(|p, cx| p.arrange(cx)) {
            return;
        }
        if self.is_saving() {
            self.wait(waiting::Waiting::Arrange);
            return;
        }
        self.new_change();
        self.arrange_now(cx);
    }
    fn arrange_now(&mut self, cx: &mut Context<Self>) {
        let Some(m) = self.state.relay.clone() else {
            return;
        };
        let before = self
            .still_board(&m)
            .cards
            .iter()
            .map(|c| ahjo_relays_contract::LayoutCard {
                id: c.id.clone(),
                x: c.x.round() as i64,
                y: c.y.round() as i64,
            })
            .collect();
        self.canvas_layout(
            EditLayout {
                arrange: Some(true),
                ..Default::default()
            },
            before,
            "Arrange".into(),
            true,
            cx,
        );
    }
    fn delete_card(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = &mut self.editor else {
            return;
        };
        if !ed.deleting {
            ed.deleting = true;
            cx.notify();
            return;
        }
        let patch = edits::delete_card_patch(ed.kind, &ed.id);
        self.write_board(patch, WriteMode::Edit, cx);
    }
    /// What the open card's tab says: the step's name on a run, else what
    /// is edited.
    pub(crate) fn card_label(&self) -> gpui::SharedString {
        if let Some(card) = (self.run.inspect.as_ref()).filter(|_| self.selected_run().is_some()) {
            let relay = self.state.relay.as_ref();
            return relay
                .map_or(card.clone(), |r| r.card_name(card).to_owned())
                .into();
        }
        if self.canvas.wire.is_some() {
            return "Wire".into();
        }
        self.editor
            .as_ref()
            .map_or("Step", |ed| ed.kind.word())
            .into()
    }

    /// The open card's head in the panel's header: what it is, Delete and
    /// Done; a run's card or a wire says its own.
    pub(crate) fn editor_head(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if let Some(card) = self
            .run
            .inspect
            .clone()
            .filter(|_| self.selected_run().is_some())
        {
            return self.run_card_head(&card, cx);
        }
        if let Some(wire) = self.canvas.wire.clone() {
            return self.wire_head(&wire, cx);
        }
        let t = theme(cx).clone();
        let ed = self.editor.as_ref()?;
        // Edits save themselves; only what was refused needs a way out.
        let has_refusal = self.state.error.is_some() || !self.refused.is_empty();
        let refused = (ed.error.is_some() || has_refusal)
            && !ed.busy
            && !self.writing
            && self.is_editor_dirty(cx);
        Some(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .items_center()
                .gap(px(TAB_GAP))
                .child(ahjo_app_kit::widgets::pane::title(&t, ed.kind.word()))
                .when(refused, |d| {
                    d.child(
                        kit::button(&t, "step-discard", "Discard", Kind::Quiet)
                            .debug_selector(|| "step-discard".into())
                            .tooltip(kit::tip("Go back to what is saved"))
                            .on_click(cx.listener(|p, _, _, cx| p.discard_card(cx))),
                    )
                })
                .when(!ed.deleting, |d| {
                    d.child(
                        kit::button(&t, "step-delete", "Delete", Kind::Quiet)
                            .debug_selector(|| "step-delete".into())
                            .on_click(cx.listener(|p, _, _, cx| p.delete_card(cx))),
                    )
                })
                .child(
                    kit::button(&t, "step-save", "Done", Kind::Primary)
                        .debug_selector(|| "step-save".into())
                        .on_click(cx.listener(|p, _, _, cx| p.save_step(cx))),
                )
                .into_any_element(),
        )
    }

    /// The open card's body in the panel, under its head.
    pub(crate) fn editor_column(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if let Some(card) = self
            .run
            .inspect
            .clone()
            .filter(|_| self.selected_run().is_some())
        {
            return self.run_card_column(&card, cx);
        }
        if let Some(wire) = self.canvas.wire.clone() {
            return self.wire_column(&wire, cx);
        }
        let t = theme(cx).clone();
        let ed = self.editor.as_ref()?;
        // A step that runs a command has no brief, no seat and no team: the
        // panel shows what it runs, which `relay apply` sets.
        let command = matches!(ed.kind, EditKind::Step)
            .then(|| {
                self.state
                    .relay
                    .as_ref()
                    .and_then(|m| m.step(&ed.id))
                    .filter(|f| f.is_command())
                    .map(|f| (f.command.trim().to_owned(), f.command_timeout()))
            })
            .flatten();
        let body = pane::scroll("step-editor")
            .flex_1()
            .p(px(PAD))
            .gap(px(TAB_GAP))
            .when(ed.deleting, |d| {
                d.child(
                    div()
                        .child("Delete this card? Its wires go with it; Undo brings both back.")
                        .child(left(
                            kit::button(&t, "delete-keep", "Keep", Kind::Quiet)
                                .debug_selector(|| "delete-keep".into())
                                .on_click(cx.listener(|p, _, _, cx| {
                                    if let Some(ed) = &mut p.editor {
                                        ed.deleting = false;
                                    }
                                    cx.notify();
                                })),
                        ))
                        .child(left(
                            kit::button(&t, "delete-yes", "Delete", Kind::Quiet)
                                .debug_selector(|| "delete-yes".into())
                                .on_click(cx.listener(|p, _, _, cx| p.delete_card(cx))),
                        )),
                )
            })
            .when(matches!(ed.kind, EditKind::Step), |d| {
                let id = ed.id.clone();
                d.child(left(
                    kit::button(&t, "run-step", "Run this step", Kind::Quiet).on_popup_click(
                        popup::to_page(cx.entity().downgrade(), move |p, spot, _, cx| {
                            p.run.start_at = Some(spot);
                            p.prepare_step_run(id.clone(), cx)
                        }),
                    ),
                ))
            })
            .when(matches!(ed.kind, EditKind::Step), |mut d| {
                if let Some((node, slug)) = &self.state.selected
                    && let Some(feed) = self.state.nodes.get(node)
                {
                    for seat in feed
                        .runs
                        .values()
                        .filter(|run| &run.relay_slug == slug)
                        .flat_map(crate::store::seats::seats)
                        .filter(|seat| {
                            seat.step == ed.id && seat.state == crate::store::seats::State::Live
                        })
                    {
                        d = d.children(self.seat_control(&t, seat, "step"));
                    }
                }
                d
            })
            .children(
                matches!(ed.kind, EditKind::Gate)
                    .then(|| self.gate_run_part(&t, &ed.id, false, cx))
                    .flatten(),
            )
            .child(kit::label(&t, "Title"))
            .child(
                div()
                    .debug_selector(|| "step-title".into())
                    .child(self.title.clone()),
            )
            .when_some(command.clone(), |d, (command, timeout)| {
                d.child(kit::label(&t, "Runs"))
                    .child(
                        div()
                            .debug_selector(|| "step-command".into())
                            .font_family(ahjo_app_kit::theme::FAMILY)
                            .child(command),
                    )
                    .child(div().text_color(t.text2).child(format!(
                        "Stopped after {}",
                        crate::store::words::duration_text(timeout)
                    )))
            })
            // An end has no words of its own beyond its title.
            .when(
                !matches!(ed.kind, EditKind::End) && command.is_none(),
                |d| {
                    d.child(kit::label(
                        &t,
                        match ed.kind {
                            EditKind::Input => "Goal",
                            EditKind::Gate => "Lets through when",
                            _ => "Brief",
                        },
                    ))
                    .child(
                        div()
                            .debug_selector(|| "step-goal".into())
                            .child(self.goal.clone()),
                    )
                },
            )
            .children(
                matches!(ed.kind, EditKind::End)
                    .then(|| self.end_outcome_part(&t, &ed.id, cx))
                    .flatten(),
            )
            // What a run takes: the names under the ▶ on the board.
            .when(matches!(ed.kind, EditKind::Input), |mut d| {
                d = d.child(kit::label(&t, "A run takes"));
                for (i, input) in ed.inputs.iter().enumerate() {
                    d = d.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(TAB_GAP))
                            .pb(px(TAB_GAP))
                            .debug_selector(move || format!("run-input-{i}"))
                            .child(asked(&t, "Name"))
                            .child(
                                div()
                                    .debug_selector(move || format!("input-name-{i}"))
                                    .child(input.name.clone()),
                            )
                            .child(asked(&t, "What it is"))
                            .child(
                                div()
                                    .debug_selector(move || format!("input-about-{i}"))
                                    .child(input.description.clone()),
                            )
                            .child(asked(&t, "Kind"))
                            .child(div().child(input.kind.clone()))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(TAB_GAP))
                                    .children(needs(&t, "input", i, input.required).map(
                                        |(chip, required)| {
                                            chip.on_click(cx.listener(move |p, _, _, cx| {
                                                if let Some(e) = &mut p.editor
                                                    && let Some(input) = e.inputs.get_mut(i)
                                                {
                                                    input.required = required;
                                                }
                                                cx.notify();
                                            }))
                                        },
                                    ))
                                    .child(div().flex_1())
                                    .child(
                                        kit::button(&t, ("input-remove", i), "Remove", Kind::Quiet)
                                            .on_click(cx.listener(move |p, _, _, cx| {
                                                if let Some(e) = &mut p.editor
                                                    && i < e.inputs.len()
                                                {
                                                    e.inputs.remove(i);
                                                }
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    );
                }
                d.child(left(
                    kit::button(&t, "add-input", "Add an input", Kind::Quiet)
                        .debug_selector(|| "add-input".into())
                        .on_click(cx.listener(|p, _, _, cx| p.add_input(cx))),
                ))
            })
            .children(
                matches!(ed.kind, EditKind::Gate)
                    .then(|| self.gate_decider_part(&t, &ed.id, cx))
                    .flatten(),
            )
            .children(
                matches!(ed.kind, EditKind::Gate)
                    .then(|| self.gate_fail_part(&t, &ed.id, cx))
                    .flatten(),
            )
            // Who does the step comes first: it is what a new step lacks.
            .when(
                matches!(ed.kind, EditKind::Step) && command.is_none(),
                |mut d| {
                    if let Some(f) = self
                        .state
                        .relay
                        .as_ref()
                        .and_then(|m| m.steps.iter().find(|f| f.id == ed.id))
                    {
                        d = d.child(kit::label(&t, "Agents"));
                        for seat in &f.seats {
                            let id = seat.id.clone();
                            let selected = id.clone();
                            let selector = format!("seat-{id}");
                            d = d.child(left(
                                kit::button(
                                    &t,
                                    gpui::SharedString::from(format!("seat-{id}")),
                                    crate::store::words::seat_label(seat),
                                    Kind::Quiet,
                                )
                                .debug_selector(move || selector.clone())
                                .on_click(
                                    cx.listener(move |p, _, _, cx| p.select_seat(&selected, cx)),
                                ),
                            ));
                        }
                    }
                    d
                },
            )
            .when(
                matches!(ed.kind, EditKind::Step) && self.seat.is_some(),
                |d| d.child(self.seat_pickers(&t, cx)),
            )
            .when(
                matches!(ed.kind, EditKind::Step) && !self.editor_more,
                |d| {
                    d.child(left(
                        kit::button(&t, "step-more", "More…", Kind::Quiet)
                            .debug_selector(|| "step-more".into())
                            .on_click(cx.listener(|p, _, _, cx| {
                                p.editor_more = true;
                                cx.notify();
                            })),
                    ))
                },
            )
            .when(
                matches!(ed.kind, EditKind::Step) && self.editor_more && command.is_none(),
                |d| {
                    d.child(kit::label(&t, "Team"))
                        .child({
                            let current = self
                                .state
                                .relay
                                .as_ref()
                                .and_then(|m| m.steps.iter().find(|f| f.id == ed.id))
                                .map(|f| f.formation);
                            let pick = |id: &'static str, text: &'static str, ty: Formation| {
                                kit::button(
                                    &t,
                                    id,
                                    text,
                                    if current == Some(ty) {
                                        Kind::Plain
                                    } else {
                                        Kind::Quiet
                                    },
                                )
                                .on_click(cx.listener(move |p, _, _, cx| p.set_formation(ty, cx)))
                            };
                            div()
                                .flex()
                                .gap(px(TAB_GAP))
                                .child(pick("formation-solo", "Solo", Formation::Solo))
                                .child(pick("formation-peer", "Peer", Formation::Peer))
                                .child(pick(
                                    "formation-orchestrated",
                                    "Orchestrated",
                                    Formation::Orchestrated,
                                ))
                        })
                        .child(kit::label(&t, "Environment"))
                        .child(
                            div()
                                .flex()
                                .gap(px(TAB_GAP))
                                .child(
                                    div()
                                        .flex_1()
                                        .debug_selector(|| "step-node".into())
                                        .child(self.extra.clone()),
                                )
                                .child(left(
                                    kit::button(&t, "set-node", "Set node", Kind::Quiet)
                                        .on_click(cx.listener(|p, _, _, cx| p.set_node(cx))),
                                )),
                        )
                },
            )
            .when(matches!(ed.kind, EditKind::Step) && self.editor_more, |d| {
                d.child(kit::label(&t, "Repository"))
                    .child(staffing::repository_picker(
                        &t,
                        &self.repository,
                        self.repositories.as_deref(),
                        "repository",
                        cx,
                    ))
                    .child(kit::label(&t, "Issue"))
                    .child(div().child(self.issue.clone()))
                    .child(kit::label(&t, "Files"))
                    .child(div().child(self.files.clone()))
                    .child(kit::label(&t, "Links"))
                    .child(div().child(self.links.clone()))
            })
            .children(
                matches!(ed.kind, EditKind::Input)
                    .then(|| self.input_channel_part(&t, &ed.id, cx))
                    .flatten(),
            )
            .when(
                matches!(ed.kind, EditKind::Step) && self.editor_more,
                |mut d| {
                    if let Some(f) = self
                        .state
                        .relay
                        .as_ref()
                        .and_then(|m| m.steps.iter().find(|f| f.id == ed.id))
                    {
                        d = d.child(kit::label(&t, "Ports"));
                        for (dir, port) in f
                            .inputs
                            .iter()
                            .map(|p| ("in", p))
                            .chain(f.outputs.iter().map(|p| ("out", p)))
                        {
                            let id = port.id.clone();
                            let selected = id.clone();
                            let label = port.label.clone();
                            let kind = port.kind;
                            let selector = format!("port-{id}");
                            d = d.child(left(
                                kit::button(
                                    &t,
                                    gpui::SharedString::from(format!("port-{id}")),
                                    format!(
                                        "{dir} · {}",
                                        if port.label.trim().is_empty() {
                                            &id
                                        } else {
                                            &port.label
                                        }
                                    ),
                                    Kind::Quiet,
                                )
                                .debug_selector(move || selector.clone())
                                .on_click(cx.listener(
                                    move |p, _, _, cx| {
                                        p.select_port(&selected, &label, kind.as_str(), cx);
                                    },
                                )),
                            ));
                        }
                        d = d
                            .child(
                                div()
                                    .debug_selector(|| "port-label".into())
                                    .child(self.port_label.clone()),
                            )
                            .child(div().child(self.port_kind.clone()))
                            .child(left(
                                kit::button(&t, "port-add-in", "+ Input port", Kind::Quiet)
                                    .on_click(cx.listener(|p, _, _, cx| p.port_edit("input", cx))),
                            ))
                            .child(left(
                                kit::button(&t, "port-add-out", "+ Output port", Kind::Quiet)
                                    .on_click(cx.listener(|p, _, _, cx| p.port_edit("output", cx))),
                            ))
                            .when(self.port.is_some(), |d| {
                                d.child(left(
                                    kit::button(&t, "port-update", "Rename port", Kind::Quiet)
                                        .on_click(
                                            cx.listener(|p, _, _, cx| p.port_edit("update", cx)),
                                        ),
                                ))
                                .child(left(
                                    kit::button(&t, "port-remove", "Remove port", Kind::Quiet)
                                        .debug_selector(|| "port-remove".into())
                                        .on_click(
                                            cx.listener(|p, _, _, cx| p.port_edit("remove", cx)),
                                        ),
                                ))
                            });
                    }
                    d
                },
            )
            .when(
                matches!(ed.kind, EditKind::Input)
                    || (matches!(ed.kind, EditKind::Step) && self.editor_more),
                |mut d| {
                    d = d.child(kit::label(&t, "Limits"));
                    if let Some(relay) = &self.state.relay {
                        for limit in relay.limits.iter().filter(|l| l.scope == ed.id) {
                            let id = limit.id.clone();
                            let selected = id.clone();
                            d = d.child(left(
                                kit::button(
                                    &t,
                                    gpui::SharedString::from(format!("limit-{id}")),
                                    limit.title.clone(),
                                    Kind::Quiet,
                                )
                                .on_click(
                                    cx.listener(move |p, _, _, cx| p.select_limit(&selected, cx)),
                                ),
                            ));
                        }
                    }
                    d = d.child(left(
                        kit::button(&t, "create-limit", "Add limit", Kind::Quiet)
                            .on_click(cx.listener(|p, _, _, cx| p.limit_action("create", cx))),
                    ));
                    d.when(self.limit.is_some(), |d| {
                        d.child(div().child(self.limit_title.clone()))
                            .child(
                                div()
                                    .debug_selector(|| "limit-attempts".into())
                                    .child(self.limit_attempts.clone()),
                            )
                            .child(div().child(self.limit_seconds.clone()))
                            .child(div().child(self.limit_warn.clone()))
                            .child(div().child(self.limit_tokens.clone()))
                            .child(div().child(self.limit_spent.clone()))
                            .child(left(
                                kit::button(&t, "save-limit", "Save limit", Kind::Quiet).on_click(
                                    cx.listener(|p, _, _, cx| p.limit_action("save", cx)),
                                ),
                            ))
                            .child(left(
                                kit::button(&t, "delete-limit", "Delete limit", Kind::Quiet)
                                    .on_click(
                                        cx.listener(|p, _, _, cx| p.limit_action("delete", cx)),
                                    ),
                            ))
                    })
                },
            )
            .when(matches!(ed.kind, EditKind::Input), |mut d| {
                d = d.child(kit::label(&t, "Outputs"));
                for (i, output) in ed.outputs.iter().enumerate() {
                    d = d.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(TAB_GAP))
                            .pb(px(TAB_GAP))
                            .debug_selector(move || format!("run-output-{i}"))
                            .child(asked(&t, "Name"))
                            .child(div().child(output.name.clone()))
                            .child(asked(&t, "What it is"))
                            .child(
                                div()
                                    .debug_selector(move || format!("output-about-{i}"))
                                    .child(output.description.clone()),
                            )
                            .child(asked(&t, "Kind"))
                            .child(div().child(output.kind.clone()))
                            .child(asked(&t, "Comes from"))
                            .child(div().child(output.from.clone()))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(TAB_GAP))
                                    .children(needs(&t, "output", i, output.required).map(
                                        |(chip, required)| {
                                            chip.on_click(cx.listener(move |p, _, _, cx| {
                                                if let Some(e) = &mut p.editor
                                                    && let Some(o) = e.outputs.get_mut(i)
                                                {
                                                    o.required = required;
                                                }
                                                cx.notify();
                                            }))
                                        },
                                    ))
                                    .child(div().flex_1())
                                    .child(
                                        kit::button(
                                            &t,
                                            ("remove-output", i),
                                            "Remove",
                                            Kind::Quiet,
                                        )
                                        .on_click(
                                            cx.listener(move |p, _, _, cx| {
                                                if let Some(e) = &mut p.editor
                                                    && i < e.outputs.len()
                                                {
                                                    e.outputs.remove(i);
                                                }
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            ),
                    );
                }
                d.child(left(
                    kit::button(&t, "add-output", "Add output", Kind::Quiet)
                        .on_click(cx.listener(|p, _, _, cx| p.add_output(cx))),
                ))
            })
            .when_some(
                self.comments
                    .as_ref()
                    .filter(|_| self.editor_more || !matches!(ed.kind, EditKind::Step)),
                |mut d, comments| {
                    d = d.child(kit::label(&t, "Comments"));
                    {
                        for reply in &comments::card_replies(comments, &ed.id) {
                            let id = reply.id.clone();
                            let selected = id.clone();
                            let text = reply.text.clone();
                            if ahjo_relays_contract::is_user(&reply.author) {
                                d = d.child(left(
                                    kit::button(
                                        &t,
                                        gpui::SharedString::from(format!("reply-{id}")),
                                        reply.text.clone(),
                                        Kind::Quiet,
                                    )
                                    .on_click(cx.listener(
                                        move |p, _, _, cx| {
                                            p.select_reply(&selected, &text, cx);
                                        },
                                    )),
                                ));
                            } else {
                                d = d.child(div().child(reply.text.clone()));
                            }
                        }
                    }
                    let written = self.reply_id.is_some()
                        || self.comment_draft.read(cx).text != self.comment_base;
                    d.child(
                        ahjo_app_kit::widgets::comment::comment(
                            "step-comment-field",
                            &self.comment_draft,
                            comments::COMMENT_KEYS,
                        )
                        .saving(self.comment_saving)
                        .when(written, |c| {
                            c.discard(
                                "comment-draft-discard",
                                "",
                                cx.listener(|p, _, _, cx| p.discard_comment_draft(cx)),
                            )
                        })
                        .add(
                            "add-comment",
                            if self.reply_id.is_some() {
                                "Save edit"
                            } else {
                                "Add comment"
                            },
                            cx.listener(|p, _, _, cx| p.send_comment_draft(false, cx)),
                        ),
                    )
                    .when(self.reply_id.is_some(), |d| {
                        d.child(left(
                            kit::button(&t, "delete-reply", "Delete reply", Kind::Quiet).on_click(
                                cx.listener(|p, _, _, cx| p.send_comment_draft(true, cx)),
                            ),
                        ))
                    })
                },
            )
            .when_some(ed.error.clone(), |d, error| {
                d.child(
                    div()
                        .debug_selector({
                            let error = error.clone();
                            move || format!("step-error-{error}")
                        })
                        .text_color(t.error)
                        .child(ahjo_app_kit::widgets::select::label(
                            format!("step-error-{error}"),
                            crate::store::validation::plain_error(
                                self.state.relay.as_ref(),
                                &error,
                            ),
                        )),
                )
            });
        Some(
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(body)
                .into_any_element(),
        )
    }

    /// Whether a card's or a wire's panel is open: an editor, a wire, or
    /// a card on the run's board, which steps aside while the step's
    /// attempts cover the page and comes back when they close.
    fn is_card_panel_open(&self) -> bool {
        self.editor.is_some()
            || self.canvas.wire.is_some()
            || (self.run.inspect.is_some() && self.selected_run().is_some() && !self.run.grid.open)
    }

    /// Shows the open card in the window's panel while a card is open, on
    /// this page only, and takes it out after.
    fn lend_card_panel(&mut self, cx: &mut Context<Self>) {
        let is_open = self.is_card_panel_open();
        // A step on a run stands in columns: what came in, its brief and
        // what it gave side by side.
        let wide = is_open
            && self.editor.is_none()
            && self.canvas.wire.is_none()
            && self.inspected_step().is_some();
        let is_chosen = std::mem::take(&mut self.is_card_chosen);
        let names_step = std::mem::take(&mut self.names_step) && is_open;
        if is_open == self.is_panel_lent && !(is_open && is_chosen) {
            if is_open && wide != self.is_panel_wide {
                self.is_panel_wide = wide;
                let host = self.host.clone();
                cx.defer(move |cx| host.set_panel_wide(card_panel::CARD, wide, cx));
            }
            return;
        }
        self.is_panel_lent = is_open;
        self.is_panel_wide = wide;
        let page = cx.entity();
        let panel = self
            .card_panel
            .get_or_insert_with(|| cx.new(|cx| card_panel::CardPanel::new(&page, cx)))
            .clone();
        let host = self.host.clone();
        let (title, window) = (self.title.clone(), self.window);
        let page_focus = self.focus.clone();
        cx.defer(move |cx| {
            if is_open {
                host.show_panel(
                    ahjo_app_kit::panel::Panel::new(card_panel::CARD, panel)
                        .on_its_page()
                        .passing()
                        .wide(wide),
                    cx,
                );
                if names_step {
                    // The name it was added with is there to type over.
                    // Adding it took a while on a slow node: a user who has
                    // gone on to type elsewhere keeps the keyboard there.
                    let _ = window.update(cx, |_, window, cx| {
                        use ahjo_app_kit::widgets::field;
                        let is_on_page =
                            window.focused(cx).is_none() || page_focus.contains_focused(window, cx);
                        let is_typing = (window.context_stack().iter())
                            .any(|context| context.contains(field::CONTEXT));
                        if is_on_page && !is_typing {
                            title.update(cx, |field, cx| field.select_everything(cx));
                            field::focus(&title, window, cx);
                        }
                    });
                }
            } else {
                host.close_panel(card_panel::CARD, cx);
            }
        });
    }

    /// Puts the open card's panel away, unless its draft is unsaved, and
    /// gives the keyboard back to the board.
    pub(crate) fn close_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_card(cx) {
            window.focus(&self.focus, cx);
        }
    }
    /// Closes the open card or wire; one with an unsaved draft stays and
    /// says so. Whether it closed.
    pub(crate) fn close_card(&mut self, cx: &mut Context<Self>) -> bool {
        let closes = self.unsaved(cx).is_none();
        if closes {
            self.editor = None;
            self.canvas.wire = None;
            self.run.inspect = None;
            self.follow_seats(false, cx);
            self.resolve_wanted(cx);
        } else {
            self.state.error = Some("Save or discard the current draft first.".into());
        }
        cx.notify();
        closes
    }
    /// The page beside the open card's panel was clicked. The panel closes,
    /// its edits saved first: they save themselves a moment after the last
    /// key, so there is nothing to ask. What cannot be saved keeps it open.
    pub(crate) fn leave_card(&mut self, cx: &mut Context<Self>) {
        if self.history_pressed {
            return;
        }
        let left = (self.editor.as_ref().map(|e| e.id.clone())).or(self.run.inspect.clone());
        if self.editor.is_some() && (self.writing || self.is_editor_dirty(cx)) {
            self.leaving = Some(Leaving::default());
            // One that stands once the writes are done is theirs.
            self.state.error = None;
            self.go_on_leaving(cx);
        } else {
            self.close_card(cx);
        }
        // For this click alone.
        self.card_left = left;
        let page = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = page.update(cx, |page, _| page.card_left = None);
        });
    }
    /// Whether `next` waits for the card being left to be saved.
    fn leaves_first(&mut self, next: impl FnOnce(&mut Self, &mut Context<Self>) + 'static) -> bool {
        let Some(leaving) = &mut self.leaving else {
            return false;
        };
        leaving.next = Some(Box::new(next));
        true
    }
    /// [`Self::leaves_first`], for what needs the window.
    fn leaves_first_in(
        &mut self,
        window: &Window,
        next: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> bool {
        let window = window.window_handle();
        self.leaves_first(move |_, cx| {
            let page = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, window, cx| {
                    let _ = page.update(cx, |page, cx| next(page, window, cx));
                });
            });
        })
    }
    /// Goes on with leaving the open card once no write is under way: saves
    /// what is still unsaved, else closes it and does what was clicked.
    fn go_on_leaving(&mut self, cx: &mut Context<Self>) {
        if self.leaving.is_none() || self.writing {
            return;
        }
        // A choice made on the card was refused: it stays open, the reason
        // shown, and what was clicked is not done.
        if self.state.error.is_some() || self.leaving.as_ref().is_some_and(|l| l.is_refused) {
            self.leaving = None;
            cx.notify();
            return;
        }
        let has_failed = self.editor.as_ref().is_some_and(|e| e.error.is_some());
        let is_first = self.leaving.as_ref().is_some_and(|l| !l.is_saving);
        if self.is_editor_dirty(cx) && (is_first || !has_failed) {
            if let Some(leaving) = &mut self.leaving {
                leaving.is_saving = true;
            }
            if let Some(editor) = &mut self.editor {
                editor.keep_open = true;
            }
            self.save_editor_merged(cx);
            if self.writing {
                return;
            }
        }
        let next = self.leaving.take().and_then(|leaving| leaving.next);
        let generation = self.generation;
        if self.editor.as_ref().is_some_and(|e| e.error.is_some()) || !self.close_card(cx) {
            cx.notify();
            return;
        }
        // Closing it may have opened a relay that was asked for meanwhile,
        // which the click was not about.
        if let Some(next) = next.filter(|_| self.generation == generation) {
            next(self, cx);
        }
    }
    fn is_editor_dirty(&self, cx: &gpui::App) -> bool {
        self.editor.as_ref().is_some_and(|editor| {
            (editor.baseline.as_ref()).is_some_and(|b| *b != self.editor_snapshot(editor, cx))
        })
    }
    fn save_step(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.editor {
            editor.keep_open = false;
        }
        self.save_editor_merged(cx);
    }
}
fn host_guard(host: &Host, cx: &mut Context<RelaysPage>) {
    host.guard_close(
        &cx.entity(),
        |page: &RelaysPage, cx| page.lost_on_close(cx),
        cx,
    );
}
fn read_definition(
    host: &Host,
    node: NodeId,
    relay: String,
    cx: &mut gpui::App,
) -> gpui::Task<Result<RelayDefinition, Error>> {
    let reading = host.call(node, RelayShow { relay, full: true }, cx);
    cx.background_executor().spawn(async move {
        match reading.await? {
            RelayShown::Full(definition) => Ok(*definition),
            RelayShown::Summary(_) => Err(Error::new(
                "invalid_response",
                "Expected a relay definition.",
            )),
        }
    })
}
impl Page for RelaysPage {
    const ID: &'static str = "relays";
    const FIXED_KEYS: &'static [(&'static str, &'static str)] = &[("f2", "Rename the relay")];
    const TITLE: &'static str = "Relays";
    const F_KEY: Option<u8> = Some(5);
    const AREA: Option<&'static str> = Some("relays");
    const SETTINGS: &'static [ahjo_app_kit::Setting] = &[crate::store::prices::SETTING];
    fn settings_changed(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.prices = Self::prices_kept(&self.host, cx);
        // The run shown may have a cost to say now.
        self.sync_gate(cx);
        cx.notify();
    }
    const KINDS: ahjo_core::frame::Kinds = ahjo_relays_contract::PAGE_KINDS;
    const CHANNELS: &'static [u8] = &[WATCH];
    const ANSWERS: &'static [ahjo_app_kit::ask::Answers] = &[
        ahjo_app_kit::ask::Answers::Reveal("relay"),
        ahjo_app_kit::ask::Answers::Reveal("run"),
    ];
    fn reopen(
        &mut self,
        content: &ahjo_app_kit::panel::Kept,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reopen_relays_panel(content.place.as_deref(), window, cx);
    }
    fn answer(
        &mut self,
        ask: ahjo_app_kit::Ask,
        _: &'static str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let ahjo_app_kit::Ask::Reveal {
            what,
            id,
            node,
            part,
            ..
        } = ask
            && (what == "relay" || what == "run")
        {
            self.wanted = Some(Wanted {
                what,
                id,
                node,
                part,
            });
            self.resolve_wanted(cx);
        }
    }

    fn focus(&self, _: &gpui::App) -> Option<FocusHandle> {
        Some(self.focus.clone())
    }

    fn chords(&self, _: &gpui::App) -> Vec<ahjo_app_kit::chords::Chord> {
        let me = self.me.clone();
        // R for relays, as J is the journal: the Relays panel beside any
        // page, or put away (desk AH150).
        vec![
            ahjo_app_kit::chords::Chord::new(
                "Relays beside, or hide the panel",
                move |window, cx| {
                    let _ = me.update(cx, |page, cx| page.toggle_relays_panel(window, cx));
                },
            )
            .ctrl_shift("r")
            .id("relays.panel")
            .named("Relays panel")
            .opens(format!("{}/{}", Self::ID, relays_panel::PANEL), "Relays")
            .group(ahjo_app_kit::keymap::group::PANELS)
            .everywhere(),
        ]
    }

    fn tabs(
        &mut self,
        shown: bool,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let t = theme(cx).clone();
        let count = self
            .state
            .nodes
            .values()
            .flat_map(|feed| feed.runs.values())
            .filter(|run| crate::store::words::needs_you(run))
            .count();
        let mut tab = kit::tab(&t, "relays-tab", shown, cx)
            .debug_selector(|| "tab-relays".into())
            .child(kit::tab_label(Self::TITLE));
        if count > 0 {
            tab = tab.child(
                div()
                    .debug_selector(move || format!("relays-count-{count}"))
                    .child(count.to_string()),
            );
        }
        Some(
            tab.on_click(cx.listener(|page, _, _, cx| page.host.show(cx)))
                .into_any_element(),
        )
    }

    fn link(
        &mut self,
        node: &NodeId,
        state: Option<ahjo_app_kit::link::client::LinkState>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if state != Some(ahjo_app_kit::link::client::LinkState::Open)
            && self
                .state
                .selected
                .as_ref()
                .is_some_and(|(selected, _)| selected == node.as_str())
        {
            self.validation.clear();
        }
        // What failed while the node was out of reach is asked again.
        if state == Some(ahjo_app_kit::link::client::LinkState::Open) {
            let closed = self.host.closed(node, "relays", cx);
            self.state.set_closed(node.as_str(), closed);
            cx.notify();
            let here = (self.state.selected.as_ref()).is_some_and(|(n, _)| n == node.as_str());
            if here {
                self.retry_unread(cx);
            }
            if let Some(panel) = &self.relays_panel {
                panel.update(cx, |panel, cx| panel.node_back(node.as_str(), cx));
            }
        }
        if state.is_none() {
            self.state.nodes.remove(node.as_str());
            self.seen_run_snapshots.remove(node.as_str());
            self.sync_start_runs(node.as_str(), cx);
            cx.notify();
        }
    }

    fn frame(
        &mut self,
        node: &NodeId,
        kind: u8,
        body: &[u8],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(frame) = self.state.read_frame(node.as_str(), kind, body) else {
            cx.notify();
            return;
        };
        if let Frame::Runs(read) = &frame
            && let Some(runs) = read.runs()
        {
            self.report_new_asks(node, runs, window, cx);
        }
        self.state.apply_frame(node.as_str(), frame);
        self.sync_start_runs(node.as_str(), cx);
        self.resolve_wanted(cx);
        if kind == ahjo_relays_contract::RUNS_SNAPSHOT {
            self.sync_gate(cx);
        }
        if kind == ahjo_relays_contract::SNAPSHOT
            && self
                .state
                .selected
                .as_ref()
                .is_some_and(|(selected, _)| selected == node.as_str())
        {
            self.refresh_selected_if_newer(cx);
        }
        cx.notify();
    }
}
impl Render for RelaysPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_validation(cx);
        let t = theme(cx).clone();
        self.lend_card_panel(cx);
        let side = self.host.side_room(cx);
        let room = f32::from(window.viewport_size().width) - side - size::LIST;
        if !self.state.has_room() {
            // No board has been open yet: the room one would have.
            let flow = if room >= FLOW_AT { FLOW_W } else { 0. };
            let tall = f32::from(window.viewport_size().height) - size::TAB_BAR * 2.;
            self.state.set_room(canvas::less_margin(room - flow, tall));
        }
        let listing = self.listing(cx);
        // A step's panel and the list together can leave what is between
        // them a word wide: the list gives way until the panel closes.
        let list = if !self.is_card_panel_open() || room >= size::PANEL_PAGE_MIN {
            self.render_navigator(&t, &listing, cx)
        } else {
            div()
        };
        let board_was = self.board_shown.take();
        let relay = self.state.relay.as_ref();
        let plain = |error: String| crate::store::validation::plain_error(relay, &error);
        let mut errors = (self.state.frame_errors().cloned().map(plain))
            .chain(self.refused_words())
            .chain(self.state.error.iter().cloned().map(plain))
            .chain(self.state.unread.said().map(plain))
            .peekable();
        let error = errors.peek().is_some().then(|| {
            div()
                .debug_selector(|| "relays-error".into())
                .flex()
                .flex_col()
                .text_color(t.error)
                .children(errors.enumerate().map(|(i, error)| {
                    div().child(ahjo_app_kit::widgets::select::label(
                        ("relay-error", i),
                        error,
                    ))
                }))
                .when(self.state.unread.any(), |d| {
                    d.child(
                        div().flex().child(
                            pane::act(&t, "retry-relay-definition", "Try again")
                                .debug_selector(|| "retry-relay-definition".into())
                                .on_click(cx.listener(|page, _, _, cx| page.retry_unread(cx))),
                        ),
                    )
                })
        });
        // A relay that will not read takes the detail's place; with nothing
        // chosen, a failing feed is said above the overview, which still
        // shows every other node's runs.
        let (error, error_above) = if self.state.selected.is_some() {
            (error, None)
        } else {
            (None, error)
        };
        let detail: Div = if let Some((head, body)) = self.run_detail(&t, cx) {
            match self
                .run
                .graph
                .then(|| self.run.frozen.clone().or_else(|| self.state.relay.clone()))
                .flatten()
            {
                Some(m) => pane::detail_frame(
                    head,
                    div()
                        .size_full()
                        .flex()
                        .flex_col()
                        .child(
                            pane::scroll_both("relays-run-graph")
                                .debug_selector(|| "relays-run-graph".into())
                                .flex_1()
                                .child(self.render_canvas(&t, &m, true, cx)),
                        )
                        .children(error),
                ),
                None => pane::detail(&t, "relays-run", head, body.children(error)),
            }
        } else if let Some(m) = self.state.relay.clone() {
            // A relay opens on its board; Flow, the relay in words,
            // stands beside it when there is room, or behind its toggle.
            // One panel at a time: an open card's or wire's takes its place.
            let empty = m.input_cards.is_empty() && m.steps.is_empty();
            let flow_shown =
                !self.is_card_panel_open() && self.flow_open.unwrap_or(room >= FLOW_AT && !empty);
            let head = self.relay_head(&t, &m, flow_shown, cx);
            let todo = self.todo_band(&t, &m).filter(|_| self.todo_open);
            let board = div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                // Below the board, so neither covers a card nor moves the
                // board when it comes or goes.
                .child(
                    div()
                        .id("relays-board")
                        .debug_selector(|| "relays-board".into())
                        .flex_1()
                        .min_h_0()
                        .overflow_hidden()
                        .child(self.render_canvas(&t, &m, false, cx)),
                )
                .children(error.map(|e| div().flex_none().px(px(PAD)).py(px(TAB_GAP)).child(e)))
                .children(todo);
            let flow = flow_shown.then(|| {
                let body = if self.flow_words {
                    self.relay_flow(&t, &m, cx)
                } else {
                    self.relay_activity(&t, &m, cx)
                };
                pane::scroll(gpui::SharedString::from(format!(
                    "relays-detail-{}",
                    m.slug
                )))
                .debug_selector(|| "relays-flow".into())
                .track_scroll(&self.flow_scroll)
                .flex_none()
                .w(px(FLOW_W))
                .h_full()
                .border_l_1()
                .border_color(t.divider)
                .bg(t.surface)
                .child(
                    div()
                        .p(px(size::PAD))
                        .flex()
                        .flex_col()
                        .gap(px(size::SECTION_GAP))
                        .child(body),
                )
            });
            pane::detail_frame(head, div().size_full().flex().child(board).children(flow))
        } else if let Some(error) = error {
            pane::detail(
                &t,
                "relays-detail",
                pane::head(&t),
                div().flex().flex_col().gap(px(size::HEAD_GAP)).child(error),
            )
        } else if self.state.selected.is_some() {
            // The head and the board's ground stay where they are from one
            // relay to the next.
            let title = (self.state.selected.as_ref())
                .and_then(|(n, s)| listing.iter().find(|g| g.node == *n && g.slug == *s))
                .map_or(String::new(), |g| g.title.clone());
            let slow = self.is_reading_slow;
            pane::detail_frame(
                pane::head(&t).child(pane::title(&t, title)),
                div().size_full().bg(t.bg).p(px(size::PAD)).when(slow, |d| {
                    d.child(pane::meta(&t, "Reading the relay…", None))
                }),
            )
        } else {
            // A failing feed is said on the overview, not hidden by the landing.
            let none = error_above.is_none()
                && !self.state.nodes.is_empty()
                && self.state.nodes.values().all(|feed| {
                    feed.relays.as_ref().is_some_and(Vec::is_empty) && feed.runs.is_empty()
                });
            if none {
                let words =
                    "No relays yet. A relay is steps that agents carry out, one after another.";
                pane::detail(
                    &t,
                    "relays-detail",
                    pane::head(&t),
                    pane::vacant(
                        &t,
                        words,
                        Some(
                            kit::button(&t, "landing-new-relay", "New relay", Kind::Primary)
                                .on_popup_click(popup::to_page(
                                    cx.entity().downgrade(),
                                    |p, spot, window, cx| p.open_relay_create(spot, window, cx),
                                ))
                                .into_any_element(),
                        ),
                    )
                    .debug_selector(|| "relays-landing".into()),
                )
            } else {
                self.overview(&t, &listing, room, error_above, cx)
            }
        };
        // A drag held on a board that is no longer drawn, or swapped for
        // another, ends without a word: nothing follows it while it is
        // gone, and its press meant nothing on the board shown now.
        if self.board_shown != board_was {
            self.board_drag.let_go(cx);
        }
        pane::page(&t, list, detail)
            .id("relays-root")
            .track_focus(&self.focus)
            // A press on Undo or Redo sets it again.
            .capture_any_mouse_down(cx.listener(|page, _, _, _| page.history_pressed = false))
            .relative()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|page, _, window, cx| {
                    if window.focused(cx).is_none() {
                        window.focus(&page.focus, cx);
                    }
                }),
            )
            .on_key_down(cx.listener(|page, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if (key.modifiers.control || key.modifiers.platform)
                    && (key.key == "z" || key.key == "y")
                    && window.focused(cx).is_some_and(|focus| focus == page.focus)
                {
                    page.step_history(key.key == "y" || key.modifiers.shift, cx);
                    cx.stop_propagation();
                } else if let Some(zoom) =
                    ahjo_app_kit::zoom::from_key(key, window, cx).filter(|_| {
                        // Only a canvas on screen has a zoom of its own: a run's
                        // steps are sized with the app.
                        page.board_shown.is_some()
                            && window.focused(cx).is_some_and(|focus| focus == page.focus)
                    })
                {
                    // The canvas zooms as every surface does; Ctrl+0 goes
                    // back to the view it opened at.
                    match zoom {
                        ahjo_app_kit::zoom::Zoom::In => page.canvas.step(true),
                        ahjo_app_kit::zoom::Zoom::Out => page.canvas.step(false),
                        ahjo_app_kit::zoom::Zoom::Reset => page.canvas.reopen(),
                    }
                    cx.stop_propagation();
                    cx.notify();
                } else if (key.key == "f2" || key.key == "delete")
                    && !key.modifiers.modified()
                    && window.focused(cx).is_some_and(|focus| focus == page.focus)
                    && !page.is_showing_run()
                    && !page.is_card_panel_open()
                {
                    // The open relay's own, as its menu's rows say; Delete
                    // is first the chosen card's, which is drawn as chosen.
                    if key.key == "f2" {
                        page.rename_open(window, cx);
                    } else if !page.delete_chosen(cx) {
                        page.delete_open(cx);
                    }
                    cx.stop_propagation();
                } else if key.key == "escape" {
                    // What is open in place on the page; what opened over
                    // it is the shell's to close.
                    if page.is_renaming() {
                        page.cancel_rename(cx);
                    } else if page.comments_ui.open.is_some() {
                        page.close_comments(cx);
                    } else if page.is_card_panel_open() {
                        page.close_editor(window, cx);
                    }
                    cx.stop_propagation();
                }
            }))
            .text_color(t.text)
    }
}

/// Whether value `i` of an input card must be given: both words, the one that
/// holds outlined, each with what pressing it sets.
fn needs(
    t: &ahjo_app_kit::theme::Theme,
    of: &'static str,
    i: usize,
    required: bool,
) -> [(gpui::Stateful<Div>, bool); 2] {
    [("Required", true), ("Optional", false)].map(|(word, sets)| {
        let selector = format!("{of}-{}-{i}", word.to_lowercase());
        let kind = if required == sets {
            Kind::Plain
        } else {
            Kind::Quiet
        };
        let chip = kit::button(t, gpui::SharedString::from(selector.clone()), word, kind)
            .debug_selector(move || selector);
        (chip, sets)
    })
}

/// The name of one field of several that make up a value, quieter than the
/// panel's own labels.
fn asked(t: &ahjo_app_kit::theme::Theme, name: &'static str) -> Div {
    div()
        .text_size(px(size::SMALL))
        .text_color(t.text2)
        .child(name)
}

/// A control held at its own width on the left of the step editor.
fn left(control: impl IntoElement) -> Div {
    div().flex().child(control)
}

#[cfg(test)]
pub(crate) fn assert_patch_decodes(patch: &impl serde::Serialize) {
    let encoded = serde_json::to_vec(patch).unwrap();
    serde_json::from_slice::<ahjo_relays_contract::RelayChange>(&encoded)
        .unwrap_or_else(|error| panic!("{}: {error}", String::from_utf8_lossy(&encoded)));
}

#[cfg(test)]
mod tests {
    #[test]
    fn saving_staffing_keeps_other_and_later_drafts_unsaved() {
        let mut baseline = super::EditorSnapshot {
            fields: vec![String::new(); 22],
            inputs: vec![],
            outputs: vec![],
        };
        let mut submitted = baseline.clone();
        submitted.fields[1] = "unsaved brief".into();
        submitted.fields[11] = "saved harness".into();
        let mut now = submitted.clone();
        now.fields[11] = "newer harness".into();
        baseline.accept_fields(&submitted, 10..14);
        assert_eq!(baseline.fields[11], "saved harness");
        assert_ne!(baseline.fields[11], now.fields[11]);
        assert_ne!(baseline.fields[1], now.fields[1]);
    }
}
