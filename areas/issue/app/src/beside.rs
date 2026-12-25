//! Items in the window's panel, beside any page, each in a tab of its own:
//! one a terminal, the panel's list or another item names shows as the
//! page's board has it while that holds the item; else it is read from its
//! node with its family's titles. One merely clicked gives its tab to the
//! next, until it is written on or kept.
use crate::Issue;
use crate::drafts::Said;
use crate::store::issue::{Board, Row};
use crate::view::Place;
use ahjo_app_kit::Host;
use ahjo_app_kit::theme::{FAMILY, theme};
use ahjo_app_kit::widgets::pane;
use ahjo_core::NodeId;
use ahjo_issue_contract::{
    Item, ProjectView, Snapshot, StoreView,
    commands::{IssueAnswer, ShowIssue},
};
use gpui::{
    AnyWindowHandle, App, AppContext, Context, Entity, EventEmitter, FocusHandle, IntoElement,
    Render, WeakEntity, Window, div, prelude::*,
};
use std::rc::Rc;

#[cfg(test)]
mod tests;

/// An item by its reference, or the id it was named by, and its node.
type At = (String, NodeId);

/// The name in the panel of item `id` of `node`.
fn content(id: &str, node: &NodeId) -> String {
    format!("item/{node}/{id}")
}

/// The item whose name in the panel is `name`.
pub(crate) fn named(name: &str) -> Option<At> {
    let (node, id) = name.strip_prefix("item/")?.split_once('/')?;
    Some((id.to_owned(), NodeId(node.to_owned())))
}

/// How an item opens in the panel; merely clicked, unless said otherwise.
#[derive(Default)]
pub(crate) struct Opening {
    /// Its tab is kept: the next one clicked does not take it.
    pub keep: bool,
    /// The keyboard goes to it.
    pub focus: bool,
    /// The items it was reached through, for Back; none said, the tab it
    /// has keeps its own.
    pub trail: Option<Vec<At>>,
}

/// Another item, by its reference and node, was reached from the one in a
/// tab.
pub(crate) struct Reached(pub String, pub Option<String>);
impl EventEmitter<Reached> for Issue {}

/// A file its text names is about to open.
pub(crate) struct OpensFile;
impl EventEmitter<OpensFile> for Issue {}

pub(crate) struct Card {
    /// The page that opened it, which opens what is reached from it.
    page: WeakEntity<Issue>,
    /// Its content's name in the panel.
    name: String,
    at: At,
    trail: Vec<At>,
    work: Entity<Issue>,
    error: Option<(String, bool)>,
    loading: bool,
    /// Read alone, with what the page knew of the node's projects: the
    /// page's board does not hold it. It is read again when a change is made
    /// to it here.
    alone: Option<Vec<ProjectView>>,
    is_stale: bool,
    /// The page's board as last looked at.
    looked: Option<Rc<Board>>,
    /// The reads asked for: only the last one's answer counts.
    asked: usize,
    window: AnyWindowHandle,
}

impl Card {
    /// What the card says while it has no item to show.
    fn words(&self) -> Option<(&'static str, &'static str)> {
        match &self.error {
            Some((_, true)) => Some(("issue-beside-not-found", "Item not found")),
            Some((_, false)) => Some(("issue-beside-failed", "Could not read item")),
            None if self.loading => Some(("issue-beside-loading", "Reading item…")),
            None => None,
        }
    }

    fn row<'a>(&self, cx: &'a App) -> Option<&'a Row> {
        let work = self.work.read(cx);
        work.shown_row().map(|row| &work.board.rows[row])
    }

    /// Whether it holds the item at `at`, whose reference is `reference`
    /// where the page knows it. An id two of the node's projects have names
    /// neither, so another item's id is no match: once that is read,
    /// [`Issue::one_tab_each`] sees whether they are one.
    fn holds(&self, at: &At, reference: Option<&str>, cx: &App) -> bool {
        let is_named = |r: &Row| r.reference == at.0 || Some(r.reference.as_str()) == reference;
        self.at.1 == at.1 && (self.at.0 == at.0 || self.row(cx).is_some_and(is_named))
    }

    fn focus_of(&self, cx: &App) -> FocusHandle {
        self.work.read(cx).focus.clone()
    }

    /// One written on or changed is kept, whether or not that is saved yet.
    fn keep_if_written(&self, cx: &mut Context<Self>) {
        let Some(reference) = self.row(cx).map(|r| r.reference.clone()) else {
            return;
        };
        let work = self.work.read(cx);
        let drafts = work.drafts.read(cx);
        if drafts.is_unsaved(&reference) || drafts.is_changing(&reference) {
            work.host.clone().keep_panel(&self.name, cx);
        }
    }

    /// Opens the item at `at` as one reached from this one, or back from it.
    fn open(&self, at: At, trail: Vec<At>, window: &mut Window, cx: &mut Context<Self>) {
        let opening = Opening {
            focus: true,
            trail: Some(trail),
            ..Opening::default()
        };
        let page = self.page.clone();
        // The page looks through the open ones, this one too.
        window.defer(cx, move |window, cx| {
            let _ = page.update(cx, |page, cx| {
                page.open_beside(at.0, Some(at.1), opening, window, cx)
            });
        });
    }

    /// Shows the item as the page's board has it, once that holds it; one
    /// that left the board is read from its node.
    fn follow(&mut self, page: &Entity<Issue>, cx: &mut Context<Self>) {
        let page = page.read(cx);
        let is_same = self
            .looked
            .as_ref()
            .is_some_and(|b| Rc::ptr_eq(b, &page.board));
        let stands = &self.work.read(cx).stands;
        if is_same && (self.alone.is_some() || Rc::ptr_eq(stands, &page.stands)) {
            return;
        }
        self.looked = Some(page.board.clone());
        let shown = self.row(cx).map(|r| r.reference.clone());
        let id = shown.as_deref().unwrap_or(&self.at.0);
        let Some(row) = page.find_on(id, Some(self.at.1.as_str())) else {
            if self.alone.is_none() {
                self.alone = Some(page.projects_known(&self.at.1));
                self.is_stale = true;
                cx.notify();
            }
            return;
        };
        let (board, snapshots) = (page.board.clone(), page.snapshots.clone());
        let (stands, live) = (page.stands.clone(), page.live.clone());
        let is_new = self.alone.take().is_some() || shown.is_none();
        self.error = None;
        self.loading = false;
        self.is_stale = false;
        self.work.update(cx, |w, cx| {
            w.board = board;
            w.snapshots = snapshots;
            w.stands = stands;
            w.live = live;
            if is_new {
                w.answered = None;
                w.card_line = None;
                // What is live comes with the page's own reading of it.
                w.select(row, cx);
            }
            cx.notify();
        });
        if is_new {
            self.named(cx);
        }
    }

    /// What it holds is known now: it may stand in a tab already, and may
    /// have been written on.
    fn named(&self, cx: &mut Context<Self>) {
        self.keep_if_written(cx);
        let (page, name, window) = (self.page.clone(), self.name.clone(), self.window);
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                let _ = page.update(cx, |page, cx| page.one_tab_each(&name, window, cx));
            });
        });
    }
}

impl ahjo_app_kit::panel::PanelView for Card {
    fn label(&self, cx: &App) -> gpui::SharedString {
        match self.row(cx) {
            Some(row) => row.title.clone().into(),
            None => self.at.0.clone().into(),
        }
    }
    fn kept(&self, cx: &App) -> Option<ahjo_app_kit::panel::Kept> {
        let reference = self.row(cx).map_or(&self.at.0, |row| &row.reference);
        let name = content(reference, &self.at.1);
        Some(ahjo_app_kit::panel::Kept::new(name).on(self.at.1.clone()))
    }
    fn head(&mut self, _: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx).clone();
        let words = self.words();
        self.work.update(cx, |work, cx| match work.shown_row() {
            Some(row) => work
                .detail_head(&t, row, Place::Beside, cx)
                .into_any_element(),
            None => {
                let (selector, words) = words.unwrap_or(("issue-beside-none", ""));
                pane::title(&t, words)
                    .debug_selector(move || selector.into())
                    .into_any_element()
            }
        })
    }
    fn can_go_back(&self, _: &App) -> bool {
        !self.trail.is_empty()
    }
    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut trail = self.trail.clone();
        if let Some(at) = trail.pop() {
            self.open(at, trail, window, cx);
        }
    }
    fn focus(&self, cx: &App) -> Option<FocusHandle> {
        Some(self.focus_of(cx))
    }
}

impl Render for Card {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Read again once it is seen: tabs behind it read nothing.
        if std::mem::take(&mut self.is_stale) {
            self.read_alone(cx);
        }
        let t = theme(cx).clone();
        let detail = self.work.update(cx, |work, cx| {
            work.shown_row().map(|row| {
                work.take_in_hand(row, Place::Beside, window, cx);
                work.detail(&t, row, Place::Beside, cx)
            })
        });
        let words = self.words();
        div()
            .id("issue-beside")
            .debug_selector(|| "issue-beside".into())
            .track_focus(&self.focus_of(cx))
            // The page that shows it beside decides the width.
            .size_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .bg(t.surface)
            .font_family(FAMILY)
            .text_color(t.text)
            .when(words.is_some() && detail.is_none(), |d| {
                let error = self.error.clone().map(|(e, _)| e);
                let detail_error = error.clone();
                d.child(
                    pane::empty(&t, error.unwrap_or_default(), None)
                        .when_some(detail_error, |d, e| {
                            d.debug_selector(move || format!("issue-beside-error-{e}"))
                        }),
                )
            })
            .children(detail)
    }
}

impl Issue {
    /// Opens the item at `row` in the panel, the keyboard in it.
    pub(crate) fn open_row_beside(
        &mut self,
        row: usize,
        keep: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(r) = self.board.rows.get(row) else {
            return;
        };
        let (reference, node) = (r.reference.clone(), self.node_for_project(r.project));
        let opening = Opening {
            keep,
            focus: true,
            ..Opening::default()
        };
        self.open_beside(reference, node.map(NodeId), opening, window, cx);
    }

    /// Shows item `id` in the window's panel, beside the page that named
    /// it: in the tab it has, or in one of its own.
    pub(crate) fn open_beside(
        &mut self,
        id: String,
        node: Option<NodeId>,
        opening: Opening,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let node = node
            .or_else(|| self.host.nodes(cx).first().map(|n| n.id.clone()))
            .unwrap_or_else(|| NodeId(String::new()));
        let host = self.host.clone();
        let at = (id, node);
        let row = self.find_on(&at.0, Some(at.1.as_str()));
        let reference = row.map(|row| self.board.rows[row].reference.clone());
        self.cards.retain(|c| c.upgrade().is_some());
        let mut open = self.cards.iter().filter_map(|c| c.upgrade());
        if let Some(card) = open.find(|c| c.read(cx).holds(&at, reference.as_deref(), cx)) {
            let (name, focus) = (card.read(cx).name.clone(), card.read(cx).focus_of(cx));
            host.bring_panel(&name, cx);
            if opening.keep {
                host.keep_panel(&name, cx);
            }
            if opening.focus {
                window.focus(&focus, cx);
            }
            card.update(cx, |card, cx| {
                if opening.trail.is_some() {
                    card.trail = opening.trail.unwrap_or_default();
                }
                // Nothing but asking again tells how one off the board stands.
                if card.alone.is_some() && !card.loading {
                    card.read_alone(cx);
                }
                cx.notify();
            });
            return;
        }
        let page = cx.entity();
        let alone = row.is_none().then(|| self.projects_known(&at.1));
        let work = cx.new(|cx| {
            let mut work = Issue::new(host.clone(), window, cx);
            work.is_in_tab = true;
            work
        });
        let name = content(reference.as_ref().unwrap_or(&at.0), &at.1);
        let card = cx.new(|cx| {
            cx.observe(&work, |_, _, cx| cx.notify()).detach();
            cx.subscribe_in(
                &work,
                window,
                |card: &mut Card, _, to: &Reached, window, cx| {
                    let mut trail = card.trail.clone();
                    let from = card.row(cx).map(|r| r.reference.clone());
                    trail.push((from.unwrap_or(card.at.0.clone()), card.at.1.clone()));
                    let node = to.1.clone().map_or(card.at.1.clone(), NodeId);
                    card.open((to.0.clone(), node), trail, window, cx);
                },
            )
            .detach();
            // The user goes on reading it: the file opens next to it.
            cx.subscribe(&work, |card: &mut Card, work, _: &OpensFile, cx| {
                let host = work.read(cx).host.clone();
                host.keep_panel(&card.name, cx);
            })
            .detach();
            let drafts = work.read(cx).drafts.clone();
            cx.observe(&drafts, |card: &mut Card, _, cx| card.keep_if_written(cx))
                .detach();
            cx.subscribe(&drafts, |card: &mut Card, _, said, cx| {
                let (Said::Changed { reference, .. } | Said::Commented { reference, .. }) = said;
                if card.row(cx).is_some_and(|r| r.reference == *reference) {
                    let host = card.work.read(cx).host.clone();
                    host.keep_panel(&card.name, cx);
                    // No page reads this item again.
                    card.is_stale = card.alone.is_some();
                    cx.notify();
                }
            })
            .detach();
            // What the page reads later shows here too.
            cx.observe(&page, |card: &mut Card, page, cx| card.follow(&page, cx))
                .detach();
            Card {
                page: page.downgrade(),
                name: name.clone(),
                at,
                trail: opening.trail.unwrap_or_default(),
                work: work.clone(),
                error: None,
                loading: false,
                alone,
                is_stale: false,
                looked: Some(self.board.clone()),
                asked: 0,
                window: window.window_handle(),
            }
        });
        self.cards.push(card.downgrade());
        // The page's board holds the item: it shows now, family and all.
        if let Some(row) = row {
            let (board, snapshots) = (self.board.clone(), self.snapshots.clone());
            let (stands, live) = (self.stands.clone(), self.live.clone());
            work.update(cx, |w, cx| {
                w.board = board;
                w.snapshots = snapshots;
                w.stands = stands;
                w.live = live;
                w.read_live(cx);
                w.select(row, cx);
            });
        }
        let content = ahjo_app_kit::panel::Panel::new(&name, card.clone()).preview(!opening.keep);
        host.show_panel(content, cx);
        if opening.focus {
            let focus = card.read(cx).focus_of(cx);
            window.focus(&focus, cx);
        }
        card.update(cx, |card, cx| {
            card.keep_if_written(cx);
            if card.alone.is_some() {
                card.read_alone(cx);
            }
        });
    }

    /// Whatever the page knows of `node`'s projects, which names a GitHub
    /// item's checkout.
    fn projects_known(&self, node: &NodeId) -> Vec<ProjectView> {
        let known = self.snapshots.get(node.as_str());
        known.map(|s| s.projects.clone()).unwrap_or_default()
    }

    /// The tab `name`, opened by an id before its item was read, gives way
    /// to the one its item has.
    fn one_tab_each(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let open: Vec<_> = self.cards.iter().filter_map(|c| c.upgrade()).collect();
        let Some(card) = open.iter().find(|c| c.read(cx).name == name) else {
            return;
        };
        let read = card.read(cx);
        let Some(reference) = read.row(cx).map(|r| r.reference.clone()) else {
            return;
        };
        let is_twin = |c: &&Entity<Card>| {
            let c = c.read(cx);
            let is_item = c.row(cx).is_some_and(|r| r.reference == reference);
            c.name != name && c.at.1 == read.at.1 && is_item
        };
        let Some(twin) = open.iter().find(is_twin).cloned() else {
            return;
        };
        let (other, focus) = (twin.read(cx).name.clone(), twin.read(cx).focus_of(cx));
        let has_keys = read.focus_of(cx).contains_focused(window, cx);
        let trail = read.trail.clone();
        let host = self.host.clone();
        host.panel_gives_way(name, &other, cx);
        if has_keys {
            window.focus(&focus, cx);
        }
        twin.update(cx, |twin, cx| {
            if twin.trail.is_empty() {
                twin.trail = trail;
                cx.notify();
            }
        });
        // What the window last drew can hold it a while yet: closed, it is
        // no twin for the other to give way to.
        let closed = card.entity_id();
        self.cards.retain(|c| c.entity_id() != closed);
    }
}

impl Card {
    /// Reads the item from its node, with what the page knows of the
    /// node's projects; one shown already stays while it is read again.
    fn read_alone(&mut self, cx: &mut Context<Self>) {
        let mut projects = self.alone.clone().unwrap_or_default();
        let node = self.at.1.clone();
        let shown = self.row(cx).map(|r| r.reference.clone());
        let reference = shown.unwrap_or_else(|| self.at.0.clone());
        self.error = None;
        self.is_stale = false;
        self.loading = true;
        self.asked += 1;
        let asked = self.asked;
        let host: Host = self.work.read(cx).host.clone();
        let asked_for = ShowIssue {
            reference,
            full: None,
            limit: None,
        };
        let task = host.call(node.clone(), asked_for, cx);
        cx.spawn(async move |this, cx| {
            let result = task
                .await
                .and_then(IssueAnswer::whole)
                .map(|answer| (answer.shown, answer.standing))
                .map(|(shown, standing)| (shown.item, shown.line, shown.family, standing))
                .map_err(|error| (error.message, error.code == "not_found"));
            let _ = this.update(cx, |card, cx| {
                // Read again since, or the page's board holds it by now.
                if card.asked != asked || card.alone.is_none() {
                    return;
                }
                card.loading = false;
                match result {
                    // Not read is not gone: what shows stays.
                    Err((_, false)) if card.row(cx).is_some() => {}
                    Err(error) => {
                        card.work.update(cx, |w, _| w.board = Rc::default());
                        card.error = Some(error);
                    }
                    Ok((item, line, family, standing)) => {
                        let unread: Vec<ProjectView> = family_stores(family)
                            .into_iter()
                            .filter(|f| {
                                !projects.iter().any(|p| match (p, f) {
                                    (ProjectView::Beads(p), ProjectView::Beads(f)) => {
                                        p.folder == f.folder && p.items.is_some()
                                    }
                                    _ => false,
                                })
                            })
                            .collect();
                        projects.extend(unread);
                        let waits_on_user = card.page.upgrade().and_then(|page| {
                            let page = page.read(cx).snapshots.get(node.as_str())?;
                            page.waits_on_user.clone()
                        });
                        card.work.update(cx, |w, cx| {
                            w.board = Rc::new(Board::from_item(item, &projects));
                            // All rows in this board came from the answering node.
                            w.snapshots.insert(
                                node.to_string(),
                                std::sync::Arc::new(Snapshot {
                                    refreshed: 0,
                                    waits_on_user,
                                    projects: vec![
                                        ProjectView::Beads(StoreView::default());
                                        w.board.projects.len()
                                    ],
                                }),
                            );
                            let reference = w.board.rows[0].reference.clone();
                            w.answered = standing.map(|s| (reference.clone(), s));
                            w.card_line = Some((reference, line));
                            let board = w.board.clone();
                            w.drafts.update(cx, |d, _| d.board_read(&board));
                            w.restand();
                            w.read_live(cx);
                            w.select(0, cx);
                        });
                        card.named(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// The family's items as the stores that hold them, by the folder their
/// references name.
fn family_stores(family: Vec<Item>) -> Vec<ProjectView> {
    let mut stores: Vec<StoreView> = Vec::new();
    for item in family {
        let Some(folder) = item
            .reference
            .strip_prefix("bead:")
            .and_then(|r| r.split_once(':'))
            .and_then(|(_, r)| r.rsplit_once('#'))
            .map(|(f, _)| f.to_owned())
        else {
            continue;
        };
        match stores.iter_mut().find(|s| s.folder == folder) {
            Some(s) => s.items.get_or_insert_with(Vec::new).push(item),
            None => stores.push(StoreView {
                folder,
                items: Some(vec![item]),
                ..Default::default()
            }),
        }
    }
    stores.into_iter().map(ProjectView::Beads).collect()
}
