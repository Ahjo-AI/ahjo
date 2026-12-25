//! Run controls and views; the channel projection remains in the store.
use super::*;
use crate::store::run_state;

use super::start_form::{StartAsk, StartAt, StartEvent, StartForm, StartFrom};
use ahjo_app_kit::ask::Ask;
use ahjo_relays_contract::{
    Relay, RunAttempts, RunProjection,
    run_commands::{RunAbort, RunApprove, RunPick, RunReject, RunShow},
};
use gpui::{AnyElement, FocusHandle, Focusable, Subscription};
use std::collections::BTreeMap;
use std::rc::Rc;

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
    /// The start form stands in for a run.
    pub(super) starting: bool,
    /// What the start form is opened from; none (an ask from another
    /// page) opens it beside the relay's Start.
    pub(super) start_at: Option<Spot>,
    /// The relay's Start, which a start asked for elsewhere opens beside.
    pub(super) start_button: popup::Opener,
    /// The start form, for the open relay.
    pub(super) start: Entity<StartForm>,
    _start_events: Subscription,
    /// A run command is sent and not yet answered.
    pub(super) busy: bool,
    /// Stop's confirmation, beside Stop, while it is open.
    pub(super) stop_popup: Option<PopupId>,
    pub(super) stop_reason: Entity<TextField>,
    /// A one-second redraw is pending so a shown running run's clock moves.
    pub(super) ticking: bool,
    /// The run shows as its graph, each card in its step's state, instead
    /// of the steps table.
    pub(super) graph: bool,
    /// The run's head as last drawn, for what goes into its menu.
    pub(super) head_fold: ahjo_app_kit::widgets::pane::Fold<super::run_view::RunAct>,
    /// How wide the timeline's track was last drawn, for how many times
    /// it has room to write.
    pub(super) track_width: std::rc::Rc<std::cell::Cell<f32>>,
    /// Every file the run left in its folder shows, not the first few.
    pub(super) all_written: bool,
    pub(super) expanded_inputs: std::collections::BTreeSet<usize>,
    /// The problem (by its event's seq) whose reason shows every path it names.
    pub(super) whole_reason: Option<u64>,
    pub(super) reasons: BTreeMap<String, Entity<TextField>>,
    pub(super) error: Option<String>,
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
    pub fn new(host: Host, cx: &mut Context<RelaysPage>) -> Self {
        let start = cx.new(|cx| StartForm::new(host, cx));
        let start_events = cx.subscribe(&start, |page, _, event, cx| page.start_event(event, cx));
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
            start,
            _start_events: start_events,
            busy: false,
            stop_popup: None,
            stop_reason: cx.new(|cx| TextField::new(cx, "Why (optional)")),
            ticking: false,
            graph: false,
            head_fold: Default::default(),
            track_width: Default::default(),
            all_written: false,
            expanded_inputs: Default::default(),
            whole_reason: None,
            reasons: BTreeMap::new(),
            error: None,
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
        if let Some(reason) = self.run.start.read(cx).unsaved(cx) {
            return Some(reason);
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
        self.run = RunUi::new(self.host.clone(), cx);
        self.inspect_when_read = None;
    }
    pub(super) fn reveal_run(&mut self, id: String, part: Option<String>, cx: &mut Context<Self>) {
        self.show_run(id, cx);
        self.run.reveal_step = part;
        cx.notify();
    }
    pub(super) fn start_uncertain(&self, cx: &gpui::App) -> bool {
        self.run.start.read(cx).uncertain()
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
            let words = "Save or send the current run draft before opening another run.";
            // Said where it is seen: in the start form while it is open.
            if self.run.starting {
                self.run
                    .start
                    .update(cx, |form, cx| form.say(words.into(), cx));
            } else {
                self.run.error = Some(words.into());
            }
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
        self.run.expanded_inputs.clear();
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
            // A finished run's cost is told from them too.
            None => self.run.graph || (run.r#final && !self.prices.is_empty()),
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
        let card = id.to_owned();
        if self.leaves_first(move |p, cx| p.prepare_card_run(&card, cx)) {
            return;
        }
        // Not while the relay as saved a moment ago is still being checked.
        if !self.relay_input_runnable(id) && !self.canvas_findings().is_empty() {
            // What it lacks, listed under the board and marked on it.
            self.run_tried = true;
            self.todo_open = true;
        }
        if self.unsaved(cx).is_some() {
            self.state.error = Some("Save or discard the current draft first.".into());
            cx.notify();
            return;
        }
        if !self
            .state
            .relay
            .as_ref()
            .is_some_and(|m| m.input_cards.iter().any(|c| c.id == id))
        {
            return;
        }
        self.open_start_form(StartFrom::Input(id.to_owned()), cx);
    }
    /// The page's start form, for the open relay starting `from`, beside
    /// what was pressed or the relay's Start as next drawn.
    fn open_start_form(&mut self, from: StartFrom, cx: &mut Context<Self>) {
        let (Some((node, slug)), Some((relay, etag))) = (
            self.state.selected.clone(),
            self.state.relay.clone().zip(self.state.relay_etag.clone()),
        ) else {
            return;
        };
        let runs = self
            .state
            .nodes
            .get(&node)
            .map(|feed| feed.runs.values().cloned().collect())
            .unwrap_or_default();
        let page = cx.entity().downgrade();
        let ask = StartAsk {
            node,
            slug,
            relay,
            etag,
            from,
            runs,
            repositories: self.repositories.clone(),
            rev_now: Rc::new(move |cx| {
                page.upgrade()
                    .and_then(|page| page.read(cx).state.relay.as_ref().map(|relay| relay.rev))
            }),
        };
        let at = match self.run.start_at.take() {
            Some(spot) => StartAt::Spot(spot),
            None => StartAt::Opener(self.run.start_button.clone()),
        };
        self.run.selected = None;
        self.run.error = None;
        self.run.starting = true;
        self.run
            .start
            .update(cx, |form, cx| form.prepare(ask, at, cx));
        cx.notify();
    }
    /// What the start form says: a run started shows; a form closed
    /// leaves the relay shown.
    fn start_event(&mut self, event: &StartEvent, cx: &mut Context<Self>) {
        match event {
            StartEvent::Started { node, run } => {
                self.end_start(cx);
                if self.state.selected.as_ref().is_some_and(|(n, _)| n == node) {
                    self.show_run(run.clone(), cx);
                }
            }
            StartEvent::Closed => {
                self.run.starting = false;
                self.run.error = None;
                cx.notify();
            }
        }
    }
    /// The start form offers what the node's runs hold now.
    pub(super) fn sync_start_runs(&mut self, node: &str, cx: &mut Context<Self>) {
        if !self.run.starting || self.run.start.read(cx).node() != node {
            return;
        }
        let runs = self
            .state
            .nodes
            .get(node)
            .map(|feed| feed.runs.values().cloned().collect())
            .unwrap_or_default();
        self.run
            .start
            .update(cx, |form, cx| form.set_runs(runs, cx));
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
        let first = self
            .state
            .relay
            .as_ref()
            .and_then(|m| m.input_cards.first())
            .and_then(|card| card.inputs.first())
            .map(|input| input.name.clone())
            .unwrap_or_else(|| "brief".into());
        let values = [(first, value.to_owned())];
        self.run
            .start
            .update(cx, |form, cx| form.fill(&values, folder, cx));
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
        self.run
            .start
            .update(cx, |form, cx| form.fill(inputs, "", cx));
    }
    pub(super) fn prepare_step_run(&mut self, id: String, cx: &mut Context<Self>) {
        let step = id.clone();
        if self.leaves_first(move |p, cx| p.prepare_step_run(step, cx)) {
            return;
        }
        if self.start_uncertain(cx) {
            return;
        }
        if self.unsaved(cx).is_some() {
            self.state.error = Some("Save or discard the current draft first.".into());
            cx.notify();
            return;
        }
        if self.state.relay.is_none() || self.state.relay_etag.is_none() {
            return;
        }
        self.editor = None;
        self.open_start_form(StartFrom::Step(id), cx);
    }
    /// The start form is done with: it closes, keeping nothing open.
    pub(super) fn end_start(&mut self, cx: &mut Context<Self>) {
        self.run.starting = false;
        self.run.start.update(cx, |form, cx| form.close(cx));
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
            .child("The run ends as stopped and cannot be resumed. Its workspace and outputs stay.")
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
