//! Swarm with two nodes in its settings: every page shows both, what is
//! done goes to the node it is on, one that goes leaves the other's work
//! standing, and the switch in Settings takes a node's things away and
//! brings them back. The app's real pages, against two nodes.
#![cfg(unix)]

use ahjo_app_kit::link::client::LinkState;
use ahjo_app_shell::Shell;
use ahjo_node_kit::Listing;
use ahjo_testkit::app::{bounds, click, until};
use ahjo_testkit::{fresh_dir, node::Node, sessions};
use gpui::{Entity, TestAppContext, VisualTestContext};
use serde_json::json;

const AREAS: &[Listing] = &[
    sessions::LISTING,
    ahjo_files::LISTING,
    ahjo_harness::LISTING,
    ahjo_issue::LISTING,
    ahjo_relays::LISTING,
];

fn show(shell: &Entity<Shell>, page: &str, cx: &mut VisualTestContext) {
    assert!(shell.update_in(cx, |s, window, cx| s.show_id(page, window, cx)));
}

/// Types into the field drawn with `selector`, over what it holds.
fn type_in(cx: &mut VisualTestContext, selector: &str, text: &str) {
    click(cx, selector);
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input(text);
}

#[gpui::test]
fn swarm_shows_every_node_that_is_on(cx: &mut TestAppContext) {
    let rt = tokio::runtime::Runtime::new().expect("a runtime");
    // The first node's own: its links end with it.
    let rt_one = tokio::runtime::Runtime::new().expect("a runtime");
    let home = fresh_dir("ahjo-swarm-nodes");
    let start = |rt: &tokio::runtime::Runtime| {
        rt.block_on(Node::start_at_home(home.clone(), AREAS, ""))
            .expect("the node starts")
    };
    let (one, two) = (start(&rt_one), start(&rt));
    for (node, title) in [(&one, "Alpha"), (&two, "Beta")] {
        rt.block_on(node.call(
            "relay_create",
            json!({ "slug": title.to_lowercase(), "title": title }),
        ))
        .expect("a relay");
    }
    let alpha = format!("relay-{}-alpha", one.id());
    let beta = format!("relay-{}-beta", two.id());

    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (url, settings) = (one.url(), home.join("app.json"));
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        let pages = ahjo_app_swarm::PAGES;
        ahjo_app_shell::start(pages, Some(url), Some(settings), window, cx)
    });
    cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(900.)));
    let hub = shell.read_with(cx, |s, _| s.hub().clone());

    // With one node nothing asks which.
    show(&shell, "relays", cx);
    until(cx, "the first node's relay", |cx| {
        bounds(cx, &alpha).is_some()
    });
    click(cx, "new-relay");
    until(cx, "the form", |cx| bounds(cx, "relay-form").is_some());
    let on_one = format!("relay-form-node-{}", one.id());
    let on_two = format!("relay-form-node-{}", two.id());
    assert!(bounds(cx, &on_one).is_none(), "no choice of one node");
    click(cx, "relay-form-cancel");

    // The second is added in Settings, and named there.
    show(&shell, "settings", cx);
    until(cx, "the first node connected", |cx| {
        bounds(cx, "node-0-state:Connected").is_some()
    });
    type_in(cx, "node-new", "not an address");
    click(cx, "node-add");
    until(cx, "why it is not added", |cx| {
        bounds(cx, "node-refused").is_some()
    });
    type_in(cx, "node-new", &two.url());
    click(cx, "node-add");
    until(cx, "the second node connected", |cx| {
        bounds(cx, "node-1-state:Connected").is_some()
    });
    type_in(cx, "node-1-name", "Second");
    until(cx, "its name", |cx| {
        hub.read_with(cx, |hub, _| {
            (hub.settings.nodes.get(&two.id())).is_some_and(|known| known.name == "Second")
        })
    });

    // Its things stand beside the first one's.
    show(&shell, "relays", cx);
    until(cx, "both nodes' relays", |cx| {
        bounds(cx, &alpha).is_some() && bounds(cx, &beta).is_some()
    });

    // A new relay is made on the node chosen for it, and only there.
    click(cx, "new-relay");
    until(cx, "a choice of node", |cx| bounds(cx, &on_one).is_some());
    click(cx, &on_two);
    type_in(cx, "relay-form-name", "Gamma");
    click(cx, "relay-form-submit");
    let gamma = format!("relay-{}-gamma", two.id());
    until(cx, "the new relay", |cx| bounds(cx, &gamma).is_some());
    let has = |node: &Node| {
        let shown = rt.block_on(node.call("relay_show", json!({ "relay": "gamma" })));
        shown.is_ok()
    };
    assert!(has(&two), "on the node chosen");
    assert!(!has(&one), "and not on the other");

    // Files shows one node's folders at a time, and asks which.
    show(&shell, "files", cx);
    let files_of = format!("files-node-{}", two.id());
    until(cx, "a choice of node in Files", |cx| {
        bounds(cx, &files_of).is_some()
    });

    // An agent on either node opens a page here.
    for (node, page) in [(&two, "relays"), (&one, "files")] {
        std::thread::scope(|scope| {
            let opened =
                scope.spawn(|| rt.block_on(node.call("view_open", json!({ "page": page }))));
            until(cx, "the app's answer", |_| opened.is_finished());
            let opened = opened.join().expect("the call");
            assert_eq!(opened.expect("the page opened")["page"], page);
        });
        assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some(page));
    }

    // Switched off, nothing of it is left, and nothing asks which node.
    show(&shell, "settings", cx);
    click(cx, "node-1-switch");
    until(cx, "it off", |cx| bounds(cx, "node-1-state:Off").is_some());
    show(&shell, "relays", cx);
    until(cx, "only the first one's relays", |cx| {
        bounds(cx, &alpha).is_some() && bounds(cx, &beta).is_none()
    });
    show(&shell, "files", cx);
    until(cx, "no choice in Files", |cx| {
        bounds(cx, &files_of).is_none()
    });
    // The one left cannot be switched off.
    show(&shell, "settings", cx);
    click(cx, "node-0-switch");
    assert_eq!(
        hub.read_with(cx, |hub, _| hub.fleet.clients().len()),
        1,
        "the app follows one node at least"
    );

    // On again, it is all back, under the name it was given.
    click(cx, "node-1-switch");
    show(&shell, "relays", cx);
    until(cx, "the second one's relays again", |cx| {
        bounds(cx, &beta).is_some() && bounds(cx, &gamma).is_some()
    });

    // The first, the app's own, goes: the second works on.
    rt_one.block_on(one.stop());
    rt_one.shutdown_background();
    until(cx, "the first one gone", |cx| {
        hub.read_with(cx, |hub, _| hub.fleet.here().state != LinkState::Open)
    });
    click(cx, "new-relay");
    until(cx, "the form", |cx| bounds(cx, "relay-form").is_some());
    if bounds(cx, &on_two).is_some() {
        click(cx, &on_two);
    }
    type_in(cx, "relay-form-name", "Delta");
    click(cx, "relay-form-submit");
    let delta = format!("relay-{}-delta", two.id());
    until(cx, "a relay on the node that is left", |cx| {
        bounds(cx, &delta).is_some()
    });
    rt.block_on(two.stop());
}
