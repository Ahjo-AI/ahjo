//! An item in the window's panel, beside the page that named it (a
//! terminal's Bead id): from the board the page holds when it holds the
//! item, at once; else read from its node with its family's titles.
use crate::Issue;
use crate::drafts::Said;
use crate::store::issue::Board;
use crate::view::Place;
use ahjo_app_kit::theme::{FAMILY, theme};
use ahjo_app_kit::widgets::pane;
use ahjo_core::NodeId;
use ahjo_issue_contract::{Item, ProjectView, Snapshot, StoreView, commands::ShowIssue};
use gpui::{AppContext, Context, Entity, IntoElement, Render, Window, div, prelude::*};
use std::rc::Rc;

/// The item's content in the window's panel.
pub(crate) const CARD: &str = "item";

struct Card {
    work: Entity<Issue>,
    error: Option<(String, bool)>,
    loading: bool,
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
}

impl ahjo_app_kit::panel::PanelView for Card {
    fn label(&self, cx: &gpui::App) -> gpui::SharedString {
        let work = self.work.read(cx);
        match work.shown_row() {
            Some(row) => work.board.rows[row].title.clone().into(),
            None => "Issue".into(),
        }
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
    fn can_go_back(&self, cx: &gpui::App) -> bool {
        !self.work.read(cx).trail.is_empty()
    }
    fn go_back(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.work.update(cx, |work, cx| work.back(cx));
    }
}

impl Render for Card {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
    /// Shows item `id` in the window's panel, beside the page that named
    /// it.
    pub(crate) fn open_beside(
        &mut self,
        id: String,
        node: Option<NodeId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let node = node
            .or_else(|| self.host.nodes(cx).first().map(|n| n.id.clone()))
            .unwrap_or_else(|| NodeId(String::new()));
        let host = self.host.clone();
        let card_work = cx.new(|cx| Issue::new(host.clone(), window, cx));
        // The page's board holds the item: it shows now, family and all.
        if let Some(row) = self.find_on(&id, Some(node.as_str())) {
            let page = cx.entity();
            let (board, snapshots) = (self.board.clone(), self.snapshots.clone());
            let (stands, live) = (self.stands.clone(), self.live.clone());
            card_work.update(cx, |w, cx| {
                w.board = board;
                w.snapshots = snapshots;
                w.stands = stands;
                w.live = live;
                w.read_live(cx);
                w.select(row, cx);
            });
            let card = cx.new(|cx| {
                cx.observe(&card_work, |_, _, cx| cx.notify()).detach();
                // What the page reads later shows here too.
                cx.observe(&page, |card: &mut Card, page, cx| {
                    let page = page.read(cx);
                    let (board, stands) = (page.board.clone(), page.stands.clone());
                    let work = card.work.read(cx);
                    if Rc::ptr_eq(&board, &work.board) && Rc::ptr_eq(&stands, &work.stands) {
                        return;
                    }
                    let (snapshots, live) = (page.snapshots.clone(), page.live.clone());
                    card.work.update(cx, |w, cx| {
                        w.board = board;
                        w.stands = stands;
                        w.snapshots = snapshots;
                        w.live = live;
                        cx.notify();
                    });
                })
                .detach();
                Card {
                    work: card_work.clone(),
                    error: None,
                    loading: false,
                }
            });
            host.show_panel(ahjo_app_kit::panel::Panel::new(CARD, card), cx);
            return;
        }
        let card = cx.new(|cx| {
            cx.observe(&card_work, |_, _, cx| cx.notify()).detach();
            Card {
                work: card_work.clone(),
                error: None,
                loading: true,
            }
        });
        host.show_panel(ahjo_app_kit::panel::Panel::new(CARD, card.clone()), cx);
        // Whatever the page knows of the node's projects names a GitHub
        // item's checkout.
        let projects: Vec<ProjectView> = self
            .snapshots
            .get(node.as_str())
            .map(|s| s.projects.clone())
            .unwrap_or_default();
        card.update(cx, |card, cx| {
            // No page reads this item again: a change made here does.
            let drafts = card.work.read(cx).drafts.clone();
            let (at, from) = (node.clone(), projects.clone());
            cx.subscribe(&drafts, move |card: &mut Card, _, said, cx| {
                let (Said::Changed { reference, .. } | Said::Commented { reference, .. }) = said;
                if card.work.read(cx).is_in_hand(reference) {
                    card.read_alone(at.clone(), reference.clone(), from.clone(), cx);
                }
            })
            .detach();
            card.read_alone(node, id, projects, cx);
        });
    }
}

impl Card {
    /// Reads the item from its node, with what the page knows of the
    /// node's projects; one shown already stays while it is read again.
    fn read_alone(
        &mut self,
        node: NodeId,
        reference: String,
        mut projects: Vec<ProjectView>,
        cx: &mut Context<Self>,
    ) {
        let host = self.work.read(cx).host.clone();
        let task = host.call(node.clone(), ShowIssue { reference }, cx);
        cx.spawn(async move |this, cx| {
            let result = task
                .await
                .map(|answer| (answer.shown, answer.standing))
                .map(|(shown, standing)| (shown.item, shown.line, shown.family, standing))
                .map_err(|error| (error.message, error.code == "not_found"));
            let _ = this.update(cx, |card, cx| {
                card.loading = false;
                match result {
                    Err(_) if card.work.read(cx).shown_row().is_some() => {}
                    Err(error) => card.error = Some(error),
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
                        card.work.update(cx, |w, cx| {
                            w.board = Rc::new(Board::from_item(item, &projects));
                            // All rows in this board came from the answering node.
                            w.snapshots.insert(
                                node.to_string(),
                                std::sync::Arc::new(Snapshot {
                                    refreshed: 0,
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
