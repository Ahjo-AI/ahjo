//! The sidebar and overview read the same groups. Only an explicit choice
//! or reveal opens a definition or run.
use super::manage::Place;
use super::run_summary::RunSummary;
use super::*;
use crate::store::{navigator as model, words};
use ahjo_app_kit::popup::{self, OpensPopup, OpensPopupOnClick};
use ahjo_app_kit::theme::Theme;
use gpui::SharedString;

const GROUP_MIN: f32 = 340.;
const RECENT: usize = 6;
/// Boards side by side on the overview, at most.
const GROUP_MOST: usize = 4;

pub(super) struct Navigator {
    filter: Entity<TextField>,
    pub(super) back: Option<ReturnToRun>,
}
pub(super) struct ReturnToRun {
    run: String,
    step: Option<String>,
    reveal: Option<String>,
    graph: bool,
}
impl Navigator {
    pub(super) fn new(cx: &mut Context<RelaysPage>) -> Self {
        let filter = cx.new(|cx| TextField::new(cx, "Filter"));
        cx.observe(&filter, |_, _, cx| cx.notify()).detach();
        Self { filter, back: None }
    }
}

impl RelaysPage {
    /// Show a run: open its relay, then the run in it.
    pub(super) fn choose_run(
        &mut self,
        node: String,
        slug: String,
        id: String,
        cx: &mut Context<Self>,
    ) {
        let (n, s, run) = (node.clone(), slug.clone(), id.clone());
        if self.leaves_first(move |p, cx| p.choose_run(n, s, run, cx)) {
            return;
        }
        if self.state.selected.as_ref() != Some(&(node.clone(), slug.clone())) {
            self.open(node.clone(), slug.clone(), cx);
        }
        if self.state.selected.as_ref() == Some(&(node, slug)) {
            self.show_run(id, cx);
        }
    }

    /// A run's latest step, inspected in the run once its board is read.
    /// Only the overview offers it, where no board is read yet.
    pub(super) fn choose_attempt(
        &mut self,
        node: String,
        slug: String,
        id: String,
        step: String,
        cx: &mut Context<Self>,
    ) {
        self.choose_run(node, slug, id.clone(), cx);
        if self.run.selected.as_ref() == Some(&id) {
            self.inspect_when_read = Some(step);
        }
    }

    pub(super) fn choose_relay(&mut self, node: String, slug: String, cx: &mut Context<Self>) {
        let (n, s) = (node.clone(), slug.clone());
        if self.leaves_first(move |p, cx| p.choose_relay(n, s, cx)) {
            return;
        }
        if self.state.selected.as_ref() != Some(&(node.clone(), slug.clone())) {
            self.open(node, slug, cx);
            return;
        }
        if !self.is_showing_run() || !self.can_leave(cx) {
            return;
        }
        self.navigator.back = self.run.selected.clone().map(|run| ReturnToRun {
            run,
            step: (self.run.inspect.clone()).or_else(|| self.card_left.take()),
            reveal: self.run.reveal_step.clone(),
            graph: self.run.graph,
        });
        self.reset_run(cx);
        self.canvas.invalidate_fit();
        self.refresh_selected_if_newer(cx);
        cx.notify();
    }

    pub(super) fn return_to_run(
        &self,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        let back = self.navigator.back.as_ref()?;
        let (node, slug) = self.state.selected.as_ref()?;
        let group = model::groups(&self.state)
            .into_iter()
            .find(|g| &g.node == node && &g.slug == slug)?;
        let row = group.runs.iter().find(|r| r.run.run_id == back.run)?;
        Some(
            pane::act(t, "return-run", format!("Run {}", row.number))
                .debug_selector(|| "return-run".into())
                .on_click(cx.listener(|p, _, _, cx| p.back_to_run(cx))),
        )
    }
    fn back_to_run(&mut self, cx: &mut Context<Self>) {
        if self.leaves_first(|p, cx| p.back_to_run(cx)) || !self.can_leave(cx) {
            return;
        }
        if let Some(back) = self.navigator.back.take() {
            self.editor = None;
            self.canvas.wire = None;
            self.run.graph = back.graph;
            self.reveal_run(back.run, back.reveal, cx);
            if let Some(step) = back.step {
                self.open_run_card(&step, cx);
            }
        }
    }

    fn show_overview(&mut self, cx: &mut Context<Self>) {
        if self.leaves_first(move |p, cx| p.show_overview(cx)) {
            return;
        }
        if !self.can_leave(cx) || self.manage_is_open() {
            return;
        }
        self.close_relay(cx);
    }
    /// Shows no relay.
    pub(super) fn close_relay(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        self.reset_run(cx);
        self.navigator.back = None;
        self.state.selected = None;
        self.state.relay = None;
        self.state.relay_etag = None;
        self.state.clear_layout();
        self.editor = None;
        self.canvas = canvas::View::default();
        self.wanted = None;
        self.refused.clear();
        self.state.error = None;
        self.validation.clear();
        self.comments = None;
        cx.notify();
    }

    pub(super) fn listing(&self, cx: &gpui::App) -> Vec<model::Group> {
        model::listing(
            &self.state,
            &self.navigator.filter.read(cx).text.trim().to_lowercase(),
        )
    }

    pub(super) fn render_navigator(
        &self,
        t: &Theme,
        groups: &[model::Group],
        cx: &mut Context<Self>,
    ) -> Div {
        let head = pane::list_head(
            t,
            Some(
                div()
                    .debug_selector(|| "relay-filter".into())
                    .child(self.navigator.filter.clone())
                    .into_any_element(),
            ),
        )
        .child(
            pane::act(t, "new-relay", "New")
                .debug_selector(|| "new-relay".into())
                .tooltip(kit::tip("Define a new relay"))
                .on_popup_click(popup::to_page(
                    cx.entity().downgrade(),
                    |p, spot, window, cx| p.open_relay_create(spot, window, cx),
                )),
        );

        let mut rows = div().flex().flex_col().child(
            pane::row(t, "relay-overview", self.state.selected.is_none())
                .debug_selector(|| "relay-overview".into())
                .child("Recent runs")
                .on_click(cx.listener(|p, _, _, cx| p.show_overview(cx))),
        );
        let mut last = None;
        for group in groups {
            let section = model::section(group);
            if last != Some(section) {
                last = Some(section);
                // A relay never waits for a person (VISION.md): the first
                // section holds runs that stopped and need putting right.
                let name = ["Blocked", "Running", "Recent", "Other"][section];
                rows = rows.child(
                    div()
                        .debug_selector(move || format!("relays-section-{}", name.to_lowercase()))
                        .child(pane::label(t, name)),
                );
            }
            let (node, slug) = (group.node.clone(), group.slug.clone());
            let chosen = self.state.selected.as_ref() == Some(&(node.clone(), slug.clone()));
            let selector = format!("relay-{node}-{slug}");
            let subtitle = if group.broken.is_some() {
                "Unreadable".into()
            } else if let Some(r) = group.runs.first() {
                format!("Run {} · {}", r.number, words::state_word(&r.run.status))
            } else {
                match group.steps {
                    0 => "Empty".into(),
                    1 => "1 step".into(),
                    n => format!("{n} steps"),
                }
            };
            let renaming = self.row_rename(t, Place::List, &node, &slug);
            let is_renaming = renaming.is_some();
            rows = rows.child(
                pane::row(t, SharedString::from(selector.clone()), chosen)
                    .py(px(size::ROW_INSET))
                    .debug_selector(move || selector.clone())
                    .when_some(group.broken.clone(), |d, why| d.tooltip(kit::tip(why)))
                    .when_some(group.miniature.clone(), |d, board| {
                        d.child(canvas::miniature(t, board))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(renaming.unwrap_or_else(|| {
                                pane::cell(group.title.clone())
                                    .flex_none()
                                    .text_color(t.text)
                            }))
                            .child(pane::meta(
                                t,
                                subtitle,
                                match section {
                                    0 => Some(t.needs),
                                    1 => Some(t.running),
                                    _ => None,
                                },
                            )),
                    )
                    .on_popup(MouseButton::Right, self.relay_menu(group, Place::List, cx))
                    .when(!is_renaming, |d| {
                        d.on_click(cx.listener(move |p, _, _, cx| {
                            p.choose_relay(node.clone(), slug.clone(), cx)
                        }))
                    }),
            );
        }
        if groups.is_empty() {
            let reading = self.state.nodes.values().all(|f| f.relays.is_none());
            let filtered = !self.navigator.filter.read(cx).text.trim().is_empty();
            // A feed that fails says so above the page; reading it does not
            // go on for ever.
            let empty = if reading && self.state.frame_errors().next().is_some() {
                None
            } else if reading {
                Some(("reading", "Reading relays…"))
            } else if filtered {
                Some(("no-match", "No matches"))
            } else {
                Some(("none", "No relays yet"))
            };
            if let Some((kind, words)) = empty {
                let selector = format!("relays-list-{kind}");
                rows = rows.child(
                    div()
                        .debug_selector(move || selector)
                        .child(pane::label(t, words)),
                );
            }
        }
        pane::list(t, "relays-list", head, rows).debug_selector(|| "relays-rail".into())
    }

    /// A right click on a relay where it is listed: what can be done to it.
    fn relay_menu(
        &self,
        group: &model::Group,
        place: Place,
        cx: &Context<Self>,
    ) -> impl Fn(Spot, &mut Window, &mut gpui::App) + 'static {
        let group = group.clone();
        (self.host).menu_from(cx.weak_entity(), move |p: &mut Self, _, cx| {
            p.relay_rows(p.listed_target(&group), place, cx)
        })
    }

    pub(super) fn overview(
        &self,
        t: &Theme,
        groups: &[model::Group],
        room: f32,
        error: Option<Div>,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut body = div()
            .debug_selector(|| "relays-landing".into())
            .flex()
            .flex_col()
            .gap(px(size::SECTION_GAP))
            .children(error);
        let active: Vec<_> = groups.iter().filter(|g| !g.runs.is_empty()).collect();
        let filtered = !self.navigator.filter.read(cx).text.trim().is_empty();
        let now = time::OffsetDateTime::now_utc();
        let mut columns = Vec::new();
        for group in &active {
            let (node, slug) = (group.node.clone(), group.slug.clone());
            let renaming = self.row_rename(t, Place::Runs, &node, &slug);
            let is_renaming = renaming.is_some();
            let mut column = div()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(size::HEAD_GAP))
                .child(
                    pane::row(
                        t,
                        SharedString::from(format!("recent-{node}-{slug}")),
                        false,
                    )
                    .mx_0()
                    .px_0()
                    .child(renaming.unwrap_or_else(|| {
                        pane::cell(format!("{}  ›", group.title))
                            .text_color(t.text)
                            .font_weight(FontWeight::SEMIBOLD)
                    }))
                    .when_some(group.rev, |d, rev| {
                        d.child(pane::meta(t, format!("Board v{rev}"), None))
                    })
                    .on_popup(MouseButton::Right, self.relay_menu(group, Place::Runs, cx))
                    .when(!is_renaming, |d| {
                        d.on_click(cx.listener(move |p, _, _, cx| {
                            p.choose_relay(node.clone(), slug.clone(), cx)
                        }))
                    }),
                );
            for r in group
                .runs
                .iter()
                .take_while(|r| filtered || !r.run.r#final)
                .chain(
                    group
                        .runs
                        .iter()
                        .filter(|r| !filtered && r.run.r#final)
                        .take(RECENT),
                )
            {
                column = column.child(self.recent_run(t, r, now, cx));
            }
            columns.push(column.into_any_element());
        }
        body = body.child(pane::grid(
            room - size::PAD * 2.,
            GROUP_MIN,
            GROUP_MOST,
            columns,
        ));
        if active.is_empty() {
            let nodes = &self.state.nodes;
            let words = if nodes.is_empty() || nodes.values().any(|f| f.is_reading()) {
                Some("Reading runs…")
            } else if filtered {
                Some("No matching runs")
            } else if self.state.frame_errors().next().is_some() {
                // What could not be read is said above; there may be some.
                None
            } else if groups.is_empty() {
                Some("No relays yet. Choose New to make a board.")
            } else {
                Some("No runs yet. An agent starts one.")
            };
            body = body.children(words.map(|words| pane::empty(t, words, None)));
        }
        pane::detail_wide(
            t,
            "recent-runs",
            pane::head(t).child(pane::title(t, "Recent runs")),
            body,
        )
    }

    fn recent_run(
        &self,
        t: &Theme,
        row: &model::Row,
        now: time::OffsetDateTime,
        cx: &mut Context<Self>,
    ) -> Div {
        let run = &row.run;
        let (node, slug, id) = (row.node.clone(), run.relay_slug.clone(), run.run_id.clone());
        let selector = format!("run-row-{id}");
        let told = RunSummary::of(t, run, row.number, None, now);
        let mut card = pane::tile(t, told.asks);
        card = card.child(
            pane::row(
                t,
                SharedString::from(format!("overview-{node}-{id}")),
                false,
            )
            .debug_selector(move || selector.clone())
            .mx_0()
            .p(px(size::ROW_PAD))
            .child(told.lines(t))
            .on_click(cx.listener(move |p, _, _, cx| {
                p.choose_run(node.clone(), slug.clone(), id.clone(), cx)
            })),
        );
        if let Some(event) = run
            .events
            .iter()
            .rev()
            .find(|e| {
                matches!(e.kind.as_str(), "card_started" | "seat_dispatch")
                    && e.attempt > 0
                    && !e.card_id.is_empty()
            })
            // Where it helps: a run still going, or a step tried again. A
            // finished run on its first attempts has nothing more to show.
            .filter(|e| !run.r#final || e.attempt > 1)
        {
            let (node, slug, id) = (row.node.clone(), run.relay_slug.clone(), run.run_id.clone());
            let (step, attempt) = (event.card_id.clone(), event.attempt);
            let key = format!("latest-step-{id}-{attempt}");
            card = card.child(
                div().flex().child(
                    pane::act(
                        t,
                        SharedString::from(key.clone()),
                        format!("Latest step · Attempt {attempt} ›"),
                    )
                    .debug_selector(move || key.clone())
                    .tooltip(kit::tip("Inspect the step this run is on"))
                    .on_click(cx.listener(move |p, _, _, cx| {
                        p.choose_attempt(node.clone(), slug.clone(), id.clone(), step.clone(), cx)
                    })),
                ),
            );
        }
        card
    }
}
