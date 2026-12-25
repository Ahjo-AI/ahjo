//! The Relays panel (Ctrl+Shift+R), beside any page: the runs going now,
//! then every relay; a relay with Start and its runs, newest first; a run
//! with its steps in the order it meets them, what came out, and Open on
//! Relays, which shows that same run on the Relays page (desk AH141, AH150).
//!
//! It reads the page's store, so it shows what the page already hears from
//! every node and asks the node nothing to draw the list. Only a run opened
//! here reads its relay as the run froze it, once, for its steps' order.
//! Starting here uses the start form the page uses, for the relay chosen
//! here, so the page's open relay, its edits and its own start form are
//! never touched. Back goes to the view the user came from; putting the
//! panel away keeps the view, so reopening shows the run being followed.

use super::run_summary::{RunSummary, run_title, state_colour};
use super::start_form::{StartAsk, StartAt, StartEvent, StartForm, StartFrom};
use super::*;
use crate::store::panel::{self as model, StepLine, Trail, View};
use crate::store::run_state::{self, CardState};
use crate::store::words;
use ahjo_app_kit::theme::Theme;
use ahjo_app_kit::widgets::pick::{Highlight, Keyed, Pick};
use ahjo_relays_contract::run_commands::{RunResume, RunShow};
use ahjo_relays_contract::{Relay, RunProjection as Run};
use gpui::{AnyElement, Focusable, Hsla, SharedString, WeakEntity};

/// The panel's name among the page's contents.
pub(super) const PANEL: &str = "relays-panel";

/// A row of the list: a run or a relay, on its node.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Key {
    Run(String, String),
    Relay(String, String),
}

impl Key {
    fn view(&self) -> View {
        match self {
            Key::Run(node, run) => View::Run {
                node: node.clone(),
                run: run.clone(),
            },
            Key::Relay(node, slug) => View::Relay {
                node: node.clone(),
                slug: slug.clone(),
            },
        }
    }
}

/// A run as its card shows it, read out of the store.
struct Card {
    key: Key,
    told: RunSummary,
}

/// A relay as its row shows it.
struct RelayRow {
    key: Key,
    title: String,
    last: Option<(String, Hsla, String)>,
}

pub(super) struct RelaysPanel {
    page: WeakEntity<RelaysPage>,
    pub(super) trail: Trail,
    find: Entity<TextField>,
    focus: FocusHandle,
    lit: Highlight<Key>,
    /// Each opened run's relay as it froze it, or why it could not be read.
    frozen: model::Frozen,
    /// The run's input shows whole.
    input_whole: bool,
    /// Frozen relays asked for and not yet answered.
    asking: std::collections::HashSet<(String, String)>,
    /// The runs started here that their node has not told of yet. Any other
    /// run that is not among a node's runs, once those are read, is gone.
    unheard: std::collections::HashSet<(String, String)>,
    /// A resume asked and not yet answered, by run.
    resuming: Option<String>,
    /// The panel's own start form: a start here never touches the page's.
    start: Entity<StartForm>,
    /// A relay being read for its start form.
    reading_start: bool,
    /// A redraw is due within the second for a running run's clock.
    ticking: bool,
    host: Host,
    error: Option<String>,
}

impl RelaysPanel {
    pub(super) fn new(
        page: &Entity<RelaysPage>,
        host: Host,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let find = cx.new(|cx| TextField::new(cx, "Relays and runs"));
        cx.subscribe_in(&find, window, |panel, _, event: &FieldEvent, window, cx| {
            panel.find_event(event, window, cx)
        })
        .detach();
        cx.observe(page, |_, _, cx| cx.notify()).detach();
        let host_kept = host.clone();
        let start = cx.new(|cx| StartForm::new(host, cx));
        cx.subscribe_in(
            &start,
            window,
            |panel, form, event: &StartEvent, window, cx| {
                if let StartEvent::Started { node, run } = event {
                    // The form is done with, as on the page; the new run opens
                    // here, to follow it.
                    form.update(cx, |form, cx| form.close(cx));
                    panel.unheard.insert((node.clone(), run.clone()));
                    panel.open(
                        View::Run {
                            node: node.clone(),
                            run: run.clone(),
                        },
                        window,
                        cx,
                    );
                }
            },
        )
        .detach();
        Self {
            page: page.downgrade(),
            trail: Trail::default(),
            find,
            focus: cx.focus_handle(),
            lit: Highlight::new(),
            frozen: Default::default(),
            input_whole: false,
            unheard: Default::default(),
            asking: Default::default(),
            resuming: None,
            start,
            reading_start: false,
            ticking: false,
            host: host_kept,
            error: None,
        }
    }

    /// Where the keyboard goes as the panel opens: the find on the list,
    /// else the view.
    pub(super) fn entry_focus(&self, cx: &gpui::App) -> FocusHandle {
        match self.trail.now() {
            View::List => self.find.read(cx).focus_handle(cx),
            _ => self.focus.clone(),
        }
    }

    fn open(&mut self, view: View, window: &mut Window, cx: &mut Context<Self>) {
        self.trail.open(view);
        self.after_move(window, cx);
    }

    /// The panel is beside the page now, not put away.
    fn showing(&self, cx: &gpui::App) -> bool {
        self.host.panel_shows(PANEL, cx)
    }

    fn after_move(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input_whole = false;
        self.error = None;
        self.lit.set(None);
        // Every view asks again for what failed before: its draw reads it.
        self.frozen.forget_failed(None);
        // A start answered after the panel was put away moves its view, not
        // the keyboard.
        if self.showing(cx) {
            window.focus(&self.entry_focus(cx), cx);
        }
        cx.notify();
    }

    /// What node `node` could not answer is asked again by the next draw:
    /// it is in reach again.
    pub(super) fn node_back(&mut self, node: &str, cx: &mut Context<Self>) {
        self.frozen.forget_failed(Some(node));
        cx.notify();
    }

    /// Reads the relay as run `run` froze it, once, as a view that names its
    /// steps is drawn. A failed read stands until it is forgotten
    /// ([`model::Frozen::forget_failed`]), so drawing never asks in a loop.
    fn read_frozen(&mut self, node: String, run: String, cx: &mut Context<Self>) {
        let key = (node.clone(), run.clone());
        if self.frozen.touch(&key) || !self.asking.insert(key.clone()) {
            return;
        }
        let Some(page) = self.page.upgrade() else {
            return;
        };
        let host = page.read(cx).host.clone();
        let asked = host.call(
            NodeId(node),
            RunShow {
                run,
                relay: true,
                ..Default::default()
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let result = asked.await;
            let _ = this.update(cx, |panel, cx| {
                let read = match result {
                    Ok(shown) => shown
                        .relay
                        .ok_or_else(|| "The node kept no copy of this run's relay.".to_owned()),
                    Err(error) => Err(error.message),
                };
                panel.asking.remove(&key);
                // What the panel may draw now stays, however many that is.
                let page = panel.page.upgrade();
                let trail = &panel.trail;
                panel.frozen.insert(key, read, |(node, run)| {
                    trail.holds_run(node, run)
                        || page.as_ref().is_some_and(|page| {
                            let nodes = &page.read(cx).state.nodes;
                            nodes
                                .get(node)
                                .and_then(|feed| feed.runs.get(run))
                                .is_some_and(|run| !run.r#final)
                        })
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn find_event(&mut self, event: &FieldEvent, window: &mut Window, cx: &mut Context<Self>) {
        let order = self.list_keys(cx);
        match self.lit.field(&order, event) {
            Some(Keyed::Took(key)) => self.open(key.view(), window, cx),
            Some(Keyed::Lit) => cx.notify(),
            None => {}
        }
    }

    /// The rows the list shows, in order, as the find narrows them.
    fn list_keys(&self, cx: &gpui::App) -> Vec<Key> {
        let (now, relays) = self.list(cx);
        now.into_iter()
            .map(|c| c.key)
            .chain(relays.into_iter().map(|r| r.key))
            .collect()
    }

    /// The relay whose names a run's card uses: the relay the run froze,
    /// else one another run of that relay froze, once read.
    fn names(&self, node: &str, run: &Run) -> Option<&Relay> {
        self.frozen.names(node, run)
    }

    /// The runs going now and every relay, as the find narrows them.
    fn list(&self, cx: &gpui::App) -> (Vec<Card>, Vec<RelayRow>) {
        let Some(page) = self.page.upgrade() else {
            return (Vec::new(), Vec::new());
        };
        let t = theme(cx);
        let store = &page.read(cx).state;
        let now_time = time::OffsetDateTime::now_utc();
        let query = self.find.read(cx).text.trim().to_owned();
        let mut live: Vec<Card> = model::live(&store.nodes)
            .into_iter()
            .filter_map(|l| {
                let feed = store.nodes.get(&l.node)?;
                let run = feed.runs.get(&l.run)?;
                let numbers = model::numbers(feed);
                let title = relay_title(feed, &run.relay_slug);
                let names = self.names(&l.node, run);
                Some(card(
                    t,
                    &l.node,
                    run,
                    &numbers,
                    Some(title),
                    names,
                    now_time,
                ))
            })
            .collect();
        let mut relays: Vec<RelayRow> = store
            .nodes
            .iter()
            .flat_map(|(node, feed)| {
                feed.relays.iter().flatten().map(move |listing| {
                    let last = model::runs_of(feed, &listing.slug).first().map(|run| {
                        (
                            words::state_word(&run.status).to_owned(),
                            state_colour(t, run),
                            words::short_time(&run.started_at, now_time),
                        )
                    });
                    let title = if listing.title.trim().is_empty() {
                        listing.slug.clone()
                    } else {
                        listing.title.clone()
                    };
                    RelayRow {
                        key: Key::Relay(node.clone(), listing.slug.clone()),
                        title: with_version(&title, listing.rev.unwrap_or(1)),
                        last,
                    }
                })
            })
            .collect();
        relays.sort_by_key(|r| r.title.to_lowercase());
        if !query.is_empty() {
            let found = ahjo_app_kit::text::fuzzy::filter(&query, &live, |c| c.told.words());
            let keep: Vec<usize> = found.iter().map(|f| f.index).collect();
            live = take(live, &keep);
            let found =
                ahjo_app_kit::text::fuzzy::filter(&query, &relays, |r| vec![r.title.clone()]);
            let keep: Vec<usize> = found.iter().map(|f| f.index).collect();
            relays = take(relays, &keep);
        }
        (live, relays)
    }

    fn render_list(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (live, relays) = self.list(cx);
        // A live run's card names its step: its relay is read once.
        for c in &live {
            if let Key::Run(node, run) = &c.key {
                self.read_frozen(node.clone(), run.clone(), cx);
            }
        }
        let finding = !self.find.read(cx).text.trim().is_empty();
        let order: Vec<Key> = live
            .iter()
            .map(|c| c.key.clone())
            .chain(relays.iter().map(|r| r.key.clone()))
            .collect();
        let lit = if finding {
            self.lit.lit_in(&order).or(order.first()).cloned()
        } else {
            self.lit.lit_in(&order).cloned()
        };
        let rows = self
            .lit
            .rows(
                "relays-panel-list",
                cx,
                cx.listener(|panel, pick: &Pick<Key>, window, cx| match pick {
                    Pick::Point(key) => {
                        panel.lit.point(key.clone());
                        cx.notify();
                    }
                    Pick::Take(key) | Pick::Act(key) => panel.open(key.view(), window, cx),
                }),
            )
            .lit(lit)
            .keeps(&self.find.read(cx).focus_handle(cx));
        let errors: Vec<String> = (self.page.upgrade())
            .map(|page| page.read(cx).state.frame_errors().cloned().collect())
            .unwrap_or_default();
        let is_unread = !errors.is_empty();
        let mut list =
            (div().flex().flex_col().pb(px(size::ROW_INSET))).children(unread_words(t, errors));
        if !live.is_empty() {
            list = list.child(pane::label(t, "Now"));
            for c in &live {
                list = list.child(run_card(t, &rows, c));
            }
        }
        if !relays.is_empty() {
            list = list.child(pane::label(t, "Relays"));
            for r in relays {
                let selector = match &r.key {
                    Key::Relay(_, slug) => format!("relays-panel-relay-{slug}"),
                    Key::Run(..) => String::new(),
                };
                let mut row = pane::pick_row(t, &rows, r.key.clone())
                    .debug_selector(move || selector)
                    .child(pane::cell(r.title).text_color(t.text));
                if let Some((state, colour, time)) = r.last {
                    row = row
                        .child(pane::meta(t, state, Some(colour)))
                        .child(pane::meta(t, time, None));
                }
                list = list.child(row);
            }
        }
        if !finding && !order.is_empty() {
            list = list.child(
                div()
                    .flex()
                    .justify_center()
                    .pt(px(size::SECTION_GAP))
                    .child(
                        gpui::img(t.art.empty.clone())
                            .flex_none()
                            .size(px(ahjo_app_kit::theme::art::EMPTY))
                            .opacity(t.art.empty_show),
                    ),
            );
        }
        if order.is_empty() && (finding || !is_unread) {
            let why = if finding {
                "Nothing matches."
            } else {
                "No relays on the nodes in reach."
            };
            list = list.child(pane::empty(t, why, None));
        }
        rows.scroll().size_full().child(list).into_any_element()
    }

    fn render_relay(
        &mut self,
        t: &Theme,
        node: &str,
        slug: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(page) = self.page.upgrade() else {
            return div().into_any_element();
        };
        let now = time::OffsetDateTime::now_utc();
        let today = now.date();
        let (errors, cards): (Vec<String>, Vec<(time::Date, Card)>) = {
            let store = &page.read(cx).state;
            let Some(feed) = store.nodes.get(node) else {
                return pane::empty(t, "This node is out of reach.", None).into_any_element();
            };
            let numbers = model::numbers(feed);
            let cards = model::runs_of(feed, slug)
                .into_iter()
                .map(|run| {
                    let day = words::parse_time(&run.started_at)
                        .map(|at| at.date())
                        .unwrap_or(today);
                    (
                        day,
                        card(t, node, run, &numbers, None, self.names(node, run), now),
                    )
                })
                .collect();
            (feed.errors().cloned().collect(), cards)
        };
        let is_unread = !errors.is_empty();
        // The newest run's relay names the steps on every card here.
        if let Some((
            _,
            Card {
                key: Key::Run(n, r),
                ..
            },
        )) = cards.first()
        {
            self.read_frozen(n.clone(), r.clone(), cx);
        }
        let rows = self
            .lit
            .rows(
                "relays-panel-runs",
                cx,
                cx.listener(|panel, pick: &Pick<Key>, window, cx| match pick {
                    Pick::Point(key) => {
                        panel.lit.point(key.clone());
                        cx.notify();
                    }
                    Pick::Take(key) | Pick::Act(key) => panel.open(key.view(), window, cx),
                }),
            )
            .keeps(&self.focus);
        let (node_s, slug_s) = (node.to_owned(), slug.to_owned());
        let mut body = div().flex().flex_col().pb(px(size::ROW_INSET)).child(
            div()
                .flex()
                .items_center()
                .gap(px(size::HEAD_GAP))
                .px(px(size::ROW_PAD))
                .py(px(size::ROW_INSET))
                .child(
                    kit::button(t, "relays-panel-start", "Start", Kind::Primary)
                        .debug_selector(|| "relays-panel-start".into())
                        .on_popup_click(popup::to_page(cx.entity().downgrade(), {
                            let (node, slug) = (node_s.clone(), slug_s.clone());
                            move |panel, spot, _, cx| {
                                panel.start(node.clone(), slug.clone(), None, spot, cx)
                            }
                        })),
                )
                .child(div().flex_1())
                .child(self.open_on_relays(t, node, slug, None, cx)),
        );
        if let Some(error) = &self.error {
            body = body.child(
                div()
                    .px(px(size::ROW_INSET))
                    .text_color(t.error)
                    .child(error.clone()),
            );
        }
        body = body.children(unread_words(t, errors));
        let mut group: Option<&str> = None;
        for (day, c) in &cards {
            let name = match (today - *day).whole_days() {
                0 => "Today",
                1 => "Yesterday",
                _ => "Earlier",
            };
            if group != Some(name) {
                body = body.child(pane::label(t, name));
                group = Some(name);
            }
            body = body.child(run_card(t, &rows, c));
        }
        if cards.is_empty() && !is_unread {
            body = body.child(pane::empty(t, "No runs yet.", None));
        }
        rows.scroll().size_full().child(body).into_any_element()
    }

    /// Open on Relays: the page shows the relay, or the run `run`, as the
    /// Relays page's own reveal does; a draft open there stays.
    fn open_on_relays(
        &self,
        t: &Theme,
        node: &str,
        slug: &str,
        run: Option<&str>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let (node, slug, run) = (node.to_owned(), slug.to_owned(), run.map(str::to_owned));
        kit::button(t, "relays-panel-open", "Open on Relays", Kind::Quiet)
            .debug_selector(|| "relays-panel-open".into())
            .on_click(cx.listener(move |panel, _, _, cx| {
                let Some(page) = panel.page.upgrade() else {
                    return;
                };
                let wanted = match &run {
                    Some(run) => Wanted {
                        what: "run".into(),
                        id: run.clone(),
                        node: Some(NodeId(node.clone())),
                        part: None,
                    },
                    None => Wanted {
                        what: "relay".into(),
                        id: slug.clone(),
                        node: Some(NodeId(node.clone())),
                        part: None,
                    },
                };
                page.update(cx, |page, cx| {
                    page.host.show(cx);
                    page.wanted = Some(wanted);
                    page.resolve_wanted(cx);
                });
            }))
    }

    fn render_run(
        &mut self,
        t: &Theme,
        node: &str,
        id: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(page) = self.page.upgrade() else {
            return div().into_any_element();
        };
        let now = time::OffsetDateTime::now_utc();
        let feed = page.read(cx).state.nodes.get(node);
        let unread = feed.and_then(|feed| feed.run_unread(id));
        let Some(run) = feed.and_then(|feed| feed.runs.get(id)).cloned() else {
            if let Some(why) = unread {
                return unread_words(t, vec![why])
                    .map_or_else(|| div().into_any_element(), |d| d.into_any_element());
            }
            return pane::empty(t, "Reading the run…", None).into_any_element();
        };
        self.read_frozen(node.to_owned(), id.to_owned(), cx);
        if !run.r#final && !self.ticking {
            // Its clock moves while it runs: one redraw a second.
            self.ticking = true;
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(1))
                    .await;
                let _ = this.update(cx, |panel, cx| {
                    panel.ticking = false;
                    cx.notify()
                });
            })
            .detach();
        }
        let relay_title = page
            .read(cx)
            .state
            .nodes
            .get(node)
            .map(|feed| relay_title(feed, &run.relay_slug))
            .unwrap_or_else(|| run.relay_slug.clone());
        let colour = state_colour(t, &run);
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(size::HEAD_GAP))
            .px(px(size::ROW_PAD))
            .py(px(size::ROW_INSET));
        if let Some(why) = unread {
            // What follows is the run as it was last read.
            body = body.child(unread_line(t, 0, why));
        }
        // Where it stands, how long, and the way deeper.
        let mut acts = div().flex().items_center().gap(px(size::HEAD_GAP));
        if run.status == "failed" || run.status == "canceled" {
            let (n, s) = (node.to_owned(), run.relay_slug.clone());
            let again = (
                run.input_card_id.clone(),
                run.inputs
                    .iter()
                    .map(|value| (value.name.clone(), value.value.clone()))
                    .collect::<Vec<_>>(),
            );
            acts = acts.child(
                kit::button(t, "relays-panel-again", "Run again", Kind::Quiet)
                    .debug_selector(|| "relays-panel-again".into())
                    .on_popup_click(popup::to_page(
                        cx.entity().downgrade(),
                        move |panel, spot, _, cx| {
                            panel.start(n.clone(), s.clone(), Some(again.clone()), spot, cx)
                        },
                    )),
            );
        }
        acts = acts.child(self.open_on_relays(t, node, &run.relay_slug, Some(id), cx));
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(px(size::HEAD_GAP))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(size::HEAD_GAP))
                        .child(pane::meta(
                            t,
                            words::state_word(&run.status).to_owned(),
                            Some(colour),
                        ))
                        .child(
                            pane::cell(format!(
                                "{} · {}",
                                with_version(&relay_title, run.relay_rev),
                                words::run_span(&run, now)
                            ))
                            .text_size(px(size::SMALL))
                            .text_color(t.dim),
                        ),
                )
                .child(acts),
        );
        body = body.child(
            div()
                .text_size(px(size::SMALL))
                .text_color(t.dim)
                .child(format!(
                    "started {} by {}",
                    words::short_time(&run.started_at, now),
                    words::actor_label(&run.started_by)
                )),
        );
        // What it was given.
        let input = if self.input_whole {
            run.inputs
                .iter()
                .map(|i| format!("{}: {}", i.name, i.value))
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            words::input_excerpt(&run)
        };
        // "more" only where there is more: several inputs, several lines,
        // or a line longer than the panel shows at its usual width.
        let longer = run.inputs.len() > 1
            || run
                .inputs
                .iter()
                .any(|i| i.value.contains('\n') || i.value.chars().count() > 56);
        if !input.trim().is_empty() {
            let whole = self.input_whole;
            body = body.child(
                div()
                    .debug_selector(|| "relays-panel-input".into())
                    .flex()
                    .items_start()
                    .gap(px(size::HEAD_GAP))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(t.text2)
                            .when(!whole, |d| d.truncate())
                            .child(input),
                    )
                    .when(longer, |d| {
                        d.child(
                            kit::fold(t, "relays-panel-input-fold", whole)
                                .debug_selector(|| "relays-panel-input-fold".into())
                                .flex_none()
                                .on_click(cx.listener(|panel, _, _, cx| {
                                    panel.input_whole = !panel.input_whole;
                                    cx.notify();
                                })),
                        )
                    }),
            );
        }
        // Why it stopped, or what holds it, once, first.
        if (!run.r#final || run.status == "failed")
            && let Some(why) = stop_reason(&run)
        {
            let blocked = run.status == "blocked";
            let edge = if blocked { t.needs } else { t.error };
            let mut card = div()
                .debug_selector(|| "relays-panel-why".into())
                .flex()
                .flex_col()
                .gap(px(size::HEAD_GAP))
                .p(px(size::ROW_PAD))
                .rounded(px(size::RADIUS))
                .border_1()
                .border_color(edge)
                .bg(edge.opacity(0.08))
                .child(ahjo_app_kit::widgets::select::label(
                    "relays-panel-why-text",
                    why.clone(),
                ));
            // The usual way on, as the Relays page offers it first.
            let offer = blocked
                .then(|| {
                    super::run_view::resume_offers(&run.resume_policy, &run.block_code, &why)
                        .into_iter()
                        .next()
                })
                .flatten();
            if let Some((_, label, command)) = offer {
                let resuming = self.resuming.as_deref() == Some(id);
                let (n, r) = (node.to_owned(), run.run_id.clone());
                card = card.child(
                    div().flex().child(
                        kit::button(
                            t,
                            "relays-panel-resume",
                            if resuming { "Resuming…" } else { label },
                            Kind::Primary,
                        )
                        .debug_selector(|| "relays-panel-resume".into())
                        .on_click(cx.listener(move |panel, _, _, cx| {
                            let command = RunResume {
                                run: r.clone(),
                                ..command.clone()
                            };
                            panel.resume(n.clone(), command, cx)
                        })),
                    ),
                );
            }
            body = body.child(card);
        }
        if let Some(error) = &self.error {
            body = body.child(div().text_color(t.error).child(error.clone()));
        }
        // Its steps in the order it meets them.
        match self.frozen.get(&(node.to_owned(), id.to_owned())) {
            Some(Ok(relay)) => {
                let lines = model::step_lines(relay, &run);
                let host = page.read(cx).host.clone();
                let mut steps = div().flex().flex_col().pt(px(size::ROW_INSET));
                for line in &lines {
                    steps = steps.child(step_line(t, line, &run, node, &host));
                }
                body = body.child(steps);
            }
            Some(Err(why)) => {
                let key = (node.to_owned(), id.to_owned());
                body = body.child(
                    div()
                        .debug_selector(|| "relays-panel-steps-error".into())
                        .flex()
                        .flex_col()
                        .gap(px(size::HEAD_GAP))
                        .child(div().text_color(t.error).child(
                            ahjo_app_kit::widgets::select::label(
                                "relays-panel-steps-why",
                                format!("This run's steps could not be read: {why}"),
                            ),
                        ))
                        .child(
                            div().flex().child(
                                pane::act(t, "relays-panel-steps-retry", "Try again")
                                    .debug_selector(|| "relays-panel-steps-retry".into())
                                    .on_click(cx.listener(move |panel, _, _, cx| {
                                        panel.frozen.forget(&key);
                                        cx.notify();
                                    })),
                            ),
                        ),
                )
            }
            None => {}
        }
        // What came out, an ask on Desk first.
        if !run.outputs.is_empty() || !run.desk_asks.is_empty() {
            let mut out = pane::section(t, "Output")
                .pt(px(size::ROW_INSET))
                .children(super::run_view::desk_asks(t, "relays-panel", &run));
            let frozen = self
                .frozen
                .get(&(node.to_owned(), id.to_owned()))
                .and_then(|r| r.as_ref().ok());
            for (i, o) in run.outputs.iter().enumerate() {
                let from = frozen
                    .map(|m| m.card_name(&o.card_id).to_owned())
                    .unwrap_or_else(|| o.card_id.clone());
                let text = words::output_excerpt(o);
                let links: Vec<std::ops::Range<usize>> = ahjo_app_kit::text::paths::find(&text)
                    .into_iter()
                    .map(|p| p.range)
                    .collect();
                let (host, node_id, paths) = (
                    page.read(cx).host.clone(),
                    NodeId(node.to_owned()),
                    links
                        .iter()
                        .map(|r| text[r.clone()].to_owned())
                        .collect::<Vec<_>>(),
                );
                out = out.child(
                    div()
                        .flex()
                        .flex_col()
                        .py(px(size::ROW_INSET))
                        .child(
                            div()
                                .flex()
                                .gap(px(size::HEAD_GAP))
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.text)
                                        .child(o.name.clone()),
                                )
                                .child(pane::meta(
                                    t,
                                    if o.attempt > 1 {
                                        format!("{from} · attempt {}", o.attempt)
                                    } else {
                                        from
                                    },
                                    None,
                                )),
                        )
                        .child(kit::linked_text(
                            t,
                            ("relays-panel-output", i),
                            text,
                            links,
                            t.text2,
                            move |at, _, cx| {
                                if let Some(path) = paths.get(at) {
                                    let _ = host.ask(
                                        ahjo_app_kit::Ask::Reveal {
                                            what: "file".into(),
                                            id: path.clone(),
                                            node: Some(node_id.clone()),
                                            part: None,
                                            beside: true,
                                        },
                                        cx,
                                    );
                                }
                            },
                        )),
                );
            }
            body = body.child(out);
        }
        pane::scroll("relays-panel-run")
            .size_full()
            .child(body)
            .into_any_element()
    }

    fn resume(&mut self, node: String, command: RunResume, cx: &mut Context<Self>) {
        if self.resuming.is_some() {
            return;
        }
        let Some(page) = self.page.upgrade() else {
            return;
        };
        self.resuming = Some(command.run.clone());
        self.error = None;
        let host = page.read(cx).host.clone();
        let asked = host.call(NodeId(node), command, cx);
        cx.spawn(async move |this, cx| {
            let result = asked.await;
            let _ = this.update(cx, |panel, cx| {
                panel.resuming = None;
                if let Err(error) = result {
                    panel.error = Some(error.message);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Start pressed on relay `slug`, or Run again with a run's input card
    /// and values: the relay is read as it stands on its node, then the
    /// panel's start form opens against what was pressed.
    fn start(
        &mut self,
        node: String,
        slug: String,
        again: Option<(String, Vec<(String, String)>)>,
        spot: Spot,
        cx: &mut Context<Self>,
    ) {
        // A second press while the relay is read, or while a start's
        // outcome is unknown, starts nothing more.
        if self.reading_start || self.start.read(cx).uncertain() {
            return;
        }
        // An open form with something typed in it is not replaced.
        if self.start.read(cx).unsaved(cx).is_some() {
            self.start.update(cx, |form, cx| {
                form.say("Start or cancel this first.".into(), cx)
            });
            return;
        }
        let Some(page) = self.page.upgrade() else {
            return;
        };
        self.reading_start = true;
        self.error = None;
        let host = page.read(cx).host.clone();
        let reading = super::read_definition(&host, NodeId(node.clone()), slug.clone(), cx);
        let listing = host.call(
            NodeId(node.clone()),
            ahjo_relays_contract::commands::RelayRepositories {},
            cx,
        );
        let weak_page = self.page.clone();
        cx.spawn(async move |this, cx| {
            let read = reading.await;
            let repositories = listing.await.ok().map(|l| l.repositories);
            let _ = this.update(cx, |panel, cx| {
                panel.reading_start = false;
                // Put away meanwhile: the form would open where the panel
                // was and take the keyboard from the page.
                if !panel.showing(cx) {
                    return;
                }
                let definition = match read {
                    Ok(definition) => definition,
                    Err(error) => {
                        panel.error = Some(error.message);
                        cx.notify();
                        return;
                    }
                };
                let inputs = &definition.relay.input_cards;
                let card = again
                    .as_ref()
                    .map(|(card, _)| card)
                    .filter(|card| inputs.iter().any(|c| &c.id == *card))
                    .or(inputs.first().map(|c| &c.id))
                    .cloned();
                let Some(card) = card else {
                    panel.error = Some("This relay has no input card.".into());
                    cx.notify();
                    return;
                };
                let runs = weak_page
                    .upgrade()
                    .and_then(|page| {
                        let feed = page.read(cx).state.nodes.get(&node)?;
                        Some(feed.runs.values().cloned().collect())
                    })
                    .unwrap_or_default();
                // The relay's version as the page hears it now, so a
                // change made while the form is open is caught.
                let (rev_page, rev_node, rev_slug) =
                    (weak_page.clone(), node.clone(), slug.clone());
                let rev_read = definition.relay.rev;
                let ask = StartAsk {
                    node,
                    slug,
                    relay: definition.relay,
                    etag: definition.etag,
                    from: StartFrom::Input(card),
                    runs,
                    repositories,
                    rev_now: std::rc::Rc::new(move |cx| {
                        let page = rev_page.upgrade()?;
                        let feed = page.read(cx).state.nodes.get(&rev_node)?;
                        feed.relays
                            .as_ref()?
                            .iter()
                            .find(|l| l.slug == rev_slug)?
                            .rev
                            // A list behind the relay as read is not a
                            // change; one ahead of it is.
                            .map(|rev| rev.max(rev_read))
                    }),
                };
                panel.start.update(cx, |form, cx| {
                    // An open form, empty or answered, gives way to this one
                    // where it was pressed.
                    if form.unsaved(cx).is_none() {
                        form.close(cx);
                    }
                    form.prepare(ask, StartAt::Spot(spot), cx);
                    if let Some((_, values)) = &again {
                        form.fill(values, "", cx);
                    }
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// What the header says: the find over the list, else the view's title.
    fn head_view(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx).clone();
        let Some(page) = self.page.upgrade() else {
            return div().into_any_element();
        };
        let store = &page.read(cx).state;
        match self.trail.now().clone() {
            View::List => div()
                .flex_1()
                .min_w_0()
                .debug_selector(|| "relays-panel-find".into())
                .child(self.find.clone())
                .into_any_element(),
            View::Relay { node, slug } => {
                let feed = store.nodes.get(&node);
                let rev = feed
                    .and_then(|f| f.relays.as_ref())
                    .and_then(|r| r.iter().find(|l| l.slug == slug))
                    .and_then(|l| l.rev)
                    .unwrap_or(1);
                let title = feed.map_or(slug.clone(), |f| relay_title(f, &slug));
                pane::title(&t, with_version(&title, rev)).into_any_element()
            }
            View::Run { node, run } => {
                let title = store
                    .nodes
                    .get(&node)
                    .and_then(|feed| {
                        let r = feed.runs.get(&run)?;
                        let n = model::numbers(feed).get(&run).copied().unwrap_or(1);
                        Some(run_title(n, r))
                    })
                    .unwrap_or_else(|| "Run".into());
                pane::title(&t, title).into_any_element()
            }
        }
    }

    fn key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.modifiers.modified() {
            return;
        }
        let order: Vec<Key> = match self.trail.now() {
            View::List => return,
            View::Relay { node, slug } => self
                .page
                .upgrade()
                .and_then(|p| {
                    let feed = p.read(cx).state.nodes.get(node)?;
                    Some(
                        model::runs_of(feed, slug)
                            .into_iter()
                            .map(|r| Key::Run(node.clone(), r.run_id.clone()))
                            .collect(),
                    )
                })
                .unwrap_or_default(),
            View::Run { .. } => Vec::new(),
        };
        match self.lit.key(&order, &e.keystroke.key) {
            Some(Keyed::Took(key)) => self.open(key.view(), window, cx),
            Some(Keyed::Lit) => cx.notify(),
            None => return,
        }
        cx.stop_propagation();
    }
}

/// What a node could not read, where the panel shows it.
fn unread_words(t: &Theme, errors: Vec<String>) -> Option<Div> {
    if errors.is_empty() {
        return None;
    }
    let lines = errors.into_iter().enumerate();
    Some(
        div()
            .flex()
            .flex_col()
            .gap(px(size::HEAD_GAP))
            .px(px(size::ROW_PAD))
            .py(px(size::ROW_INSET))
            .children(lines.map(|(i, why)| unread_line(t, i, why))),
    )
}

fn unread_line(t: &Theme, i: usize, why: String) -> Div {
    div()
        .debug_selector(|| "relays-panel-unread".into())
        .text_color(t.error)
        .child(ahjo_app_kit::widgets::select::label(
            ("relays-panel-unread-why", i),
            why,
        ))
}

impl Render for RelaysPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        // A run or relay gone from its node leaves the trail.
        if let Some(page) = self.page.upgrade() {
            let store = &page.read(cx).state;
            let is_here = |node: &str, run: &str| {
                let feed = store.nodes.get(node);
                feed.is_some_and(|feed| feed.runs.contains_key(run))
            };
            let trail = &self.trail;
            self.unheard
                .retain(|(node, run)| trail.holds_run(node, run) && !is_here(node, run));
            self.trail.keep(|v| match v {
                View::List => true,
                View::Relay { node, slug } => store
                    .nodes
                    .get(node)
                    .and_then(|f| f.relays.as_ref())
                    .is_none_or(|r| r.iter().any(|l| &l.slug == slug)),
                View::Run { node, run } => {
                    let is_read = store.nodes.get(node).is_some_and(|f| f.runs_read);
                    !is_read
                        || is_here(node, run)
                        || self.unheard.contains(&(node.clone(), run.clone()))
                }
            });
        }
        let content = match self.trail.now().clone() {
            View::List => self.render_list(&t, cx),
            View::Relay { node, slug } => self.render_relay(&t, &node, &slug, cx),
            View::Run { node, run } => self.render_run(&t, &node, &run, cx),
        };
        div()
            .id("relays-panel")
            .debug_selector(|| "relays-panel".into())
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .size_full()
            .flex()
            .flex_col()
            .child(content)
    }
}

impl ahjo_app_kit::panel::PanelView for RelaysPanel {
    fn label(&self, _: &gpui::App) -> gpui::SharedString {
        "Relays".into()
    }
    fn kept(&self, _: &gpui::App) -> Option<ahjo_app_kit::panel::Kept> {
        let place = match self.trail.now() {
            View::List => None,
            View::Relay { node, slug } => Some(format!("relay/{node}/{slug}")),
            View::Run { node, run } => Some(format!("run/{node}/{run}")),
        };
        Some(ahjo_app_kit::panel::Kept::new(PANEL).at(place))
    }
    fn head(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.head_view(cx)
    }
    fn can_go_back(&self, _: &gpui::App) -> bool {
        self.trail.can_go_back()
    }
    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.trail.back();
        self.after_move(window, cx);
    }
    fn focus(&self, cx: &gpui::App) -> Option<FocusHandle> {
        Some(self.entry_focus(cx))
    }
}

impl RelaysPage {
    /// Ctrl+Shift+R: the Relays panel beside the page shown, the keyboard in
    /// it, at the view it showed last; or put away when it shows.
    pub(super) fn toggle_relays_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.host.panel_has_keys(PANEL, window, cx) {
            self.host.put_panel_away(cx);
            return;
        }
        let focus = self.show_relays_panel(window, cx).read(cx).entry_focus(cx);
        window.focus(&focus, cx);
    }

    /// The Relays tab shows again after a restart, at `place` as
    /// [`ahjo_app_kit::panel::PanelView::kept`] told it.
    pub(super) fn reopen_relays_panel(
        &mut self,
        place: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = self.show_relays_panel(window, cx);
        let mut words = place.unwrap_or_default().splitn(3, '/');
        let (Some(kind), Some(node), Some(name)) = (words.next(), words.next(), words.next())
        else {
            return;
        };
        let (node, name) = (node.to_owned(), name.to_owned());
        let view = match kind {
            "relay" => View::Relay { node, slug: name },
            _ => View::Run { node, run: name },
        };
        panel.update(cx, |panel, cx| {
            // What was asked for since has it at another view already.
            if *panel.trail.now() != View::List {
                return;
            }
            let in_find = panel.find.read(cx).focus_handle(cx).is_focused(window);
            panel.trail.open(view);
            if in_find {
                window.focus(&panel.entry_focus(cx), cx);
            }
            cx.notify();
        });
    }

    /// The Relays tab shows, at the view it showed last.
    pub(super) fn show_relays_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<RelaysPanel> {
        let page = cx.entity();
        let host = self.host.clone();
        let panel = self
            .relays_panel
            .get_or_insert_with(|| cx.new(|cx| RelaysPanel::new(&page, host, window, cx)))
            .clone();
        panel.update(cx, |panel, _| panel.frozen.forget_failed(None));
        self.host
            .show_panel(ahjo_app_kit::panel::Panel::new(PANEL, panel.clone()), cx);
        panel
    }
}

/// The relay's title on its node, or its name when it has none.
fn relay_title(feed: &crate::store::Feed, slug: &str) -> String {
    feed.relays
        .iter()
        .flatten()
        .find(|l| l.slug == slug)
        .map(|l| l.title.trim())
        .filter(|t| !t.is_empty())
        .map_or_else(|| slug.to_owned(), str::to_owned)
}

/// A title with its version, which version 1 needs not say.
fn with_version(title: &str, rev: i64) -> String {
    if rev > 1 {
        format!("{title} v{rev}")
    } else {
        title.to_owned()
    }
}

fn card_colour(t: &Theme, state: Option<CardState>) -> Hsla {
    match state {
        Some(CardState::Running) => t.running,
        Some(CardState::Done) => t.done,
        Some(CardState::Failed) => t.error,
        Some(CardState::Blocked | CardState::Waiting) => t.needs,
        Some(CardState::Canceled) | None => t.dim,
    }
}

/// Why a run stopped or what holds it, in plain words.
fn stop_reason(run: &Run) -> Option<String> {
    run_state::points(run)
        .into_iter()
        .find(|p| !p.reason.is_empty())
        .map(|p| p.reason)
}

fn card(
    t: &Theme,
    node: &str,
    run: &Run,
    numbers: &std::collections::BTreeMap<String, usize>,
    relay: Option<String>,
    names: Option<&Relay>,
    now: time::OffsetDateTime,
) -> Card {
    let number = numbers.get(&run.run_id).copied().unwrap_or(1);
    let told = RunSummary::of(t, run, number, names, now);
    Card {
        key: Key::Run(node.to_owned(), run.run_id.clone()),
        told: match relay {
            Some(title) => told.in_relay(title),
            None => told,
        },
    }
}

fn run_card(t: &Theme, rows: &ahjo_app_kit::widgets::pick::Rows<Key>, c: &Card) -> AnyElement {
    let selector = match &c.key {
        Key::Run(_, run) => format!("relays-panel-run-{run}"),
        Key::Relay(..) => String::new(),
    };
    pane::tile(t, c.told.asks)
        .mx(px(size::ROW_INSET))
        .mb(px(size::ROW_INSET))
        .child(
            rows.row(c.key.clone())
                .debug_selector(move || selector)
                .mx_0()
                .px(px(size::ROW_PAD))
                .py(px(size::ROW_INSET))
                .child(c.told.lines(t)),
        )
        .into_any_element()
}

fn step_line(t: &Theme, line: &StepLine, run: &Run, node: &str, host: &Host) -> AnyElement {
    let colour = card_colour(t, line.state);
    let running = line.state == Some(CardState::Running);
    let selector = format!("relays-panel-step-{}", line.id);
    let mut chips = div().flex().gap(px(size::RADIUS));
    for n in 1..=line.attempts {
        let last = n == line.attempts;
        chips = chips.child(
            div()
                .px(px(size::RADIUS))
                .rounded(px(size::RADIUS_SMALL))
                .border_1()
                .border_color(if last { colour } else { t.divider })
                .text_size(px(size::TINY))
                .text_color(if last { colour } else { t.dim })
                .child(n.to_string()),
        );
    }
    let note = if running {
        run_state::seat_note(&run.events, &line.id)
    } else {
        None
    };
    // Peek: the seat's session over the page, as the Relays page offers it.
    let peek = line.session.clone().map(|(seat_node, session)| {
        let host = host.clone();
        let at = if seat_node.is_empty() {
            node.to_owned()
        } else {
            seat_node
        };
        let selector = format!("relays-panel-peek-{}", line.id);
        pane::act(t, SharedString::from(selector.clone()), "Peek")
            .debug_selector(move || selector.clone())
            .tooltip(kit::tip("Peek at this step's session"))
            .on_click(move |_, _, cx| {
                if let Err(error) = host.ask(
                    ahjo_app_kit::Ask::Reveal {
                        what: "session".into(),
                        id: session.clone(),
                        node: Some(NodeId(at.clone())),
                        part: None,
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
            })
    });
    div()
        .debug_selector(move || selector)
        .flex()
        .flex_col()
        .px(px(size::ROW_PAD))
        .py(px(size::ROW_INSET))
        .rounded(px(size::RADIUS))
        .when(running, |d| {
            d.border_1()
                .border_color(t.running)
                .bg(t.running.opacity(0.08))
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(size::HEAD_GAP))
                .child(marker(t, line, colour))
                .child(
                    pane::cell(line.title.clone()).text_color(if line.state.is_some() {
                        t.text
                    } else {
                        t.dim
                    }),
                )
                .child(chips)
                .when_some(peek, |d, peek| d.child(peek)),
        )
        .when_some(line.sent_back.clone(), |d, (attempt, why)| {
            let why = if why.trim().is_empty() {
                format!("attempt {attempt} sent back")
            } else {
                format!("attempt {attempt} sent back: “{}”", why.trim())
            };
            d.child(
                div()
                    .text_size(px(size::SMALL))
                    .text_color(t.text2)
                    .child(why),
            )
        })
        .when(line.sent_back.is_none(), |d| {
            d.when_some(line.back_to.clone(), |d, back| {
                d.child(pane::meta(t, format!("fails back to {back}"), None))
            })
        })
        .when_some(note, |d, note| {
            d.child(div().text_color(t.text2).child(note))
        })
        .into_any_element()
}

/// A step's mark, a rounded square; a gate's, a portcullis: a square with
/// bars. Filled once the run has reached it.
fn marker(t: &Theme, line: &StepLine, colour: Hsla) -> Div {
    let reached = line.state.is_some();
    let mark = div()
        .flex_none()
        .size(px(size::DOT * 1.5))
        .border_1()
        .border_color(colour)
        .when(reached, |d| d.bg(colour.opacity(0.3)));
    if !line.gate {
        return mark.rounded(px(size::RADIUS_SMALL));
    }
    let bar = || div().w(px(1.)).h_full().bg(colour);
    mark.flex()
        .justify_around()
        .child(bar())
        .child(bar())
        .when(!reached, |d| d.border_color(t.dim))
}

fn take<T>(items: Vec<T>, keep: &[usize]) -> Vec<T> {
    let mut slots: Vec<Option<T>> = items.into_iter().map(Some).collect();
    keep.iter()
        .filter_map(|&i| slots.get_mut(i)?.take())
        .collect()
}
