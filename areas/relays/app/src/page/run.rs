//! Run controls and views; the channel projection remains in the store.
use super::*;
use crate::store::run_state;

use ahjo_app_kit::frame::Status;
use ahjo_app_kit::{ask::Ask, theme::Theme};
use ahjo_relays_contract::{
    Relay, RunAttempts, RunProjection,
    commands::{RelayRun, RelayStarted},
    run_commands::{RunAbort, RunApprove, RunPick, RunReject, RunShow},
};
use gpui::{AnyElement, FocusHandle, Focusable, SharedString, Subscription};
use std::collections::BTreeMap;

pub(super) struct RunUi {
    pub(super) selected: Option<String>,
    /// The card whose read-only panel is open on the run's board.
    pub(super) inspect: Option<String>,
    /// The open step's live seats, their screens and what is written to
    /// them.
    pub(super) seats: super::run_step::SeatFollow,
    /// Which attempt each step's panel shows, and what is opened in it.
    pub(super) columns: super::step_columns::Columns,
    /// What the open step's closed seats did, read from their
    /// conversations.
    pub(super) conversations: super::run_conversation::Conversations,
    pub(super) reveal_step: Option<String>,
    pub(super) frozen: Option<Relay>,
    pub(super) starting: bool,
    /// What the start form is opened from; none (an ask from another
    /// page) opens it beside the relay's Start.
    pub(super) start_at: Option<Spot>,
    /// The relay's Start, which a start asked for elsewhere opens beside.
    pub(super) start_button: popup::Opener,
    /// The start form's popup, while it is open.
    pub(super) start_popup: Option<PopupId>,
    pub(super) start_keys_ready: bool,
    pub(super) start_subs: Vec<Subscription>,
    pub(super) target: Option<String>,
    pub(super) start_card: Option<String>,
    pub(super) start_definition: Option<(Relay, String)>,
    pub(super) request_id: String,
    pub(super) uncertain: Option<RelayRun>,
    pub(super) cwd: Entity<TextField>,
    pub(super) repository: Entity<TextField>,
    pub(super) base: Entity<TextField>,
    pub(super) issue: Entity<TextField>,
    pub(super) paths: Entity<TextField>,
    keep_sessions: bool,
    missing_input: Option<String>,
    fields_scroll: popup::FormScroll,
    pub(super) busy: bool,
    /// Stop's confirmation, beside Stop, while it is open.
    pub(super) stop_popup: Option<PopupId>,
    pub(super) stop_reason: Entity<TextField>,
    /// The start form shows its rarely needed fields.
    pub(super) start_more: bool,
    /// A one-second redraw is pending so a shown running run's clock moves.
    pub(super) ticking: bool,
    /// The run shows as its graph, each card in its step's state, instead
    /// of the steps table.
    pub(super) graph: bool,
    /// Every file the run left in its folder shows, not the first few.
    pub(super) all_written: bool,
    /// The problem (by its event's seq) whose reason shows every path it names.
    pub(super) whole_reason: Option<u64>,
    pub(super) fields: BTreeMap<String, Entity<TextField>>,
    pub(super) reasons: BTreeMap<String, Entity<TextField>>,
    pub(super) error: Option<String>,
    pub(super) findings: Vec<String>,
    pub(super) attempts: Option<RunAttempts>,
    /// The attempt each step's links on the board are for, where one was
    /// chosen; else its latest.
    pub(super) board_attempts: BTreeMap<String, i64>,
    pub(super) attempt_window: Option<crate::store::attempts::AttemptsWindow>,
    /// What the attempts were asked for from, and their popup once read.
    pub(super) attempts_from: Option<Spot>,
    pub(super) attempts_focus: FocusHandle,
    /// The attempts side by side: what their outputs hold, and the zoom.
    pub(super) grid: super::attempts_grid::Grid,
    /// The picture open large from them.
    pub(super) large_focus: FocusHandle,
    pub(super) attempt_reason: Entity<TextField>,
    pub(super) attempts_at: Option<usize>,
    pub(super) pending_attempt: Option<(String, bool, Option<i64>)>,
    pub(super) evidence: crate::store::evidence::Store,
    pub(super) gates: BTreeMap<
        String,
        (
            u64,
            Result<Option<ahjo_relays_contract::GateDecision>, String>,
        ),
    >,
}
impl RunUi {
    pub fn new(cx: &mut Context<RelaysPage>) -> Self {
        let cwd = cx.new(|cx| TextField::new(cx, "Working folder"));
        // The start form says where files will go as the folder is typed.
        cx.observe(&cwd, |_, _, cx| cx.notify()).detach();
        Self {
            selected: None,
            inspect: None,
            seats: Default::default(),
            columns: Default::default(),
            conversations: Default::default(),
            reveal_step: None,
            frozen: None,
            starting: false,
            start_at: None,
            start_button: Default::default(),
            start_popup: None,
            start_keys_ready: false,
            start_subs: Vec::new(),
            target: None,
            start_card: None,
            start_definition: None,
            request_id: uuid::Uuid::new_v4().to_string(),
            uncertain: None,
            cwd,
            repository: cx.new(|cx| TextField::new(cx, "Repository")),
            base: cx.new(|cx| TextField::new(cx, "Base")),
            issue: cx.new(|cx| TextField::new(cx, "Issue reference")),
            paths: cx.new(|cx| TextField::new(cx, "Context paths, one per line").prose()),
            keep_sessions: false,
            missing_input: None,
            fields_scroll: Default::default(),
            busy: false,
            stop_popup: None,
            stop_reason: cx.new(|cx| TextField::new(cx, "Why (optional)")),
            start_more: false,
            ticking: false,
            graph: false,
            all_written: false,
            whole_reason: None,
            fields: BTreeMap::new(),
            reasons: BTreeMap::new(),
            error: None,
            findings: vec![],
            attempts: None,
            board_attempts: BTreeMap::new(),
            attempt_window: None,
            attempts_from: None,
            attempts_focus: cx.focus_handle(),
            grid: Default::default(),
            large_focus: cx.focus_handle(),
            attempt_reason: cx.new(|cx| TextField::new(cx, "Why this attempt?")),
            attempts_at: None,
            pending_attempt: None,
            evidence: Default::default(),
            gates: BTreeMap::new(),
        }
    }
}
impl RelaysPage {
    pub(super) fn run_unsaved(&self, cx: &gpui::App) -> Option<String> {
        if self.run.uncertain.is_some() {
            return Some("Unconfirmed run start".into());
        }
        if self.run.starting
            && (self
                .run
                .fields
                .values()
                .any(|f| !f.read(cx).text.is_empty())
                || self.run.cwd.read(cx).text != self.last_folder().unwrap_or_default()
                || self.run.keep_sessions
                || [
                    &self.run.repository,
                    &self.run.base,
                    &self.run.issue,
                    &self.run.paths,
                ]
                .iter()
                .any(|f| !f.read(cx).text.is_empty()))
        {
            return Some("Run input".into());
        }
        if self
            .run
            .reasons
            .values()
            .any(|f| !f.read(cx).text.is_empty())
        {
            return Some("Gate reason".into());
        }
        None
    }
    /// The run shown is let go: its popups (the start form, Stop's
    /// confirmation, the attempts) close with it, since each holds the
    /// press and the keyboard until it does, and what it drew is gone.
    pub(super) fn reset_run(&mut self, cx: &mut Context<Self>) {
        self.end_stop(cx);
        self.end_start(cx);
        self.end_attempts(cx);
        self.run = RunUi::new(cx);
    }
    pub(super) fn reveal_run(&mut self, id: String, part: Option<String>, cx: &mut Context<Self>) {
        self.show_run(id, cx);
        self.run.reveal_step = part;
        cx.notify();
    }
    pub(super) fn start_uncertain(&self) -> bool {
        self.run.uncertain.is_some()
    }
    pub(super) fn is_showing_run(&self) -> bool {
        self.run.selected.is_some() || self.run.starting
    }
    pub(super) fn selected_run(&self) -> Option<&RunProjection> {
        let (node, _) = self.state.selected.as_ref()?;
        self.state
            .nodes
            .get(node)?
            .runs
            .get(self.run.selected.as_ref()?)
    }
    pub(super) fn show_run(&mut self, run: String, cx: &mut Context<Self>) {
        if self.run_unsaved(cx).is_some() {
            self.run.error =
                Some("Save or send the current run draft before opening another run.".into());
            cx.notify();
            return;
        }
        let Some((node, _)) = self.state.selected.clone() else {
            return;
        };
        self.canvas.invalidate_fit();
        self.run.selected = Some(run.clone());
        self.run.reveal_step = None;
        self.end_stop(cx);
        self.end_start(cx);
        self.run.frozen = None;
        self.run.attempts = None;
        self.run.board_attempts.clear();
        self.run.columns = Default::default();
        self.end_attempts(cx);
        self.run.attempts_at = None;
        self.run.pending_attempt = None;
        self.run.evidence = Default::default();
        self.run.conversations = Default::default();
        self.run.all_written = false;
        self.run.whole_reason = None;
        self.run.gates.clear();
        self.run.reasons.clear();
        self.run.error = None;
        let asked = self.host.call(
            NodeId(node),
            RunShow {
                run: run.clone(),
                relay: true,
                ..Default::default()
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let result = asked.await;
            let _ = this.update(cx, |page, cx| {
                if page.run.selected.as_deref() != Some(&run) {
                    return;
                }
                match result {
                    Ok(answer) => {
                        page.run.frozen = answer.relay;
                        page.board_read(cx);
                    }
                    Err(error) => {
                        page.run.error = Some(format!("{}: {}", error.code, error.message))
                    }
                }
                cx.notify();
            });
        })
        .detach();
        self.sync_gate(cx);
        cx.notify();
    }
    pub(super) fn sync_gate(&mut self, cx: &mut Context<Self>) {
        let (Some((node, _)), Some(run_id), Some(run)) = (
            self.state.selected.clone(),
            self.run.selected.clone(),
            self.selected_run().cloned(),
        ) else {
            return;
        };
        self.run
            .reasons
            .retain(|id, _| run.waiting_gates.iter().any(|g| g.gate_id == *id));
        for gate in &run.waiting_gates {
            if self
                .run
                .gates
                .get(&gate.gate_id)
                .is_none_or(|(seq, _)| *seq != gate.requested_seq)
            {
                self.run.reasons.insert(
                    gate.gate_id.clone(),
                    cx.new(|cx| TextField::new(cx, "Your reason").prose()),
                );
            }
        }
        self.run.gates.retain(|id, (seq, _)| {
            run.waiting_gates
                .iter()
                .any(|g| g.gate_id == *id && g.requested_seq == *seq)
        });
        if self
            .run
            .evidence
            .read_at
            .is_none_or(|at| at < run.event_count)
        {
            self.read_evidence(&node, &run_id, run.event_count, cx);
        }
        // Read again as the run moves on once read: for the attempts view,
        // or the board, which links what each attempt took and gave. A
        // finished run moves no more, so it is read once.
        let read = match self.run.attempts_at {
            Some(at) => at < run.event_count,
            None => self.run.graph,
        };
        if read {
            self.attempts(cx);
        }
        self.follow_seats(true, cx);
        let mut pending = Vec::new();
        for gate in run.waiting_gates {
            if !self.run.gates.contains_key(&gate.gate_id) {
                self.run
                    .gates
                    .insert(gate.gate_id.clone(), (gate.requested_seq, Ok(None)));
                pending.push((gate.gate_id, gate.requested_seq));
            }
        }
        if pending.is_empty() {
            return;
        }
        let asked = self.host.call(
            NodeId(node.clone()),
            RunShow {
                run: run_id.clone(),
                ..Default::default()
            },
            cx,
        );
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let result = asked.await;
            let _ = this.update(cx, |page, cx| {
                if page.generation != generation || page.run.selected.as_deref() != Some(&run_id) {
                    return;
                }
                for (id, seq) in pending {
                    if page
                        .run
                        .gates
                        .get(&id)
                        .is_none_or(|(current, _)| *current != seq)
                    {
                        continue;
                    }
                    let request = match &result {
                        Ok(answer) => answer
                            .asks
                            .iter()
                            .find(|ask| ask.gate.as_deref() == Some(&id) && ask.seq == Some(seq))
                            .and_then(|ask| ask.request.as_ref())
                            .filter(|request| request.requested_seq == seq)
                            .cloned()
                            .ok_or_else(|| "Gate request changed. Try again.".to_owned()),
                        Err(error) => Err(error.message.clone()),
                    };
                    page.run.gates.insert(id, (seq, request.map(Some)));
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn clear_start_context(&mut self, cx: &mut Context<Self>) {
        self.run.keep_sessions = false;
        self.run.missing_input = None;
        self.run.fields_scroll = Default::default();
        for field in [
            &self.run.repository,
            &self.run.base,
            &self.run.issue,
            &self.run.paths,
        ] {
            field.update(cx, |field, cx| field.set("", false, cx));
        }
        let folder = self.last_folder().unwrap_or_default();
        self.run
            .cwd
            .update(cx, |field, cx| field.set(&folder, false, cx));
    }
    /// The open node's runs, newest first.
    fn node_runs(&self) -> Vec<&RunProjection> {
        let mut runs: Vec<&RunProjection> = self
            .state
            .selected
            .as_ref()
            .and_then(|(node, _)| self.state.nodes.get(node))
            .map(|feed| feed.runs.values().collect())
            .unwrap_or_default();
        runs.sort_by(|a, b| b.started_at.cmp(&a.started_at));
        runs
    }
    /// The folder last chosen for a run of this relay, else for any run.
    fn last_folder(&self) -> Option<String> {
        let here = self.state.selected.as_ref().map(|(_, slug)| slug.as_str());
        let runs = self.node_runs();
        let chosen = |run: &&&RunProjection| !run.cwd.is_empty() && !made_for(run);
        runs.iter()
            .filter(chosen)
            .find(|run| Some(run.relay_slug.as_str()) == here)
            .or_else(|| runs.iter().find(chosen))
            .map(|run| run.cwd.clone())
    }
    /// Where a run's files go, said before it starts.
    fn files_go(&self, cx: &gpui::App) -> String {
        let repository = self.run.repository.read(cx).text.trim().to_owned();
        let folder = self.run.cwd.read(cx).text.trim().to_owned();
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
    pub(super) fn prepare_run(&mut self, cx: &mut Context<Self>) {
        let Some(card) = self
            .state
            .relay
            .as_ref()
            .and_then(|m| m.input_cards.first())
            .map(|c| c.id.clone())
        else {
            self.state.error = Some("This relay has no input card.".into());
            cx.notify();
            return;
        };
        self.prepare_card_run(&card, cx);
    }
    /// Start at the Input card whose play control was used.
    pub(super) fn prepare_card_run(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.relay_input_runnable(id) {
            // What it lacks, listed under the board and marked on it.
            self.run_tried = true;
            self.todo_open = true;
        }
        if self.unsaved(cx).is_some() {
            self.state.error = Some("Save or discard the current draft first.".into());
            cx.notify();
            return;
        }
        let Some(input) = self
            .state
            .relay
            .as_ref()
            .and_then(|m| m.input_cards.iter().find(|c| c.id == id))
        else {
            return;
        };
        let fields: Vec<(String, bool)> = if input.inputs.is_empty() {
            vec![("brief".into(), true)]
        } else {
            input
                .inputs
                .iter()
                .map(|i| {
                    (
                        i.name.clone(),
                        i.kind.effective() == ahjo_relays_contract::PortKind::Text,
                    )
                })
                .collect()
        };
        let Some(definition) = self.state.relay.clone().zip(self.state.relay_etag.clone()) else {
            return;
        };
        self.clear_start_context(cx);
        self.run.start_definition = Some(definition);
        self.run.target = None;
        self.run.start_card = Some(id.to_owned());
        self.run.request_id = uuid::Uuid::new_v4().to_string();
        self.run.uncertain = None;
        self.run.fields = fields
            .into_iter()
            .map(|(name, prose)| {
                let field = cx.new(|cx| {
                    let field = TextField::new(cx, &name);
                    if prose { field.prose() } else { field }
                });
                (name, field)
            })
            .collect();
        self.run.selected = None;
        self.run.findings.clear();
        self.run.error = None;
        self.run.start_keys_ready = false;
        self.run.starting = true;
        self.open_start(cx);
        cx.notify();
    }
    /// Open another relay with a run's output as its first input and
    /// the run's folder as where it works.
    pub(super) fn use_output(
        &mut self,
        node: String,
        slug: String,
        value: String,
        folder: String,
        cx: &mut Context<Self>,
    ) {
        self.carry = Some((value, folder));
        let target = (node.clone(), slug.clone());
        self.open(node, slug, cx);
        if self.state.selected.as_ref() != Some(&target) {
            self.carry = None;
        }
    }
    /// The start form of the open relay, its first input holding `value`.
    pub(super) fn start_with(&mut self, value: &str, folder: &str, cx: &mut Context<Self>) {
        // Asked for from another page: nothing here was clicked.
        self.run.start_at = None;
        self.prepare_run(cx);
        if !folder.is_empty() {
            self.run
                .cwd
                .update(cx, |field, cx| field.set(folder, false, cx));
        }
        let first = self
            .state
            .relay
            .as_ref()
            .and_then(|m| m.input_cards.first())
            .and_then(|card| card.inputs.first())
            .map(|input| input.name.clone())
            .unwrap_or_else(|| "brief".into());
        if let Some(field) = self.run.fields.get(&first) {
            field.update(cx, |field, cx| field.set(value, false, cx));
        }
    }
    /// The start form for a finished run's relay, holding its inputs.
    pub(super) fn run_again(
        &mut self,
        card: &str,
        inputs: &[(String, String)],
        cx: &mut Context<Self>,
    ) {
        let known = self
            .state
            .relay
            .as_ref()
            .is_some_and(|m| m.input_cards.iter().any(|c| c.id == card));
        if known {
            self.prepare_card_run(card, cx);
        } else {
            self.prepare_run(cx);
        }
        for (name, field) in &self.run.fields {
            if let Some((_, value)) = inputs.iter().find(|(given, _)| given == name) {
                field.update(cx, |field, cx| field.set(value, false, cx));
            }
        }
    }
    pub(super) fn prepare_step_run(&mut self, id: String, cx: &mut Context<Self>) {
        if self.start_uncertain() {
            return;
        }
        if self.unsaved(cx).is_some() {
            self.state.error = Some("Save or discard the current draft first.".into());
            cx.notify();
            return;
        }
        let Some(definition) = self.state.relay.clone().zip(self.state.relay_etag.clone()) else {
            return;
        };
        self.clear_start_context(cx);
        self.run.start_definition = Some(definition);
        self.run.target = Some(id);
        self.run.start_card = None;
        self.run.request_id = uuid::Uuid::new_v4().to_string();
        self.run.uncertain = None;
        self.run.fields = [(
            "brief".to_string(),
            cx.new(|cx| TextField::new(cx, "Brief").prose()),
        )]
        .into_iter()
        .collect();
        self.run.selected = None;
        self.run.findings.clear();
        self.run.error = None;
        self.run.start_keys_ready = false;
        self.run.starting = true;
        self.editor = None;
        self.open_start(cx);
        cx.notify();
    }
    /// The start form's fields in the order Tab goes through them.
    fn start_order(&self) -> Vec<Entity<TextField>> {
        let mut order: Vec<Entity<TextField>> = self
            .state
            .relay
            .as_ref()
            .and_then(|relay| {
                relay
                    .input_cards
                    .iter()
                    .find(|card| self.run.start_card.as_deref() == Some(card.id.as_str()))
            })
            .map(|card| {
                card.inputs
                    .iter()
                    .filter_map(|input| self.run.fields.get(&input.name).cloned())
                    .collect()
            })
            .unwrap_or_default();
        if order.is_empty() {
            order.extend(self.run.fields.values().cloned());
        }
        order.extend([
            self.run.issue.clone(),
            self.run.cwd.clone(),
            self.run.repository.clone(),
            self.run.base.clone(),
            self.run.paths.clone(),
        ]);
        order
    }
    pub(super) fn setup_start_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.run.starting || self.run.start_keys_ready {
            return;
        }
        self.run.start_keys_ready = true;
        self.run.start_subs.clear();
        let order = self.start_order();
        for (index, field) in order.iter().enumerate() {
            let order = order.clone();
            self.run.start_subs.push(cx.subscribe_in(
                field,
                window,
                move |page, _, event: &FieldEvent, window, cx| match event {
                    FieldEvent::Submit | FieldEvent::SubmitAlt => page.start_run(window, cx),
                    FieldEvent::Changed if page.run.missing_input.is_some() => cx.notify(),
                    FieldEvent::Tab => ahjo_app_kit::widgets::field::focus(
                        &order[(index + 1) % order.len()],
                        window,
                        cx,
                    ),
                    _ => {}
                },
            ));
        }
    }
    /// Opens the start form beside what started it, or the relay's
    /// Start as next drawn, the keyboard in its first field. A press
    /// outside leaves what was typed; Escape or Cancel closes it, but not
    /// while its start is unanswered.
    fn open_start(&mut self, cx: &mut Context<Self>) {
        if self.run.start_popup.is_some() {
            return;
        }
        if let Some(spot) = self.run.start_at.take() {
            return self.open_start_at(spot, cx);
        }
        let (open, missed) = (cx.entity().downgrade(), cx.entity().downgrade());
        self.run.start_button.when_drawn(
            cx,
            move |spot, _, cx| {
                let _ = open.update(cx, |p, cx| {
                    if p.run.start_popup.is_none() {
                        p.open_start_at(spot, cx)
                    }
                });
            },
            move |cx| {
                let _ = missed.update(cx, |p, cx| {
                    p.run.starting = false;
                    p.run.fields.clear();
                    let words = "The start form did not open: the relay's Start was not shown.";
                    p.host.report(Status::failure(words), cx);
                    cx.notify();
                });
            },
        );
        cx.notify();
    }
    fn open_start_at(&mut self, spot: Spot, cx: &mut Context<Self>) {
        let view = popup::drawn(&cx.entity(), |p: &mut Self, _, cx| p.run_start_form(cx), cx);
        let (asked, closed) = (cx.entity().downgrade(), cx.entity().downgrade());
        let mut start = Popup::beside(spot, view)
            .outside(Outside::Keep)
            .may_close(move |_, cx| {
                asked
                    .read_with(cx, |p, _| !p.run.busy && p.run.uncertain.is_none())
                    .unwrap_or(true)
            })
            .on_dismiss(move |_, cx| {
                let _ = closed.update(cx, |p, cx| p.start_closed(cx));
            });
        if let Some(first) = self.start_order().first() {
            start = start.focus(first.read(cx).focus_handle(cx));
        }
        self.run.start_popup = self.host.popup(start, cx);
    }
    /// The start form's popup closed: what was typed goes.
    fn start_closed(&mut self, cx: &mut Context<Self>) {
        if self.run.start_popup.take().is_none() {
            return;
        }
        self.run.starting = false;
        self.run.fields.clear();
        self.run.error = None;
        self.run.findings.clear();
        cx.notify();
    }
    /// The start form is done with: it closes, keeping nothing open.
    pub(super) fn end_start(&mut self, cx: &mut Context<Self>) {
        self.run.starting = false;
        if let Some(id) = self.run.start_popup.take() {
            self.host.close_popup(id, cx);
        }
    }
    /// Stop pressed: its confirmation beside it, the keyboard in its
    /// reason.
    pub(super) fn open_stop(&mut self, at: Spot, cx: &mut Context<Self>) {
        self.run
            .stop_reason
            .update(cx, |field, cx| field.set("", false, cx));
        let view = popup::drawn(&cx.entity(), |p: &mut Self, _, cx| p.stop_form(cx), cx);
        let page = cx.entity().downgrade();
        self.run.stop_popup = self.host.popup(
            Popup::beside(at, view)
                .focus(self.run.stop_reason.read(cx).focus_handle(cx))
                .on_dismiss(move |_, cx| {
                    let _ = page.update(cx, |p, _| p.run.stop_popup = None);
                }),
            cx,
        );
    }
    fn end_stop(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.run.stop_popup.take() {
            self.host.close_popup(id, cx);
        }
    }
    pub(super) fn start_run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.run.busy {
            return;
        }
        let (Some((node, slug)), Some((m, etag))) = (
            self.state.selected.clone(),
            self.run.start_definition.as_ref(),
        ) else {
            return;
        };
        self.run.missing_input = None;
        if self.run.uncertain.is_none()
            && self
                .state
                .relay
                .as_ref()
                .is_none_or(|current| current.rev != m.rev)
        {
            self.run.findings = vec!["The relay changed since this dialog opened. Cancel and start again to see what would run.".into()];
            cx.notify();
            return;
        }
        let etag = etag.clone();
        let target = self.run.target.clone();
        let input_card_id = if target.is_none() {
            self.run.start_card.clone().unwrap_or_default()
        } else {
            String::new()
        };
        // An uncertain start must retry its exact body. For a fresh start,
        // tell the user about missing required inputs before sending it.
        let input = m.input_cards.iter().find(|card| card.id == input_card_id);
        if self.run.uncertain.is_none()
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
                self.run
                    .fields
                    .get(*name)
                    .is_none_or(|field| field.read(cx).text.trim().is_empty())
            }) {
                self.run.missing_input = Some(name.to_owned());
                if let Some(field) = self.run.fields.get(name) {
                    ahjo_app_kit::widgets::field::focus(field, window, cx);
                }
                self.run.fields_scroll.reveal(name, window, cx);
                self.run.findings.clear();
                self.run.error = None;
                cx.notify();
                return;
            }
        }
        let values = self
            .run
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
            relay: slug,
            input: (!input_card_id.is_empty()).then_some(input_card_id),
            from: target,
            expected_rev: Some(m.rev),
            expected_etag: Some(etag),
            inputs: values,
            actor: Some("user".into()),
            request_id: Some(self.run.request_id.clone()),
            rerun_of: None,
            cwd: Some(self.run.cwd.read(cx).text.clone()),
            repository: Some(self.run.repository.read(cx).text.clone()),
            base: Some(self.run.base.read(cx).text.clone()),
            keep_sessions: self.run.keep_sessions,
            issue: Some(self.run.issue.read(cx).text.clone()),
            context_paths: self
                .run
                .paths
                .read(cx)
                .text
                .lines()
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(str::to_owned)
                .collect(),
        };
        let start = self.run.uncertain.clone().unwrap_or(start);
        self.run.uncertain = Some(start.clone());
        self.run.busy = true;
        self.run.error = None;
        self.run.findings.clear();
        let asked = self.host.call(NodeId(node), start, cx);
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let result = asked.await;
            let _ = this.update(cx, |page, cx| {
                if generation != page.generation {
                    return;
                }
                page.run.busy = false;
                match start_answer(result) {
                    StartAnswer::Started(id) => {
                        page.run.uncertain = None;
                        page.end_start(cx);
                        page.show_run(id, cx);
                    }
                    StartAnswer::Refused(error) => {
                        page.run.uncertain = None;
                        if let Some(findings) = ahjo_relays_contract::admission_findings(&error) {
                            page.run.error = Some(if findings.is_empty() {
                                format!("The run could not start: {}", error.message)
                            } else {
                                "The run could not start:".into()
                            });
                            page.run.findings = findings
                                .iter()
                                .map(|finding| {
                                    if finding.card_id.is_empty() {
                                        finding.message.clone()
                                    } else {
                                        let name = page
                                            .state
                                            .relay
                                            .as_ref()
                                            .map(|m| m.card_name(&finding.card_id))
                                            .unwrap_or(&finding.card_id);
                                        format!("{name}: {}", finding.message)
                                    }
                                })
                                .collect();
                        } else {
                            page.run.error = Some(error.message);
                        }
                    }
                    StartAnswer::Unknown(reason) => {
                        page.run.error = Some(format!(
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
    pub(super) fn run_command<C: ahjo_core::TypedCommand>(
        &mut self,
        command: impl FnOnce(String) -> C,
        cx: &mut Context<Self>,
    ) {
        if self.run.busy {
            return;
        }
        let (Some((node, _)), Some(run)) = (self.state.selected.clone(), self.run.selected.clone())
        else {
            return;
        };
        let node = NodeId(node);
        self.run.busy = true;
        self.run.error = None;
        let asked = self.host.call(node.clone(), command(run.clone()), cx);
        cx.spawn(async move |this, cx| {
            let result = asked.await;
            let _ = this.update(cx, |page, cx| {
                if page.run.selected.as_deref() != Some(&run)
                    || page
                        .state
                        .selected
                        .as_ref()
                        .is_none_or(|(n, _)| n != node.as_str())
                {
                    return;
                }
                page.run.busy = false;
                if let Err(error) = result {
                    page.run.error = Some(format!("{}: {}", error.code, error.message));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    pub(super) fn verdict(&mut self, gate: &str, seq: u64, verdict: &str, cx: &mut Context<Self>) {
        let reason = self.run.reasons.get(gate).map(|f| f.read(cx).text.clone());
        if verdict == "pass" {
            self.run_command(
                |run| RunApprove {
                    run,
                    gate: gate.into(),
                    seq,
                    reason,
                    actor: Some("user".into()),
                    seat_id: None,
                },
                cx,
            );
        } else {
            self.run_command(
                |run| RunReject {
                    run,
                    gate: gate.into(),
                    seq,
                    reason,
                    actor: Some("user".into()),
                    seat_id: None,
                },
                cx,
            );
        }
    }
    /// Pick a candidate: an attempt, and its step where several steps feed
    /// the gate.
    pub(super) fn pick(
        &mut self,
        gate: &str,
        seq: u64,
        (step, attempt): (Option<String>, i64),
        cx: &mut Context<Self>,
    ) {
        let reason = self.run.reasons.get(gate).map(|f| f.read(cx).text.clone());
        self.pick_with_reason(gate, seq, (step, attempt), reason, cx);
    }
    pub(super) fn pick_with_reason(
        &mut self,
        gate: &str,
        seq: u64,
        (step, attempt): (Option<String>, i64),
        reason: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.run_command(
            |run| RunPick {
                run,
                gate: gate.into(),
                seq,
                attempt,
                step,
                reason,
                actor: Some("user".into()),
                seat_id: None,
            },
            cx,
        );
    }
    pub(super) fn read_evidence(
        &mut self,
        node: &str,
        run: &str,
        at: usize,
        cx: &mut Context<Self>,
    ) {
        self.run.evidence.read_at = Some(at);
        let node = node.to_owned();
        let run = run.to_owned();
        let asked = self.host.call(
            NodeId(node.clone()),
            RunShow {
                run: run.clone(),
                evidence: true,
                timeline: true,
                ..Default::default()
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let result = asked.await;
            let _ = this.update(cx, |page, cx| {
                if page.run.selected.as_deref() != Some(&run)
                    || page.state.selected.as_ref().is_none_or(|(n, _)| n != &node)
                    || page.run.evidence.read_at != Some(at)
                {
                    return;
                }
                match result {
                    Ok(answer) => match answer.evidence {
                        Some(evidence) => {
                            page.run.evidence.timeline = answer.timeline.map(|timeline| {
                                let scale =
                                    crate::store::timeline::Scale::of(&timeline, timeline.last_ms);
                                (timeline, scale)
                            });
                            page.run.evidence.timeline_error = (!answer.timeline_error.is_empty())
                                .then_some(answer.timeline_error);
                            page.run.evidence.evidence = Some(evidence);
                            page.run.evidence.error = None;
                        }
                        None => page.run.evidence.error = Some("The node sent no evidence.".into()),
                    },
                    Err(error) => page.run.evidence.error = Some(error.message),
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn attempts(&mut self, cx: &mut Context<Self>) {
        let (Some((node, _)), Some(run)) = (self.state.selected.clone(), self.run.selected.clone())
        else {
            return;
        };
        let at = self
            .selected_run()
            .map(|r| r.event_count)
            .unwrap_or_default();
        self.run.attempts_at = Some(at);
        let asked = self.host.call(
            NodeId(node.clone()),
            RunShow {
                run: run.clone(),
                attempts: true,
                ..Default::default()
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let result = asked.await;
            let _ = this.update(cx, |page, cx| {
                if page.run.selected.as_deref() != Some(&run)
                    || page.state.selected.as_ref().is_none_or(|(n, _)| n != &node)
                    || page.run.attempts_at != Some(at)
                {
                    return;
                }
                match result {
                    Ok(answer) => match answer.attempts {
                        Some(attempts) => {
                            if let Some(window) = &mut page.run.attempt_window
                                && let Some(step) =
                                    attempts.steps.iter().find(|s| s.step_id == window.step)
                            {
                                window.read(step.clone(), None);
                                window.read_at = at;
                            }
                            page.run.attempts = Some(attempts);
                            page.read_conversations(cx);
                            if let Some((step_id, compare, chosen)) =
                                page.run.pending_attempt.take()
                                && let (Some(data), Some((node, _))) =
                                    (&page.run.attempts, &page.state.selected)
                                && let Some(step) =
                                    data.steps.iter().find(|s| s.step_id == step_id).cloned()
                            {
                                let mut window = crate::store::attempts::AttemptsWindow::new(
                                    node,
                                    &run,
                                    &step_id,
                                    &step.title,
                                    at,
                                );
                                window.read(step, None);
                                if let Some(attempt) = chosen {
                                    window.choose(attempt);
                                }
                                if compare {
                                    window.toggle_compare();
                                }
                                page.run.attempt_window = Some(window);
                                page.open_attempts(cx);
                            }
                            page.grid_read(cx);
                            page.board_read(cx);
                        }
                        None => page.run.error = Some("The node sent no attempts.".into()),
                    },
                    Err(e) => page.run.error = Some(e.message),
                }
                cx.notify();
            });
        })
        .detach();
    }
    /// The step's attempts window beside `from`, with `attempt` chosen in
    /// it (none: as a gate's Compare opens it), keeping the run and node
    /// across the read.
    pub(super) fn show_step_attempt(
        &mut self,
        step: &str,
        attempt: Option<i64>,
        from: Spot,
        cx: &mut Context<Self>,
    ) {
        self.run.pending_attempt = Some((step.to_owned(), false, attempt));
        self.run.attempts_from = Some(from);
        self.attempts(cx);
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
                .on_click(cx.listener(move |p, _, window, cx| {
                    let field = field.clone();
                    ahjo_app_kit::widgets::path_picker::pick(
                        p.host.clone(),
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
        let runs = self
            .state
            .selected
            .as_ref()
            .and_then(|(node, _)| self.state.nodes.get(node))
            .map(|feed| {
                let here = self
                    .state
                    .selected
                    .as_ref()
                    .map_or("", |(_, slug)| slug.as_str());
                crate::store::run_state::earlier_outputs(feed.runs.values(), kind, here, 6)
            })
            .unwrap_or_default();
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
    /// The start form, in its popup.
    fn run_start_form(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = &theme(cx).clone();
        if self.run.starting {
            let title = self
                .run
                .start_definition
                .as_ref()
                .map(|(relay, _)| relay)
                .or(self.state.relay.as_ref())
                .map(|m| {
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
            let declared = self.run.start_definition.as_ref().and_then(|(relay, _)| {
                relay
                    .input_cards
                    .iter()
                    .find(|card| self.run.start_card.as_deref() == Some(card.id.as_str()))
            });
            let names: Vec<&str> = match declared {
                Some(card) if self.run.target.is_none() && !card.inputs.is_empty() => card
                    .inputs
                    .iter()
                    .map(|input| input.name.as_str())
                    .collect(),
                _ => self.run.fields.keys().map(String::as_str).collect(),
            };
            for name in names {
                let Some(field) = self.run.fields.get(name) else {
                    continue;
                };
                let input =
                    declared.and_then(|card| card.inputs.iter().find(|input| input.name == name));
                let required = input.is_some_and(|input| input.required)
                    || (name == "brief" && input.is_none());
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
                form = form.child(self.run.fields_scroll.field(name, label));
                if self.run.missing_input.as_deref() == Some(name)
                    && field.read(cx).text.trim().is_empty()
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
            let cwd = self.run.cwd.clone();
            form = form
                .child(kit::label(t, "Folder"))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(TAB_GAP))
                        .child(div().flex_1().min_w_0().child(self.run.cwd.clone()))
                        .child(
                            kit::button(t, "run-cwd-choose", "Choose…", Kind::Quiet)
                                .debug_selector(|| "run-cwd-choose".into())
                                .on_click(cx.listener(move |p, _, window, cx| {
                                    let cwd = cwd.clone();
                                    ahjo_app_kit::widgets::path_picker::pick_folder(
                                        p.host.clone(),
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
            let more = self.run.start_more
                || self.run.keep_sessions
                || !self.run.repository.read(cx).text.trim().is_empty()
                || !self.run.issue.read(cx).text.trim().is_empty()
                || !self.run.paths.read(cx).text.trim().is_empty();
            if !more {
                form = form.child(
                    div().flex().pt(px(TAB_GAP)).child(
                        kit::button(t, "run-start-more", "More…", Kind::Quiet)
                            .debug_selector(|| "run-start-more".into())
                            .on_click(cx.listener(|p, _, _, cx| {
                                p.run.start_more = true;
                                cx.notify();
                            })),
                    ),
                );
            } else {
                if self.repositories.as_ref().is_some_and(|r| !r.is_empty())
                    || !self.run.repository.read(cx).text.trim().is_empty()
                {
                    form = form
                        .child(kit::label(t, "Repository"))
                        .child(self.repository_picker(
                            t,
                            &self.run.repository,
                            "run-repository",
                            cx,
                        ));
                }
                // A base names where a repository's branch starts; without
                // one it means nothing.
                if !self.run.repository.read(cx).text.trim().is_empty() {
                    form = form
                        .child(kit::label(t, "Base"))
                        .child(div().child(self.run.base.clone()));
                }
                form = form
                    .child(kit::label(t, "Issue"))
                    .child(div().child(self.run.issue.clone()))
                    .child(kit::label(t, "Context paths"))
                    .child(
                        div()
                            .debug_selector(|| "run-context-paths".into())
                            .child(self.run.paths.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(TAB_GAP))
                            .child(
                                kit::toggle(t, "run-keep-sessions", self.run.keep_sessions)
                                    .debug_selector(|| "run-keep-sessions".into())
                                    .on_click(cx.listener(|p, _, _, cx| {
                                        if !p.run.busy && p.run.uncertain.is_none() {
                                            p.run.keep_sessions = !p.run.keep_sessions;
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(kit::label(t, "Keep seat sessions after the run")),
                    );
            }
            if self.run.uncertain.is_some() && !self.run.busy {
                form = form.child("Retry sends the same start request and its original values.");
            }
            form = form.when_some(self.run.error.clone(), |d, e| {
                let message = self
                    .run
                    .start_definition
                    .as_ref()
                    .map(|(relay, _)| crate::store::validation::readable_message(relay, &e))
                    .unwrap_or(e);
                d.child(
                    div()
                        .text_color(t.error)
                        .child(ahjo_app_kit::widgets::select::label("start-error", message)),
                )
            });
            for (i, finding) in self.run.findings.iter().enumerate() {
                let selector = format!("run-finding-{i}-{finding}");
                let display = self
                    .run
                    .start_definition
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
            if !self.run.busy && self.run.uncertain.is_none() {
                actions = actions.child(
                    kit::button(t, "run-cancel", "Cancel", Kind::Quiet)
                        .debug_selector(|| "run-cancel".into())
                        .on_click(cx.listener(|page, _, _, cx| {
                            if let Some(id) = page.run.start_popup {
                                page.host.close_popup(id, cx);
                            }
                        })),
                );
            }
            actions = actions.child(
                kit::button(t, "run-start", "Start", Kind::Primary)
                    .debug_selector(|| "run-start".into())
                    .on_click(cx.listener(|p, _, window, cx| p.start_run(window, cx))),
            );
            let dialog = self
                .run
                .fields_scroll
                .form("start-fields", form, actions)
                .debug_selector(|| "start-dialog".into())
                .w(px(size::NOTICE))
                .max_h(px(START_FORM_MAX));
            return Some(dialog.into_any_element());
        }
        None
    }
    /// Stop's confirmation, in its popup.
    fn stop_form(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = &theme(cx).clone();
        let run = self.selected_run()?;
        if run.r#final {
            return None;
        }
        let relay = self.run.frozen.as_ref().or(self.state.relay.as_ref());
        let mut body = div()
            .id("stop-run")
            .debug_selector(|| "stop-run".into())
            .w(px(size::NOTICE))
            .p(px(PAD))
            .flex()
            .flex_col()
            .gap(px(PAD))
            .child(format!(
                "Stop {}?",
                relay
                    .map(|m| m.title.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(&run.relay_slug)
            ));
        for point in run_state::points(run) {
            if point.kind == run_state::PointKind::Running && !point.card.is_empty() {
                let title = relay
                    .map(|relay| relay.card_name(&point.card))
                    .unwrap_or(&point.card);
                body = body.child(format!("The run stops working on {title}."));
            }
        }
        for gate in &run.waiting_gates {
            let title = relay
                .map(|relay| relay.card_name(&gate.gate_id))
                .unwrap_or(&gate.gate_id);
            body = body.child(format!("{title} stops waiting for you."));
        }
        body = body
            .child(
                "The run ends as canceled and cannot be resumed. Its workspace and outputs stay.",
            )
            .child("Why (optional)")
            .child(
                div()
                    .debug_selector(|| "stop-reason".into())
                    .child(self.run.stop_reason.clone()),
            )
            .child(
                kit::button(t, "stop-keep", "Keep running", Kind::Plain)
                    .debug_selector(|| "stop-keep".into())
                    .on_click(cx.listener(|page, _, _, cx| page.end_stop(cx))),
            )
            .child(
                kit::button(t, "stop-confirm", "Stop run", Kind::Primary)
                    .debug_selector(|| "stop-confirm".into())
                    .on_click(cx.listener(|page, _, _, cx| {
                        let reason = page.run.stop_reason.read(cx).text.trim().to_owned();
                        page.end_stop(cx);
                        page.run_command(
                            |run| RunAbort {
                                run,
                                reason: Some(reason),
                                actor: Some("user".into()),
                            },
                            cx,
                        );
                    })),
            );
        Some(body.into_any_element())
    }
    pub(super) fn open_beside(&mut self, node: &str, path: &str, cx: &mut Context<Self>) {
        if let Err(error) = self.host.ask(
            Ask::OpenPath {
                node: NodeId(node.to_owned()),
                path: path.to_owned(),
                beside: true,
            },
            cx,
        ) {
            self.run.error = Some(error.message);
            cx.notify();
        }
    }
}
/// A status phrase as a sentence.
pub(super) fn sentence(phrase: &str) -> String {
    let mut chars = phrase.chars();
    match chars.next() {
        Some(first) => {
            let text = first.to_uppercase().chain(chars).collect::<String>();
            if text.ends_with(['.', '!', '?']) {
                text
            } else {
                text + "."
            }
        }
        None => String::new(),
    }
}
pub(super) fn segment(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

pub(super) fn target_words(targets: &[flow::Target]) -> String {
    targets
        .iter()
        .map(|target| match target {
            flow::Target::Step {
                card_id,
                number,
                title,
                back,
            } => format!(
                "{}{}{}",
                number.map(|n| format!("{n}. ")).unwrap_or_default(),
                if title.is_empty() { card_id } else { title },
                if *back { " ↩" } else { "" }
            ),
            flow::Target::End {
                card_id,
                title,
                outcome,
            } => format!(
                "{} ({})",
                if title.is_empty() { card_id } else { title },
                outcome
            ),
            flow::Target::Nowhere => "not connected".into(),
        })
        .collect::<Vec<_>>()
        .join(", ")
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
