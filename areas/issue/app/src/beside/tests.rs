//! What an item's tab shows as the page's board comes, changes and goes,
//! and that an item has one tab. The panel is not drawn, so every tab here
//! is one out of sight until a test draws it.
use super::{Card, Opening, Reached};
use crate::Issue;
use crate::drafts::Fact;
use crate::store::issue::RowKey;
use crate::tests::snapshot;
use ahjo_app_kit::hub::HubEvent;
use ahjo_app_kit::{Answers, Ask, Host, Hub};
use ahjo_core::NodeId;
use ahjo_issue_contract::{ProjectView, Snapshot, commands::EditIssue};
use gpui::{AppContext, Entity, Render, TestAppContext, VisualTestContext};
use std::sync::Arc;

const ZVI: &str = "bead:n:/srv/data/context#library-zvi";
const OLD: &str = "bead:n:/srv/other-store#ctx-old";

/// The page with nothing read yet, and the window's hub.
fn page(cx: &mut TestAppContext) -> (Entity<Issue>, Entity<Hub>, &mut VisualTestContext) {
    // The window's link answers from a thread of its own.
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let hub = cx.new(|cx| {
        let (tx, _) = async_channel::unbounded();
        Hub::new(ahjo_app_kit::link::socket::Net::start(), tx, None, cx)
    });
    let host = Host::new(&hub).for_page("issue", &[]);
    let (work, cx) = cx.add_window_view(|window, cx| Issue::new(host, window, cx));
    (work, hub, cx)
}

/// The page reads `said` from `node`.
fn read(work: &Entity<Issue>, node: &str, said: Snapshot, cx: &mut VisualTestContext) {
    work.update(cx, |w, cx| {
        w.snapshots.insert(node.into(), Arc::new(said));
        w.rebuild(cx);
        cx.notify();
    });
    cx.run_until_parked();
}

fn open(work: &Entity<Issue>, id: &str, keep: bool, cx: &mut VisualTestContext) {
    work.update_in(cx, |w, window, cx| {
        let opening = Opening {
            keep,
            ..Opening::default()
        };
        w.open_beside(id.into(), Some(NodeId("node".into())), opening, window, cx);
    });
    cx.run_until_parked();
}

/// The tabs open, by what they are called.
fn tabs(hub: &Entity<Hub>, cx: &mut VisualTestContext) -> Vec<String> {
    hub.read_with(cx, |h, cx| {
        let parts = h.panel().parts();
        let tabs = parts.iter().flat_map(|p| p.tabs_on("issue"));
        tabs.map(|p| p.label(cx).to_string()).collect()
    })
}

fn card(work: &Entity<Issue>, at: usize, cx: &mut VisualTestContext) -> Entity<Card> {
    work.read_with(cx, |w, _| {
        let mut open = w.cards.iter().filter_map(|c| c.upgrade());
        open.nth(at).expect("its card")
    })
}

/// How often it asked its node.
fn asked(card: &Entity<Card>, cx: &mut VisualTestContext) -> usize {
    card.read_with(cx, |c, _| c.asked)
}

/// `said` with the item `id` changed, or gone.
fn with(mut said: Snapshot, id: &str, title: Option<&str>) -> Snapshot {
    for project in &mut said.projects {
        let ProjectView::Beads(store) = project else {
            continue;
        };
        let items = store.items.as_mut().expect("read");
        match title {
            None => items.retain(|i| i.id != id),
            Some(title) => {
                for item in items.iter_mut().filter(|i| i.id == id) {
                    item.title = title.into();
                }
            }
        }
    }
    said
}

#[gpui::test]
fn a_tab_opened_before_the_board_is_read_follows_it_from_then_on(cx: &mut TestAppContext) {
    let (work, hub, cx) = page(cx);
    open(&work, "library-zvi", false, cx);
    assert_eq!(tabs(&hub, cx), ["library-zvi"]);
    read(&work, "node", snapshot(), cx);
    assert_eq!(tabs(&hub, cx), ["Grill brain ownership"]);
    let changed = with(snapshot(), "library-zvi", Some("Settled"));
    read(&work, "node", changed, cx);
    assert_eq!(tabs(&hub, cx), ["Settled"]);
    // The page told it: it asked its node once, when it opened.
    assert_eq!(asked(&card(&work, 0, cx), cx), 1);
}

#[gpui::test]
fn an_item_gone_from_the_board_is_asked_for_once_its_tab_is_seen(cx: &mut TestAppContext) {
    let (work, hub, cx) = page(cx);
    read(&work, "node", snapshot(), cx);
    open(&work, ZVI, false, cx);
    let card = card(&work, 0, cx);
    let gone = with(snapshot(), "library-zvi", None);
    read(&work, "node", gone, cx);
    // Out of sight it asks nothing, and still says what it was.
    assert_eq!(asked(&card, cx), 0);
    assert_eq!(tabs(&hub, cx), ["Grill brain ownership"]);
    card.update_in(cx, |c, window, cx| {
        let _ = c.render(window, cx);
    });
    assert_eq!(asked(&card, cx), 1);
    // Back on the board, it shows from there again.
    read(&work, "node", snapshot(), cx);
    assert!(card.read_with(cx, |c, _| c.alone.is_none() && !c.loading));
}

#[gpui::test]
fn an_item_opened_by_its_id_and_its_reference_ends_in_one_tab(cx: &mut TestAppContext) {
    let (work, hub, cx) = page(cx);
    open(&work, "library-zvi", true, cx);
    open(&work, ZVI, true, cx);
    assert_eq!(tabs(&hub, cx).len(), 2);
    read(&work, "node", snapshot(), cx);
    assert_eq!(tabs(&hub, cx), ["Grill brain ownership"]);
    for id in ["library-zvi", ZVI] {
        open(&work, id, true, cx);
        assert_eq!(tabs(&hub, cx), ["Grill brain ownership"]);
    }
}

/// Two tabs still unread learn at once that they are one item: one stays,
/// though the window's last drawing still holds the other, and it stays as
/// the one closed was kept and with its way back.
#[gpui::test]
fn two_unread_tabs_of_one_item_never_both_close(cx: &mut TestAppContext) {
    let (work, hub, cx) = page(cx);
    open(&work, "library-zvi", false, cx);
    let first = card(&work, 0, cx);
    let name = first.read_with(cx, |c, _| c.name.clone());
    work.update(cx, |w, cx| w.host.clone().keep_panel(&name, cx));
    let back = (OLD.to_owned(), NodeId("node".into()));
    first.update(cx, |c, _| c.trail = vec![back]);
    open(&work, ZVI, false, cx);
    let second = card(&work, 1, cx);
    read(&work, "node", snapshot(), cx);
    assert_eq!(tabs(&hub, cx), ["Grill brain ownership"]);
    open(&work, OLD, false, cx);
    assert_eq!(tabs(&hub, cx).len(), 2, "kept, as the one closed was");
    let left = card(&work, 0, cx);
    assert!([&first, &second].contains(&&left));
    assert_eq!(left.read_with(cx, |c, _| c.trail.len()), 1);
}

/// The board comes to tabs out of sight without any of them asking a node
/// what is live there: the page reads that for all.
#[gpui::test]
fn the_board_comes_to_a_hidden_tab_without_a_read_of_its_own(cx: &mut TestAppContext) {
    let (work, _hub, cx) = page(cx);
    open(&work, "library-zvi", true, cx);
    open(&work, OLD, true, cx);
    let shown = [0, 1].map(|at| card(&work, at, cx).read_with(cx, |c, _| c.work.clone()));
    // Looked at before any answer can come.
    work.update(cx, |w, cx| {
        w.snapshots.insert("node".into(), Arc::new(snapshot()));
        w.rebuild(cx);
        cx.notify();
    });
    for tab in &shown {
        tab.read_with(cx, |w, _| {
            assert!(w.shown_row().is_some(), "it has the board");
            assert!(w.reading_live.is_empty());
        });
    }
}

#[gpui::test]
fn an_id_two_projects_have_is_not_taken_for_the_one_open(cx: &mut TestAppContext) {
    let (work, hub, cx) = page(cx);
    let mut said = snapshot();
    let ProjectView::Beads(mut twin) = said.projects[0].clone() else {
        panic!("a store");
    };
    twin.folder = "/srv/twin".into();
    for item in twin.items.as_mut().expect("read") {
        item.reference = item.reference.replace("/srv/data/context", "/srv/twin");
    }
    said.projects.push(ProjectView::Beads(twin));
    read(&work, "node", said, cx);
    open(&work, ZVI, true, cx);
    open(&work, "library-zvi", true, cx);
    // The node is asked which one it is.
    assert_eq!(tabs(&hub, cx).len(), 2);
    assert_eq!(asked(&card(&work, 1, cx), cx), 1);
}

#[gpui::test]
fn a_link_to_an_item_of_another_node_opens_it_there(cx: &mut TestAppContext) {
    let (work, hub, cx) = page(cx);
    let mut here = snapshot();
    here.projects.truncate(1);
    let mut there = snapshot();
    there.projects.remove(0);
    read(&work, "node", here, cx);
    read(&work, "other", there, cx);
    open(&work, ZVI, true, cx);
    let shown = card(&work, 0, cx).read_with(cx, |c, _| c.work.clone());
    let heard = std::rc::Rc::new(std::cell::RefCell::new(None));
    let hears = heard.clone();
    let _hearing = cx.update(|_, cx| {
        cx.subscribe(&shown, move |_, to: &Reached, _| {
            *hears.borrow_mut() = Some((to.0.clone(), to.1.clone()));
        })
    });
    shown.update(cx, |w, cx| {
        let row = w.board.rows.iter().position(|r| r.id == "ctx-old");
        w.follow_row(row.expect("the linked item"), cx);
    });
    cx.run_until_parked();
    assert_eq!(*heard.borrow(), Some((OLD.into(), Some("other".into()))));
    let mut open = tabs(&hub, cx);
    open.sort();
    assert_eq!(open, ["An old question", "Grill brain ownership"]);
}

#[gpui::test]
fn a_file_its_text_names_opens_and_the_issue_keeps_its_tab(cx: &mut TestAppContext) {
    let (work, hub, cx) = page(cx);
    read(&work, "node", snapshot(), cx);
    let open_asks = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let hears = open_asks.clone();
    hub.update(cx, |h, _| {
        h.set_answers(vec![(
            "files",
            &[Answers::OpenPath, Answers::Reveal("path")],
        )])
    });
    let _hearing = cx.update(|_, cx| {
        cx.subscribe(&hub, move |_, event: &HubEvent, _| {
            if let HubEvent::Ask { ask, .. } = event {
                hears.borrow_mut().push(ask.clone());
            }
        })
    });
    open(&work, ZVI, false, cx);
    let shown = card(&work, 0, cx).read_with(cx, |c, _| c.work.clone());
    shown.update(cx, |w, cx| {
        let project = w.board.rows[w.shown_row().expect("the item")].project;
        w.follow_link("file-path:docs/a.md", project, cx);
        w.follow_link("file-path:/srv/b.rs:3", project, cx);
    });
    cx.run_until_parked();
    let node = NodeId("node".into());
    let asked = [
        Ask::OpenPath {
            node: node.clone(),
            path: "/srv/data/context/docs/a.md".into(),
            beside: true,
        },
        Ask::Reveal {
            what: "path".into(),
            id: "/srv/b.rs".into(),
            node: Some(node),
            part: Some("3".into()),
            beside: true,
        },
    ];
    assert_eq!(*open_asks.borrow(), asked);
    open(&work, OLD, false, cx);
    assert_eq!(tabs(&hub, cx).len(), 2);
}

#[gpui::test]
fn a_change_on_its_way_keeps_the_tab(cx: &mut TestAppContext) {
    let (work, hub, cx) = page(cx);
    read(&work, "node", snapshot(), cx);
    open(&work, ZVI, false, cx);
    let shown = card(&work, 0, cx).read_with(cx, |c, _| c.work.clone());
    shown.update(cx, |w, cx| {
        let row = w.shown_row().expect("the item");
        let edit = EditIssue {
            priority: Some(0),
            ..EditIssue::default()
        };
        let key = RowKey::of(&w.board.rows[row]);
        w.change(&key, Fact::Priority, "Urgent priority".into(), edit, cx);
    });
    // Before its node has answered.
    open(&work, OLD, false, cx);
    assert_eq!(tabs(&hub, cx).len(), 2);
}
