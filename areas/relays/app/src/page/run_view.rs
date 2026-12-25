//! A run on the page skeleton, as the user reads it on coming back:
//! where it stands in one line, what it produced, then each step with who
//! does it, its seat and its brief.
use super::run::sentence;
use super::*;
use crate::store::{run_state, words};
use ahjo_app_kit::menu::MenuRow;
use ahjo_app_kit::popup::{self, OpensPopupOnClick};
use ahjo_app_kit::theme::Theme;
use ahjo_app_kit::widgets::pane::{self, Col};
use ahjo_app_kit::{Host, ask::Ask};
use ahjo_relays_contract::{Relay, RunOutput, RunProjection};
use ahjo_relays_contract::{
    ResumeMode,
    run_commands::{RunLand, RunResume},
};
use gpui::{AnyElement, SharedString, rgb};

const STATE_W: f32 = 72.;
const STEP_ACTS_W: f32 = 150.;
/// Characters of a file's path shown beside its name.
const PATH_CHARS: usize = 48;
/// How many of the files a run left in its folder show before Show all.
const WRITTEN_SHOWN: usize = 6;
/// The least of a run's name and number its head keeps while it still has
/// actions to fold.
const RUN_NAME_LEAST: f32 = 200.;

/// The actions of a run's head that go into its "…" menu when it is narrow.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RunAct {
    Send,
    /// The run on its relay's canvas, or back to the table of its steps.
    Graph,
    /// Start another relay from what this run made.
    Next,
    Again,
    Land,
}

impl RunAct {
    fn id(self) -> &'static str {
        match self {
            RunAct::Send => "run-send",
            RunAct::Graph => "run-graph",
            RunAct::Next => "run-next",
            RunAct::Again => "run-again",
            RunAct::Land => "run-land",
        }
    }

    fn label(self, graph: bool) -> &'static str {
        match self {
            RunAct::Send => "Send to session",
            RunAct::Graph if graph => "Steps",
            RunAct::Graph => "Graph",
            RunAct::Next => "Start next",
            RunAct::Again => "Run again",
            RunAct::Land => "Land",
        }
    }

    fn tip(self, graph: bool) -> &'static str {
        match self {
            RunAct::Send => "Send it to a session",
            RunAct::Graph if graph => "The run as a table of its steps",
            RunAct::Graph => "The run on its relay's canvas, each card in its step's state",
            RunAct::Next => "Start another relay from what this run made",
            RunAct::Again => "Start this relay again with the same inputs",
            RunAct::Land => "Merge the run's branch into its repository",
        }
    }
}

/// The steps of a run: the step, who does it, how it stands, its controls.
/// The step and who share what is left, so a narrow detail keeps both.
const STEPS: [Col; 4] = [
    Col::fill("Step"),
    Col::fill("Who"),
    Col::fixed("State", STATE_W),
    Col::fixed("", STEP_ACTS_W),
];

/// The Desk asks a run posted, each opening on its desk: where the run's
/// result is read and answered. `at` tells the page's from the panel's.
pub(super) fn desk_asks(t: &Theme, at: &'static str, run: &RunProjection) -> Vec<Div> {
    run.desk_asks
        .iter()
        .map(|ask| {
            let selector = format!("{at}-desk-ask-{}", ask.id);
            let url = ask.url.clone();
            div().flex().child(
                kit::link(
                    t,
                    SharedString::from(selector.clone()),
                    format!("Desk ask {} ↗", ask.id),
                    t.accent,
                )
                .debug_selector(move || selector.clone())
                .tooltip(kit::tip("Open it on Desk"))
                .on_click(move |_, _, cx| cx.open_url(&url)),
            )
        })
        .collect()
}

impl RelaysPage {
    /// The device and environment of `node`, as a reference names them.
    pub(super) fn node_name(&self, node: &str, cx: &gpui::App) -> String {
        self.host
            .nodes(cx)
            .into_iter()
            .find(|n| n.id.as_str() == node)
            .map(|n| format!("{} ({})", n.device, n.environment))
            .unwrap_or_else(|| node.to_owned())
    }

    /// The run shown, as the detail's head and body; `None` while no run is
    /// chosen or the start form stands in for one.
    pub(super) fn run_detail(&mut self, t: &Theme, cx: &mut Context<Self>) -> Option<(Div, Div)> {
        if self.run.starting {
            return None;
        }
        self.run.selected.as_ref()?;
        let Some(run) = self.selected_run().cloned() else {
            return Some((
                pane::head(t),
                pane::empty(t, "Reading the run…", None).p_0(),
            ));
        };
        if !run.r#final && !self.run.ticking {
            // Only a drawn running run asks for the next second; a hidden
            // page or a finished run draws no more and so stops asking.
            self.run.ticking = true;
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(1))
                    .await;
                let _ = this.update(cx, |page, cx| {
                    page.run.ticking = false;
                    cx.notify();
                });
            })
            .detach();
        }
        let relay = self.run.frozen.clone().or_else(|| self.state.relay.clone());
        let node = self
            .state
            .selected
            .as_ref()
            .map(|(n, _)| n.clone())
            .unwrap_or_default();
        let node_name = self.node_name(&node, cx);
        let name_of = |id: &str| -> String {
            relay
                .as_ref()
                .map(|m| m.card_name(id).to_owned())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| id.to_owned())
        };
        let head = self.run_head(t, &run, relay.as_ref(), &node, cx);
        let shown = format!("run-detail-{}", run.run_id);
        let mut body = div()
            .debug_selector(move || shown.clone())
            .flex()
            .flex_col()
            .gap(px(size::SECTION_GAP));
        // A finished run opens on its timeline, under the sentence.
        let timeline = match (&self.run.evidence.timeline, &relay) {
            _ if !run.r#final => None,
            (Some((timeline, scale)), Some(relay)) => {
                let (timeline, scale) = (timeline.clone(), scale.clone());
                Some(self.run_timeline(t, &timeline, scale.as_ref(), relay, cx))
            }
            // The rest of the run shows; the timeline says why it does not.
            _ => self.run.evidence.timeline_error.as_ref().map(|error| {
                div()
                    .debug_selector(|| "run-timeline-error".into())
                    .text_color(t.error)
                    .child(ahjo_app_kit::widgets::select::label(
                        "timeline-error",
                        format!("The run's timeline could not be read: {error}"),
                    ))
            }),
        };
        body = body.child(self.run_standing(t, &run, &name_of, timeline));
        if let Some(error) = &self.run.error {
            body = body.child(
                div()
                    .debug_selector(|| "run-error".into())
                    .text_color(t.error)
                    .child(ahjo_app_kit::widgets::select::label(
                        "run-error",
                        error.clone(),
                    )),
            );
        }
        if self.run.frozen.is_none() && self.run.error.is_some() {
            body = body.child(
                div().flex().child(
                    pane::act(t, "retry-run-definition", "Try again")
                        .debug_selector(|| "retry-run-definition".into())
                        .on_click(cx.listener(|page, _, _, cx| {
                            if let Some(run) = page.run.selected.clone() {
                                page.retry_unread(cx);
                                page.show_run(run, cx);
                            }
                        })),
                ),
            );
        }
        if run.resume_allowed {
            // Why it stopped, from its block or else from what its step
            // reported.
            let reason = self
                .last_reason(&run, &name_of)
                .map(|(reason, _)| reason)
                .unwrap_or_default();
            body = body.child(self.resume_choices(t, &run, &reason, cx));
        }
        body = body.children(self.run_gates(t, &run, relay.as_ref(), &node_name, cx));
        body = body.children(self.run_result(t, &run, &node, &node_name, &name_of, cx));
        body = body.child(self.run_inputs(t, &run, &node, cx));
        if let Some(relay) = &relay {
            body = body.child(self.run_steps(t, &run, relay, &node, cx));
        }
        if let Some(error) = &self.run.evidence.error {
            body = body.child(pane::meta(
                t,
                format!("Could not read what the run left behind: {error}"),
                Some(t.error),
            ));
        }
        Some((head, body))
    }

    fn run_head(
        &self,
        t: &Theme,
        run: &RunProjection,
        relay: Option<&Relay>,
        node: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let title = relay
            .map(|m| m.title.trim())
            .filter(|title| !title.is_empty())
            .unwrap_or(&run.relay_slug)
            .to_owned();
        let number = crate::store::navigator::groups(&self.state)
            .into_iter()
            .flat_map(|group| group.runs)
            .find(|row| row.run.run_id == run.run_id)
            .map(|row| row.number);
        let name = title.clone();
        let board = (node.to_owned(), run.relay_slug.clone());
        let mut acts = vec![RunAct::Send, RunAct::Graph];
        if run.r#final {
            if primary_output(run).is_some() {
                acts.push(RunAct::Next);
            }
            if self.state.relay.is_some()
                && self.state.selected.as_ref().map(|(_, slug)| slug) == Some(&run.relay_slug)
            {
                acts.push(RunAct::Again);
            }
            if !run.repository.is_empty() {
                acts.push(RunAct::Land);
            }
        }
        let graph = self.run.graph;
        let shown = acts
            .iter()
            .map(|&act| {
                let id = act.id();
                let shown = pane::act(t, id, act.label(graph))
                    .debug_selector(move || id.into())
                    .tooltip(kit::tip(act.tip(graph)));
                let shown = match act {
                    RunAct::Next => shown.on_popup_click(
                        self.host
                            .menu_from(cx.entity().downgrade(), |page, _, cx| page.next_rows(cx)),
                    ),
                    _ => shown.on_popup_click(popup::to_page(
                        cx.entity().downgrade(),
                        move |page, spot, _, cx| page.run_act(act, spot, cx),
                    )),
                };
                (act, shown)
            })
            .collect();
        let fold = self.run.head_fold.clone();
        pane::head(t)
            .child(
                pane::act(t, "edit-board", "Board")
                    .debug_selector(|| "edit-board".into())
                    .on_click(cx.listener(move |p, _, _, cx| {
                        p.choose_relay(board.0.clone(), board.1.clone(), cx)
                    })),
            )
            .child(
                div()
                    .debug_selector(move || format!("run-relay-{title}"))
                    .flex_1()
                    .flex_basis(px(RUN_NAME_LEAST))
                    .min_w_0()
                    .flex()
                    .child(pane::title(t, name).flex_initial())
                    // A long name is cut before its run's number is.
                    .children(number.map(|n| {
                        pane::title(t, format!(" · run {n}"))
                            .flex_none()
                            .debug_selector(move || format!("run-number-{n}"))
                    })),
            )
            .child(pane::folding(&fold, shown))
            // Stop stays where it is whatever the head folds.
            .when(!run.r#final, |head| {
                head.child(
                    pane::act(t, "run-abort", "Stop")
                        .debug_selector(|| "run-abort".into())
                        .tooltip(kit::tip("Stop the run; its seats close"))
                        .on_popup_click(popup::to_page(
                            cx.entity().downgrade(),
                            |page, spot, _, cx| page.open_stop(spot, cx),
                        )),
                )
            })
            .child(
                pane::act(t, "run-more", "…")
                    .debug_selector(|| "run-more".into())
                    .tooltip(kit::tip("What can be done with this run"))
                    .on_popup_click(self.host.menu_from(
                        cx.entity().downgrade(),
                        move |page, spot, cx| {
                            let me = cx.entity().downgrade();
                            let next = page.next_rows(cx);
                            let row = |act: RunAct| {
                                if act == RunAct::Next {
                                    return MenuRow::sub(act.label(graph), None, next.clone());
                                }
                                let (me, spot) = (me.clone(), spot.clone());
                                MenuRow::new(act.label(graph), move |_, cx| {
                                    let _ = me
                                        .update(cx, |page, cx| page.run_act(act, spot.clone(), cx));
                                })
                            };
                            let folded = fold.menu(row, vec![]);
                            // Everything fits: the menu has it all.
                            if folded.is_empty() {
                                acts.iter().copied().map(row).collect()
                            } else {
                                folded
                            }
                        },
                    )),
            )
    }

    /// What an action of the run's head does, pressed there or in its menu;
    /// what it opens stands at `spot`. Start next is a menu of its own.
    fn run_act(&mut self, act: RunAct, spot: ahjo_app_kit::popup::Spot, cx: &mut Context<Self>) {
        let Some(run) = self.selected_run().cloned() else {
            return;
        };
        match act {
            RunAct::Send => {
                let node = self.state.selected.as_ref().map(|(n, _)| n.clone());
                let node_name = self.node_name(&node.unwrap_or_default(), cx);
                pane::ask_send(&self.host, words::run_reference(&run, &node_name), cx);
            }
            RunAct::Graph => {
                self.run.graph = !self.run.graph;
                self.show_graph(cx);
                cx.notify();
            }
            RunAct::Next => {}
            RunAct::Again => {
                let inputs: Vec<(String, String)> = run
                    .inputs
                    .iter()
                    .map(|value| (value.name.clone(), value.value.clone()))
                    .collect();
                self.run.start_at = Some(spot);
                self.run_again(&run.input_card_id, &inputs, cx);
            }
            RunAct::Land => self.run_command(|run| RunLand { run, force: false }, cx),
        }
    }

    /// The relays the run shown can hand what it made to.
    fn next_rows(&self, cx: &mut Context<Self>) -> Vec<MenuRow> {
        let (Some((node, _)), Some(run)) = (&self.state.selected, self.selected_run()) else {
            return Vec::new();
        };
        let Some(value) = primary_output(run) else {
            return Vec::new();
        };
        self.next_menu(node, &value, &run.cwd, cx)
    }

    /// The relays this node can start, each taking `value` as its first
    /// input and `folder` as where it works.
    fn next_menu(
        &self,
        node: &str,
        value: &str,
        folder: &str,
        cx: &mut Context<Self>,
    ) -> Vec<MenuRow> {
        let page = cx.entity().downgrade();
        crate::store::navigator::groups(&self.state)
            .into_iter()
            .filter(|group| group.node == node && group.steps > 0)
            .map(|group| {
                let (page, node, slug) = (page.clone(), group.node.clone(), group.slug.clone());
                let (value, folder) = (value.to_owned(), folder.to_owned());
                MenuRow::new(group.title, move |_, cx| {
                    let _ = page.update(cx, |p, cx| {
                        p.use_output(
                            node.clone(),
                            slug.clone(),
                            value.clone(),
                            folder.clone(),
                            cx,
                        )
                    });
                })
            })
            .collect()
    }

    /// Where the run stands and where it spent its time.
    fn run_standing(
        &self,
        t: &Theme,
        run: &RunProjection,
        name_of: &dyn Fn(&str) -> String,
        timeline: Option<Div>,
    ) -> Div {
        let now = time::OffsetDateTime::now_utc();
        let (words, colour) = standing(self, t, run, name_of, now);
        let selector = format!("run-finished-{}", run.status);
        let mut out = div().flex().flex_col().child(
            div()
                .debug_selector(move || selector.clone())
                .pb(px(size::HEAD_GAP))
                .text_color(colour)
                .children(run_state::points(run).iter().filter_map(|point| {
                    let phrase = run_state::phrase(point, &name_of(&point.card));
                    (!phrase.is_empty())
                        .then(|| div().debug_selector(move || format!("run-sentence-{phrase}")))
                }))
                .child(words),
        );
        if let Some(note) = run_state::points(run)
            .iter()
            .find(|p| p.kind == run_state::PointKind::Running)
            .and_then(|p| run_state::seat_note(&run.events, &p.card))
        {
            out = out.child(
                div()
                    .pb(px(size::HEAD_GAP))
                    .text_color(rgb(t.ansi[3]))
                    .child(sentence(&note)),
            );
        }
        // Where a run that did not finish well spent its time; a done
        // run says it in its one line.
        if run.r#final
            && run.status != "succeeded"
            && let Some(went) = self
                .run
                .evidence
                .timeline
                .as_ref()
                .map(|(timeline, _)| crate::store::timeline::time_went(timeline, name_of))
                .filter(|went| !went.is_empty())
        {
            out = out.child(
                div()
                    .pb(px(size::HEAD_GAP))
                    .text_color(t.text2)
                    .child(sentence(&went)),
            );
        }
        // Only with prices kept: until then no cost is missed.
        if !self.prices.is_empty()
            && let Some(cost) = self
                .run
                .attempts
                .as_ref()
                .and_then(|attempts| self.prices.run(attempts).words())
        {
            let selector = format!("run-cost-{cost}");
            out = out.child(
                div()
                    .debug_selector(move || selector.clone())
                    .pb(px(size::HEAD_GAP))
                    .text_color(t.text2)
                    .child(sentence(&format!("cost: {cost}"))),
            );
        }
        if let Some(timeline) = timeline {
            out = out.child(
                div()
                    .pt(px(size::HEAD_GAP))
                    .pb(px(size::SECTION_GAP))
                    .child(timeline),
            );
        }
        out
    }

    fn run_inputs(
        &self,
        t: &Theme,
        run: &RunProjection,
        node: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut out = div().flex().flex_col();
        for (index, value) in run.inputs.iter().enumerate() {
            if !matches!(value.kind.as_str(), "file" | "folder") {
                const PREVIEW: usize = 120;
                let long = value.value.contains('\n') || value.value.chars().nth(PREVIEW).is_some();
                let expanded = self.run.expanded_inputs.contains(&index);
                let text = if long && !expanded {
                    let first = value.value.trim_start().lines().next().unwrap_or_default();
                    format!("{}…", first.chars().take(PREVIEW).collect::<String>())
                } else {
                    value.value.clone()
                };
                let mut field = div()
                    .flex()
                    .flex_col()
                    .child(ahjo_app_kit::widgets::select::words(text));
                if long {
                    let key = SharedString::from(format!("expand-input-{index}"));
                    field = field.child(div().flex().child(kit::fold(t, key, expanded).on_click(
                        cx.listener(move |page, _, _, cx| {
                            if !page.run.expanded_inputs.remove(&index) {
                                page.run.expanded_inputs.insert(index);
                            }
                            cx.notify();
                        }),
                    )));
                }
                out = out.child(pane::line(t, value.name.clone(), field));
                continue;
            }
            let (owner, open) = (node.to_owned(), value.value.clone());
            let name = value
                .value
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or(&value.value)
                .to_owned();
            out = out.child(pane::line(
                t,
                value.name.clone(),
                div()
                    .flex()
                    .gap(px(size::HEAD_GAP))
                    .min_w_0()
                    .child(
                        div()
                            .id(("run-input", index))
                            .flex_none()
                            .cursor_pointer()
                            .hover(|s| s.underline())
                            .tooltip(kit::tip("Open it beside the run"))
                            .child(name)
                            .on_click(
                                cx.listener(move |p, _, _, cx| p.open_beside(&owner, &open, cx)),
                            ),
                    )
                    .child(pane::cell(pane::middle(&value.value, PATH_CHARS)).text_color(t.dim)),
            ));
        }
        let (name, path) = if !run.repository.is_empty() {
            ("Repository", &run.repository)
        } else {
            ("Folder", &run.cwd)
        };
        if !path.is_empty() {
            let (owner, open) = (node.to_owned(), path.clone());
            out = out.child(pane::line(
                t,
                name,
                div()
                    .id("run-folder")
                    .debug_selector(|| "run-folder".into())
                    .cursor_pointer()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .hover(|s| s.underline())
                    .tooltip(kit::tip("Open in Files"))
                    .child(path.clone())
                    .on_click(cx.listener(move |p, _, _, cx| p.open_beside(&owner, &open, cx))),
            ));
        }
        if let Some(branch) = words::run_branch(run) {
            out = out.child(pane::line(
                t,
                "Branch",
                ahjo_app_kit::widgets::select::words(branch),
            ));
        }
        // Where a stopped step's work was kept, whole on a line of its own.
        for branch in run_state::kept_branches(&run.events) {
            out = out.child(pane::line(
                t,
                "Kept work",
                ahjo_app_kit::widgets::select::words(branch),
            ));
        }
        if !run.issue.is_empty() {
            out = out.child(pane::line(
                t,
                "Issue",
                ahjo_app_kit::widgets::select::words(words::issue_label(&run.issue)),
            ));
        }
        out
    }

    /// What a blocked run can do next; Resume is the usual one.
    /// The ways on from a block that fit its reason: a spent limit takes
    /// more allowance (or the best judged attempt); anything else resumes
    /// or starts the step again, and a judge that answered badly can take
    /// the fail route.
    fn resume_choices(
        &self,
        t: &Theme,
        run: &RunProjection,
        reported: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(size::HEAD_GAP));
        let reason = run
            .events
            .iter()
            .rev()
            // Since the run last went on, so an older block does not count.
            .take_while(|event| event.kind != "run_resumed")
            .filter(|event| event.kind == "run_blocked" || event.kind == "error")
            .find(|event| !event.detail.is_empty())
            .map_or(reported, |event| event.detail.as_str());
        for (i, (id, label, command)) in resume_offers(&run.resume_policy, &run.block_code, reason)
            .into_iter()
            .enumerate()
        {
            let control = if i == 0 {
                kit::button(t, id, label, Kind::Primary)
            } else {
                pane::act(t, id, label)
            };
            row = row.child(
                control
                    .debug_selector(move || id.into())
                    .on_click(cx.listener(move |p, _, _, cx| {
                        p.run_command(
                            |run| RunResume {
                                run,
                                ..command.clone()
                            },
                            cx,
                        )
                    })),
            );
        }
        row
    }

    /// What the run produced: the relay's outputs, then the files its
    /// agents wrote that no output names.
    fn run_result(
        &self,
        t: &Theme,
        run: &RunProjection,
        node: &str,
        node_name: &str,
        name_of: &dyn Fn(&str) -> String,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let written = self
            .run
            .evidence
            .evidence
            .as_ref()
            .map(|e| crate::store::evidence::written_outputs(e, &run.cwd, &run.outputs))
            .unwrap_or_default();
        if run.outputs.is_empty() && written.is_empty() && run.desk_asks.is_empty() {
            return None;
        }
        let mut section = pane::section(t, "Result")
            .debug_selector(|| "run-result".into())
            .children(desk_asks(t, "run", run));
        for output in &run.outputs {
            section = section.child(self.output(t, run, output, "", node, node_name, name_of, cx));
        }
        if written.is_empty() {
            return Some(section);
        }
        // What else the agents wrote: the first few, the
        // rest one click away, so the steps stay in reach (ahjo-k8fg.6).
        let files: u64 = written.iter().map(|(_, w)| w.files.max(1)).sum();
        let more = written.iter().any(|(_, w)| w.more);
        section = section.child(
            pane::meta(
                t,
                format!("Also written: {}", count(files, more, "file")),
                None,
            )
            .pt(px(size::HEAD_GAP))
            .debug_selector(|| "run-written".into()),
        );
        let shown = if self.run.all_written {
            written.len()
        } else {
            written.len().min(WRITTEN_SHOWN)
        };
        let mut list = div().flex().flex_col();
        for (output, file) in &written[..shown] {
            // A folded folder says what it holds, so nothing the run meant
            // to make hides in it.
            let note = if file.files > 0 {
                format!(
                    "{} · {} changed",
                    file.folded,
                    count(file.files, file.more, "file")
                )
            } else {
                String::new()
            };
            let note = match (file.copy.is_empty(), note.is_empty()) {
                (true, _) => note,
                (false, true) => "not landed".into(),
                (false, false) => format!("{note} · not landed"),
            };
            list = list.child(self.output(t, run, output, &note, node, node_name, name_of, cx));
        }
        section = section.child(if self.run.all_written {
            pane::scroll("run-written-all")
                .max_h(px(size::NOTICE))
                .child(list)
                .into_any_element()
        } else {
            list.into_any_element()
        });
        if written.len() > WRITTEN_SHOWN {
            let label = if self.run.all_written {
                "Show fewer".to_owned()
            } else {
                format!("Show all {}", written.len())
            };
            section = section.child(
                div().flex().child(
                    pane::act(t, "run-written-more", label)
                        .debug_selector(|| "run-written-more".into())
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.run.all_written = !page.run.all_written;
                            cx.notify();
                        })),
                ),
            );
        }
        Some(section)
    }

    /// One thing the run produced: a text reads in place; a file is a row
    /// that opens beside the run, with Send at its end.
    #[allow(clippy::too_many_arguments)]
    fn output(
        &self,
        t: &Theme,
        run: &RunProjection,
        output: &RunOutput,
        note: &str,
        node: &str,
        node_name: &str,
        name_of: &dyn Fn(&str) -> String,
        cx: &mut Context<Self>,
    ) -> Div {
        let reference = format!(
            "{}: {} from run {} (relay {}) on {}",
            output.name, output.value, run.run_id, run.relay_slug, node_name
        );
        let send = pane::send(
            t,
            SharedString::from(format!("send-output-{}", output.name)),
            &self.host,
            reference,
        );
        let from = if !note.is_empty() {
            note.to_owned()
        } else if output.card_id.is_empty() {
            String::new()
        } else {
            format!("from {}", name_of(&output.card_id))
        };
        if matches!(output.kind.as_str(), "file" | "folder") {
            let (owner, path) = (node.to_owned(), output.value.clone());
            let selector = format!("output-{}", output.name);
            let name = words::output_excerpt(output);
            return div()
                .flex()
                .items_center()
                .gap(px(size::HEAD_GAP))
                .min_h(px(size::ROW))
                .child(
                    div()
                        .id(SharedString::from(selector.clone()))
                        .debug_selector(move || selector.clone())
                        .flex_none()
                        .cursor_pointer()
                        .text_color(t.text)
                        .hover(|s| s.underline())
                        .tooltip(kit::tip("Open it beside the run"))
                        .child(name)
                        .on_click(cx.listener(move |p, _, _, cx| p.open_beside(&owner, &path, cx))),
                )
                .child(pane::cell(pane::middle(&output.value, PATH_CHARS)).text_color(t.dim))
                .child(pane::meta(t, from, None))
                .child(send);
        }
        div()
            .flex()
            .flex_col()
            .pb(px(size::HEAD_GAP))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(size::HEAD_GAP))
                    .min_h(px(size::ROW))
                    .child(pane::cell(output.name.clone()).text_color(t.text2))
                    .child(pane::meta(t, from, None))
                    .child(send),
            )
            .child(
                div()
                    .debug_selector({
                        let name = output.name.clone();
                        move || format!("output-text-{name}")
                    })
                    .text_color(t.text)
                    .child(output.value.clone()),
            )
    }

    /// Each step in the order it runs: who does it, how it stands, its seat
    /// one click away, its brief, and the files it wrote.
    fn run_steps(
        &self,
        t: &Theme,
        run: &RunProjection,
        relay: &Relay,
        node: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = run_state::project(&run.events);
        let evidence = self.run.evidence.evidence.as_ref();
        let seats = crate::store::seats::seats(run);
        let mut rows: Vec<[AnyElement; STEPS.len()]> = Vec::new();
        let mut has_acts = false;
        for step in flow::build(relay).sections.iter().flat_map(|s| &s.steps) {
            let status = state.states.get(&step.id).copied();
            let word = state_word(
                status,
                run.waiting_gates.iter().any(|g| g.gate_id == step.id),
            );
            let selector = format!("run-step-{}-{}", step.id, word.replace(' ', "-"));
            let who = self.step_who(relay, &step.id);
            let mut name = div()
                .debug_selector(move || selector.clone())
                .flex()
                .flex_col()
                .min_w_0()
                .py(px(size::LABEL_BOTTOM))
                .child({
                    let revealed = self.run.reveal_step.as_deref() == Some(step.id.as_str());
                    let marker = format!("run-reveal-{}", step.id);
                    let id = step.id.clone();
                    let cell =
                        pane::cell(format!("{}  {}  ›", step.number, relay.card_name(&step.id)))
                            .when(revealed, |d| {
                                d.font_weight(FontWeight::SEMIBOLD)
                                    .debug_selector(move || marker.clone())
                            })
                            .id(SharedString::from(format!("inspect-{id}")))
                            .cursor_pointer()
                            .hover(|d| d.underline())
                            .tooltip(kit::tip("Inspect this card"))
                            .on_click(
                                cx.listener(move |page, _, _, cx| page.open_run_card(&id, cx)),
                            );
                    let inspect = format!("inspect-{}", step.id);
                    div().debug_selector(move || inspect).child(cell)
                });
            // A gate's answer, and the words given with it.
            if let Some(event) = run.events.iter().rfind(|e| {
                e.gate_id == step.id
                    && matches!(e.kind.as_str(), "user_verdict_recorded" | "gate_verdict")
                    && !e.verdict.is_empty()
            }) {
                let word = match event.verdict.as_str() {
                    "pass" => "passed",
                    "fail" => "sent back",
                    other => other,
                };
                // The engine's verdict follows the person's answer; the
                // words came with the answer.
                let detail = if event.detail.is_empty() {
                    run.events
                        .iter()
                        .rfind(|e| {
                            e.kind == "user_verdict_recorded"
                                && e.gate_id == step.id
                                && e.seq <= event.seq
                        })
                        .map(|e| e.detail.clone())
                        .unwrap_or_default()
                } else {
                    event.detail.clone()
                };
                let line = if detail.is_empty() {
                    word.to_owned()
                } else {
                    format!("{word}: {detail}")
                };
                let selector = format!("run-verdict-{detail}");
                name = name.child(
                    div()
                        .debug_selector(move || selector.clone())
                        .text_size(px(size::SMALL))
                        .text_color(t.text2)
                        .child(line),
                );
            }
            // What last went wrong at the step, such as a check that sent
            // its work back, in plain words under its name.
            if let Some(problem) = evidence
                .into_iter()
                .flat_map(|e| &e.problems)
                .rfind(|p| p.card_id == step.id || p.gate_id == step.id)
            {
                let reason = ahjo_relays_contract::plain_reason(&run_state::problem_now(
                    &run.events,
                    problem.seq,
                    &problem.reason.text,
                ));
                // Under the step's own name the reason need not name it again.
                let reason = without_name(&reason, relay.card_name(&step.id));
                // Once the step or gate went on, it is an earlier attempt's.
                let reason = match state.earlier_problem(&run.events, &step.id, problem.seq) {
                    Some(attempt) => format!("{attempt}: {reason}"),
                    None => reason,
                };
                let selector = format!("run-problem-{}-{}", problem.seq, problem.reason.text);
                let colour = if status == Some(run_state::CardState::Failed) {
                    t.error
                } else {
                    t.dim
                };
                // A reason that lists every path the folder changed at
                // keeps the first few, the rest one click away (ahjo-eh8k).
                let (short, named) = words::clamp_paths(&reason, problem.paths.as_ref());
                let whole = named > 0 && self.run.whole_reason == Some(problem.seq);
                let line = div()
                    .debug_selector(move || selector.clone())
                    .text_size(px(size::SMALL))
                    .text_color(colour);
                name = name.child(if whole {
                    pane::scroll(SharedString::from(format!("run-reason-{}", problem.seq)))
                        .max_h(px(size::NOTICE))
                        .child(line.child(reason))
                        .into_any_element()
                } else {
                    line.child(short).into_any_element()
                });
                if named > 0 {
                    let seq = problem.seq;
                    let selector = format!("run-reason-more-{seq}");
                    name = name.child(
                        div().flex().child(
                            pane::act(
                                t,
                                SharedString::from(selector.clone()),
                                if whole {
                                    "Show fewer".to_owned()
                                } else {
                                    format!("Show all {named}")
                                },
                            )
                            .debug_selector(move || selector.clone())
                            .on_click(cx.listener(
                                move |page, _, _, cx| {
                                    page.run.whole_reason =
                                        (page.run.whole_reason != Some(seq)).then_some(seq);
                                    cx.notify();
                                },
                            )),
                        ),
                    );
                }
            }
            let files: Vec<_> = evidence
                .into_iter()
                .flat_map(|e| e.files.iter().enumerate())
                .filter(|(_, file)| file.step_id == step.id)
                .collect();
            if !files.is_empty() {
                let mut line = div().flex().flex_wrap().gap(px(size::HEAD_GAP));
                for (index, file) in files {
                    line = line.child(self.file_link(t, index, file, node, cx));
                }
                name = name.child(line);
            }
            let mut acts: Vec<AnyElement> = seats
                .iter()
                .filter(|seat| seat.step == step.id)
                .filter_map(|seat| self.seat_control(t, seat.clone(), &format!("flow-{}", step.id)))
                .map(IntoElement::into_any_element)
                .collect();
            if let Some(count) = state.attempts.get(&step.id).copied().filter(|n| *n > 1) {
                let step_id = step.id.clone();
                let selector = format!("run-step-attempts-{step_id}");
                acts.push(
                    pane::act(
                        t,
                        SharedString::from(selector.clone()),
                        format!("{count} attempts"),
                    )
                    .debug_selector(move || selector.clone())
                    .tooltip(kit::tip("What each attempt made"))
                    .on_popup_click(popup::to_page(
                        cx.entity().downgrade(),
                        move |page, spot, _, cx| page.show_step_attempt(&step_id, None, spot, cx),
                    ))
                    .into_any_element(),
                );
            }
            if let Some(brief) = evidence
                .into_iter()
                .flat_map(|e| &e.briefs)
                .rfind(|brief| brief.step_id == step.id)
            {
                let selector = format!("run-brief-{}", brief.dispatch_seq);
                let (path, owner) = (brief.path.clone(), node.to_owned());
                acts.push(
                    pane::act(t, SharedString::from(selector.clone()), "Brief")
                        .debug_selector(move || selector.clone())
                        .tooltip(kit::tip("What its agent was told"))
                        .on_click(cx.listener(move |p, _, _, cx| p.open_beside(&owner, &path, cx)))
                        .into_any_element(),
                );
            }
            has_acts |= !acts.is_empty();
            rows.push([
                name.into_any_element(),
                pane::cell(who).text_color(t.text2).into_any_element(),
                pane::cell(word)
                    .text_color(state_colour(t, status, word))
                    .into_any_element(),
                div()
                    .flex()
                    .justify_end()
                    .gap(px(size::HEAD_GAP))
                    .children(acts)
                    .into_any_element(),
            ]);
        }
        // With no step to act on, the names take the room of the controls.
        let cols = &STEPS[..if has_acts {
            STEPS.len()
        } else {
            STEPS.len() - 1
        }];
        let rows = rows
            .into_iter()
            .map(|cells| {
                let cells = cells.into_iter().take(cols.len()).collect();
                pane::table_row(t, cols, cells).into_any_element()
            })
            .collect();
        pane::section(t, "Steps").child(pane::table(t, cols, rows))
    }

    /// Who does step `id`: its seats' agents, "command", or "gate".
    pub(super) fn step_who(&self, relay: &Relay, id: &str) -> String {
        relay
            .steps
            .iter()
            .find(|f| f.id == id)
            .map(|f| {
                if f.is_command() {
                    return "command".into();
                }
                f.seats
                    .iter()
                    .map(|seat| {
                        words::who(
                            seat,
                            self.agents.as_ref().and_then(|catalog| {
                                catalog.agents.iter().find(|agent| agent.id == seat.agent)
                            }),
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_else(|| {
                if relay.gates.iter().any(|g| g.id == id) {
                    "gate".into()
                } else {
                    String::new()
                }
            })
    }

    /// A file a step wrote: its name, opening beside the run.
    fn file_link(
        &self,
        t: &Theme,
        index: usize,
        file: &ahjo_relays_contract::RunArtifact,
        node: &str,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let selector = format!("run-file-{index}");
        let (path, owner) = (file.path.clone(), node.to_owned());
        let name = file
            .path
            .rsplit('/')
            .find(|part| !part.is_empty())
            .unwrap_or(&file.path)
            .to_owned();
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .cursor_pointer()
            .text_size(px(size::SMALL))
            .text_color(t.text2)
            .hover(|s| s.underline())
            .tooltip(kit::tip(format!(
                "{} · {}",
                file.path,
                words::size_text(file.size)
            )))
            .child(name)
            .on_click(cx.listener(move |p, _, _, cx| p.open_beside(&owner, &path, cx)))
    }

    /// What a step's seat offers: its session, while it lives. A closed
    /// seat offers nothing.
    pub(super) fn seat_control(
        &self,
        t: &Theme,
        seat: crate::store::seats::Seat,
        scope: &str,
    ) -> Option<gpui::Stateful<Div>> {
        use crate::store::seats::State;
        if seat.state != State::Live {
            return None;
        }
        let selector = format!("{scope}-seat-{}-{}-live-{}", seat.run, seat.seq, seat.name);
        let host: Host = self.host.clone();
        Some(
            pane::act(t, SharedString::from(selector.clone()), "Session")
                .debug_selector(move || selector.clone())
                .tooltip(kit::tip(format!("Peek at {} here", seat.name)))
                .on_click(move |_, _, cx| {
                    if let Err(error) = host.ask(
                        Ask::Reveal {
                            what: "session".into(),
                            id: seat.session.clone(),
                            node: Some(NodeId(seat.node.clone())),
                            part: None,
                            // In Peek over this page (desk AH138).
                            beside: true,
                        },
                        cx,
                    ) {
                        host.report(
                            ahjo_app_kit::frame::Status::failure(format!(
                                "Not shown: {}",
                                error.message
                            )),
                            cx,
                        );
                    }
                }),
        )
    }
}

/// The run's standing in plain words and its state's colour: running and
/// where, done and when, or failed where and why.
fn standing(
    page: &RelaysPage,
    t: &Theme,
    run: &RunProjection,
    name_of: &dyn Fn(&str) -> String,
    now: time::OffsetDateTime,
) -> (String, gpui::Hsla) {
    let points = run_state::points(run);
    let phrases: Vec<String> = points
        .iter()
        .map(|point| run_state::phrase(point, &name_of(&point.card)))
        .filter(|p| !p.is_empty())
        .collect();
    let span = words::run_span(run, now);
    match run.status.as_str() {
        "succeeded" => {
            let done = format!(
                "Done at {} · took {span}",
                words::short_time(&run.updated_at, now)
            );
            // Took 2h 50m reads as work unless it says the run stood
            // blocked for most of it.
            let went = page
                .run
                .evidence
                .timeline
                .as_ref()
                .map(|(timeline, _)| crate::store::timeline::time_went(timeline, name_of))
                .unwrap_or_default();
            if went.is_empty() {
                (done, t.text)
            } else {
                (format!("{done}: {went}"), t.text)
            }
        }
        "sent_back" => {
            let gate = run
                .events
                .iter()
                .rfind(|event| event.kind == "run_failed" && event.code == "path_rejected")
                .filter(|event| !event.gate_id.is_empty())
                .map(|event| name_of(&event.gate_id));
            let words = gate.map_or_else(
                || "Sent back".into(),
                |title| format!("Sent back by {title}"),
            );
            (words, t.text2)
        }
        "failed" | "canceled" => {
            let lead = phrases.first().cloned().unwrap_or_else(|| {
                if run.status == "failed" {
                    "failed".into()
                } else {
                    "stopped".into()
                }
            });
            // A reason that names its step says it all: "Write tests ran out
            // of time (8 s)"; one that does not follows where it stopped.
            // A stop says why when it was given a reason of its own.
            let stopped_for = run
                .events
                .iter()
                .rfind(|e| e.kind == "run_canceled")
                .map(|e| e.detail.trim())
                .filter(|why| !why.is_empty())
                .map(|why| (sentence(why).trim_end_matches('.').to_owned(), false));
            let reason = if run.status == "canceled" {
                stopped_for
            } else {
                page.last_reason(run, name_of)
            };
            let words = match reason {
                Some((reason, true)) => reason,
                Some((reason, false)) => {
                    format!("{}: {reason}", sentence(&lead).trim_end_matches('.'))
                }
                None => sentence(&lead),
            };
            let colour = if run.status == "failed" {
                t.error
            } else {
                t.text2
            };
            (words, colour)
        }
        "blocked" | "waiting_user" => (
            format!(
                "{} · {span}",
                sentence(&phrases.join("; ")).trim_end_matches('.')
            ),
            t.needs,
        ),
        _ if phrases.is_empty() => (format!("Starting · {span}"), t.running),
        _ => (
            format!(
                "{} · {span}",
                sentence(&phrases.join("; ")).trim_end_matches('.')
            ),
            t.running,
        ),
    }
}

impl RelaysPage {
    /// Why a failed or stopped run ended, in plain words, and whether
    /// those words begin with the step they are about.
    fn last_reason(
        &self,
        run: &RunProjection,
        name_of: &dyn Fn(&str) -> String,
    ) -> Option<(String, bool)> {
        let problem = self.run.evidence.evidence.as_ref()?.problems.last()?;
        let reason = ahjo_relays_contract::plain_reason(&run_state::problem_now(
            &run.events,
            problem.seq,
            &problem.reason.text,
        ));
        let reason = words::clamp_paths(&reason, problem.paths.as_ref()).0;
        let name = name_of(&problem.card_id);
        let named = !name.is_empty() && reason.starts_with(&format!("{name} "));
        (!reason.is_empty()).then_some((reason, named))
    }
}

/// What a blocked run can do next, by its block's resume policy and code,
/// as the engine accepts them (run_limit::resume_refusal, run_resume): the
/// first is the usual way on.
pub(super) fn resume_offers(
    policy: &str,
    code: &str,
    reason: &str,
) -> Vec<(&'static str, &'static str, RunResume)> {
    let resume = |mode| RunResume {
        run: String::new(),
        mode,
        take_fail: false,
        grant: false,
        pick_best: false,
        reason: None,
        actor: Some("user".into()),
    };
    let grant = (
        "run-grant",
        "Allow more",
        RunResume {
            grant: true,
            ..resume(ResumeMode::Reattach)
        },
    );
    match policy {
        "grant" => vec![grant],
        "grant_or_pick" => vec![
            grant,
            (
                "run-pick-best",
                "Pick the best attempt",
                RunResume {
                    pick_best: true,
                    ..resume(ResumeMode::Reattach)
                },
            ),
        ],
        // The agent's session is gone: there is nothing to go on in.
        _ if code == "seat_gone" || reason.contains("session ended") => vec![(
            "run-redispatch",
            "Run the step again",
            resume(ResumeMode::Redispatch),
        )],
        _ => {
            let mut offers = vec![
                ("run-resume", "Resume", resume(ResumeMode::Reattach)),
                (
                    "run-redispatch",
                    "Run the step again",
                    resume(ResumeMode::Redispatch),
                ),
            ];
            if code == "invalid_judge_result" {
                offers.push((
                    "run-take-fail",
                    "Take the fail route",
                    RunResume {
                        take_fail: true,
                        ..resume(ResumeMode::Reattach)
                    },
                ));
            }
            offers
        }
    }
}

/// `reason` without `name` in front, its first word made a capital:
/// "Write tests ran out of time" under Write tests reads "Ran out of time".
fn without_name(reason: &str, name: &str) -> String {
    let Some(rest) = reason
        .strip_prefix(name)
        .filter(|rest| !name.is_empty() && rest.starts_with(' '))
    else {
        return reason.to_owned();
    };
    let rest = rest.trim_start();
    let mut chars = rest.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// The value a next relay starts from: the run's first file, else its
/// first text.
fn primary_output(run: &RunProjection) -> Option<String> {
    run.outputs
        .iter()
        .find(|o| matches!(o.kind.as_str(), "file" | "folder"))
        .or_else(|| run.outputs.first())
        .map(|o| o.value.clone())
        .filter(|v| !v.is_empty())
}

pub(super) fn state_word(state: Option<run_state::CardState>, asks_you: bool) -> &'static str {
    use run_state::CardState;
    // Only a user gate an older node left open waits for a person.
    if asks_you {
        return "waits for you";
    }
    match state {
        Some(CardState::Running) => "running",
        Some(CardState::Done) => "done",
        Some(CardState::Blocked) => "blocked",
        Some(CardState::Waiting) => "waiting",
        Some(CardState::Failed) => "failed",
        Some(CardState::Canceled) => "stopped",
        None => "not yet",
    }
}

/// Colour means state: running, failed, blocked or waiting. Done and not
/// yet are quiet.
pub(super) fn state_colour(
    t: &Theme,
    state: Option<run_state::CardState>,
    word: &str,
) -> gpui::Hsla {
    use run_state::CardState;
    if word == "waits for you" {
        return t.needs;
    }
    match state {
        Some(CardState::Running) => t.running,
        Some(CardState::Failed) => t.error,
        Some(CardState::Blocked | CardState::Waiting) => t.needs,
        Some(CardState::Done) => t.text2,
        Some(CardState::Canceled) | None => t.dim,
    }
}

impl RelaysPage {
    /// Each gate waiting on the user: what it asks, what it was handed,
    /// and its answers.
    fn run_gates(
        &self,
        t: &Theme,
        run: &RunProjection,
        relay: Option<&Relay>,
        node_name: &str,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let mut out = Vec::new();
        for gate in &run.waiting_gates {
            let gate_id = gate.gate_id.clone();
            let seq = gate.requested_seq;
            let gate_title = relay
                .map(|m| m.card_title(&gate_id))
                .filter(|title| !title.trim().is_empty())
                .unwrap_or("Review")
                .to_owned();
            let mut row = pane::section(t, format!("Waits for you · {gate_title}"))
                .debug_selector(|| "run-gate".into())
                .gap(px(size::HEAD_GAP))
                .child(div().debug_selector({
                    let title = gate_title.clone();
                    move || format!("gate-title-{title}")
                }));
            if let Some((_, Ok(Some(request)))) = self.run.gates.get(&gate_id) {
                let input = request.inputs.first();
                let source = relay
                    .zip(input)
                    .map(|(relay, input)| crate::store::gate::source(relay, &input.from_card_id))
                    .unwrap_or_else(|| "upstream step".into());
                let quote = input
                    .filter(|input| !input.text.trim().is_empty())
                    .map_or_else(
                        || "The upstream step sent no text.".to_owned(),
                        |input| input.text.clone(),
                    );
                let question = if request.criterion.trim().is_empty() {
                    "Review the result and decide whether to approve it.".to_owned()
                } else {
                    request.criterion.clone()
                };
                row = row
                    .child(
                        div().debug_selector(|| "gate-request-loaded".into()).child(
                            div()
                                .debug_selector({
                                    let question = question.clone();
                                    move || format!("gate-question-{question}")
                                })
                                .text_color(t.text)
                                .child(question),
                        ),
                    )
                    .child(
                        pane::meta(t, format!("From {source}"), None)
                            .debug_selector(move || format!("gate-source-{source}")),
                    )
                    .child(
                        pane::scroll(SharedString::from(format!("gate-input-{seq}")))
                            .debug_selector(|| "gate-input-quote".into())
                            .max_h(px(size::NOTICE))
                            .pl(px(size::ROW_PAD))
                            .border_l_1()
                            .border_color(t.divider)
                            .text_color(t.text2)
                            .child(quote),
                    );
                if input.is_some_and(|input| input.truncated) {
                    row = row.child(pane::meta(t, "Showing the start of a long input.", None));
                }
            } else if let Some((_, Err(error))) = self.run.gates.get(&gate_id) {
                let retry_gate = gate_id.clone();
                row =
                    row.child(div().text_color(t.error).child(
                        ahjo_app_kit::widgets::select::label(
                            format!("gate-error-{gate_id}"),
                            format!("Could not load gate input: {error}"),
                        ),
                    ))
                    .child(
                        div().flex().child(
                            pane::act(
                                t,
                                SharedString::from(format!("gate-retry-{gate_id}")),
                                "Try again",
                            )
                            .debug_selector(|| "gate-retry".into())
                            .on_click(cx.listener(
                                move |page, _, _, cx| {
                                    let reason = page.run.reasons.get(&retry_gate).cloned();
                                    page.run.gates.remove(&retry_gate);
                                    page.sync_gate(cx);
                                    if let Some(reason) = reason {
                                        page.run.reasons.insert(retry_gate.clone(), reason);
                                    }
                                },
                            )),
                        ),
                    );
            } else {
                row = row.child(pane::meta(t, "Reading what it was handed…", None));
            }
            if let Some(reason) = self.run.reasons.get(&gate_id) {
                row = row.child(
                    div()
                        .debug_selector(|| "gate-reason".into())
                        .child(reason.clone()),
                );
            }
            let mut approve_label = "Approve".to_owned();
            let mut reject_label = "Send back".to_owned();
            let mut routes = Vec::new();
            if let Some(relay) = relay
                && let Some(flow::FlowStep {
                    kind: flow::FlowStepKind::Gate { pass, fail, .. },
                    ..
                }) = flow::build(relay)
                    .sections
                    .iter()
                    .flat_map(|s| &s.steps)
                    .find(|s| s.id == gate_id)
            {
                let alone = !run_state::project(&run.events)
                    .states
                    .iter()
                    .any(|(id, state)| {
                        id != &gate_id
                            && matches!(
                                state,
                                run_state::CardState::Running | run_state::CardState::Waiting
                            )
                    });
                let (approve_words, approve) = crate::store::gate::route(pass, "Approve", alone);
                let (reject_words, reject) = crate::store::gate::route(fail, "Send back", alone);
                approve_label = approve;
                reject_label = reject;
                routes.push(approve_words);
                routes.push(reject_words);
            }
            let mut actions = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(size::HEAD_GAP));
            if let Some(pick) = &gate.pick {
                let name = |id: &str| match relay {
                    Some(relay) => crate::store::gate::source(relay, id),
                    None => id.to_owned(),
                };
                for line in crate::store::gate::picking_words(pick, "", name) {
                    if !line.is_empty() {
                        row = row.child(div().text_color(t.text2).child(line));
                    }
                }
                if let Some(step) = pick.get("step_id").and_then(|v| v.as_str()) {
                    let step = step.to_owned();
                    actions = actions.child(
                        pane::act(
                            t,
                            SharedString::from(format!("gate-compare-{gate_id}")),
                            "Compare attempts",
                        )
                        .debug_selector(|| "gate-compare".into())
                        .on_popup_click(popup::to_page(
                            cx.entity().downgrade(),
                            move |page, spot, _, cx| {
                                page.run.pending_attempt = Some((step.clone(), true, None));
                                page.run.attempts_from = Some(spot);
                                page.attempts(cx);
                            },
                        )),
                    );
                }
                for (index, choice) in crate::store::gate::pick_choices(pick, name)
                    .into_iter()
                    .enumerate()
                {
                    let gate = gate_id.clone();
                    let candidate = (choice.step, choice.attempt);
                    actions =
                        actions.child(
                            kit::button(
                                t,
                                (SharedString::from(format!("pick-{gate_id}")), index),
                                choice.label,
                                Kind::Primary,
                            )
                            .on_click(cx.listener(
                                move |p, _, _, cx| p.pick(&gate, seq, candidate.clone(), cx),
                            )),
                        );
                }
            } else {
                for line in routes {
                    row = row.child(div().text_color(t.text2).child(line));
                }
                for (word, verdict, kind) in [
                    (approve_label, "pass", Kind::Primary),
                    (reject_label, "fail", Kind::Plain),
                ] {
                    let gate = gate_id.clone();
                    actions = actions.child(
                        kit::button(
                            t,
                            SharedString::from(format!("gate-{gate_id}-{verdict}")),
                            word,
                            kind,
                        )
                        .debug_selector(move || format!("gate-{verdict}"))
                        .on_click(
                            cx.listener(move |p, _, _, cx| p.verdict(&gate, seq, verdict, cx)),
                        ),
                    );
                }
            }
            actions = actions.child(pane::send(
                t,
                SharedString::from(format!("gate-send-{gate_id}")),
                &self.host,
                crate::store::words::gate_reference(run, gate, node_name),
            ));
            out.push(row.child(actions));
        }
        out
    }
}

/// `n` things in words: "1 file", "1,204 files"; "200,000+ files" when
/// counting stopped at `n` and `more` there were.
fn count(n: u64, more: bool, thing: &str) -> String {
    let digits = n.to_string();
    let mut grouped = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    if more {
        format!("{grouped}+ {thing}s")
    } else if n == 1 {
        format!("1 {thing}")
    } else {
        format!("{grouped} {thing}s")
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_block_offers_only_the_ways_on_that_fit_its_reason() {
        let ids = |policy, code, reason| {
            super::resume_offers(policy, code, reason)
                .into_iter()
                .map(|(id, _, _)| id)
                .collect::<Vec<_>>()
        };
        // An agent's session that ended: nothing to go on in, nothing spent,
        // nothing judged.
        let ended = "the agent's session ended before it finished";
        assert_eq!(
            ids("explicit", "executor_failed", ended),
            ["run-redispatch"]
        );
        assert_eq!(ids("explicit", "seat_gone", ""), ["run-redispatch"]);
        assert_eq!(
            ids("explicit", "executor_failed", "disk full"),
            ["run-resume", "run-redispatch"]
        );
        assert_eq!(ids("grant", "limit_exhausted", ""), ["run-grant"]);
        assert_eq!(
            ids("grant_or_pick", "limit_exhausted", ""),
            ["run-grant", "run-pick-best"]
        );
        assert_eq!(
            ids("explicit", "invalid_judge_result", ""),
            ["run-resume", "run-redispatch", "run-take-fail"]
        );
    }
    #[test]
    fn a_reason_under_its_step_drops_the_steps_name() {
        assert_eq!(
            super::without_name("Write tests ran out of time (8 s)", "Write tests"),
            "Ran out of time (8 s)"
        );
        // Only a whole name comes off, and a reason about something else stays.
        assert_eq!(
            super::without_name("Writers stopped", "Write"),
            "Writers stopped"
        );
        assert_eq!(
            super::without_name("The agent stopped", "Write tests"),
            "The agent stopped"
        );
    }
}
