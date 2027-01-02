//! Run controls and views; the channel projection remains in the store.
use super::*;
use crate::store::run_state;

use ahjo_app_kit::ask::Ask;
use ahjo_app_kit::frame::Status;
use ahjo_relays_contract::{
    Relay, RunAttempts, RunProjection,
    run_commands::{RunAbort, RunShow},
};
use gpui::{AnyElement, FocusHandle, Focusable};
use std::collections::BTreeMap;

/// What a run is asked to do: as it is under way, and once it is done.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Doing(pub(super) &'static str, &'static str);
pub(super) const STOP: Doing = Doing("Stopping…", "stopped");
pub(super) const RESUME: Doing = Doing("Resuming…", "resumed");
pub(super) const LAND: Doing = Doing("Landing…", "landed");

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
    pub(super) attempts_at: Option<usize>,
    pub(super) pending_attempt: Option<(String, bool, Option<i64>)>,
    pub(super) evidence: crate::store::evidence::Store,
}
impl RunUi {
    pub fn new(cx: &mut Context<RelaysPage>) -> Self {
        Self {
            selected: None,
            inspect: None,
            seats: Default::default(),
            columns: Default::default(),
            conversations: Default::default(),
            reveal_step: None,
            frozen: None,
            stop_popup: None,
            stop_reason: cx.new(|cx| TextField::new(cx, "Why (optional)")),
            ticking: false,
            graph: false,
            head_fold: Default::default(),
            track_width: Default::default(),
            all_written: false,
            expanded_inputs: Default::default(),
            whole_reason: None,
            error: None,
            attempts: None,
            board_attempts: BTreeMap::new(),
            attempt_window: None,
            attempts_from: None,
            attempts_focus: cx.focus_handle(),
            grid: Default::default(),
            large_focus: cx.focus_handle(),
            attempts_at: None,
            pending_attempt: None,
            evidence: Default::default(),
        }
    }
}
impl RelaysPage {
    /// The run shown is let go: its popups (Stop's confirmation,
    /// the attempts) close with it, since each holds the
    /// press and the keyboard until it does, and what it drew is gone.
    pub(super) fn reset_run(&mut self, cx: &mut Context<Self>) {
        self.end_stop(cx);
        self.end_attempts(cx);
        self.run = RunUi::new(cx);
        self.inspect_when_read = None;
    }
    pub(super) fn reveal_run(&mut self, id: String, part: Option<String>, cx: &mut Context<Self>) {
        self.show_run(id, cx);
        self.run.reveal_step = part;
        cx.notify();
    }
    pub(super) fn is_showing_run(&self) -> bool {
        self.run.selected.is_some()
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
        let Some((node, _)) = self.state.selected.clone() else {
            return;
        };
        self.canvas.invalidate_fit();
        self.run.selected = Some(run.clone());
        self.run.reveal_step = None;
        self.end_stop(cx);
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
        self.sync_run(cx);
        cx.notify();
    }
    /// Reads what the page shows of the run's record again where the run has
    /// moved on since.
    pub(super) fn sync_run(&mut self, cx: &mut Context<Self>) {
        let (Some((node, _)), Some(run_id), Some(run)) = (
            self.state.selected.clone(),
            self.run.selected.clone(),
            self.selected_run().cloned(),
        ) else {
            return;
        };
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
    }
    /// Stop pressed: its confirmation beside it, the keyboard in its
    /// reason.
    pub(super) fn open_stop(&mut self, at: Spot, cx: &mut Context<Self>) {
        if self.run_doing().is_some() {
            return;
        }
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
    /// What the run shown is asked to do, until its node has answered.
    pub(super) fn run_doing(&self) -> Option<Doing> {
        let (node, _) = self.state.selected.clone()?;
        let run = self.run.selected.clone()?;
        self.runs_doing.get(&(node, run)).copied()
    }
    pub(super) fn run_command<C: ahjo_core::TypedCommand>(
        &mut self,
        doing: Doing,
        command: impl FnOnce(String) -> C,
        cx: &mut Context<Self>,
    ) {
        let (Some((node, _)), Some(run)) = (self.state.selected.clone(), self.run.selected.clone())
        else {
            return;
        };
        if self.run_doing().is_some() {
            return;
        }
        let title = (self.run.frozen.as_ref().map(|relay| relay.title.clone()))
            .or_else(|| Some(self.selected_run()?.relay_slug.clone()))
            .unwrap_or_else(|| run.clone());
        let of = (node.clone(), run.clone());
        self.runs_doing.insert(of.clone(), doing);
        let node = NodeId(node);
        self.run.error = None;
        let asked = self.host.change(node.clone(), command(run), cx);
        cx.spawn(async move |this, cx| {
            let result = asked.await;
            let _ = this.update(cx, |page, cx| {
                page.runs_doing.remove(&of);
                let at = page.state.selected.as_ref().map(|(node, _)| node);
                let is_shown = page.host.shown_page(cx) == Some(Self::ID)
                    && at == Some(&of.0)
                    && page.run.selected.as_ref() == Some(&of.1);
                let failed = format!("The run of “{title}” was not {}", doing.1);
                match result {
                    Ok(_) if is_shown => {}
                    Ok(_) => {
                        let done = format!("The run of “{title}” was {}", doing.1);
                        page.host.toast(&done, cx)
                    }
                    // What only the link failed is no longer so once the
                    // node is back, which the status line sees to.
                    Err(why) if is_shown && !why.is_unreached() => {
                        page.run.error = Some(why.said(&failed))
                    }
                    Err(why) => {
                        let status = Status::not_confirmed(&failed, &why, &node);
                        page.host.report(status, cx)
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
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
                            STOP,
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
