#![cfg(unix)]
mod common;
use ahjo_app_kit::{Ask, Host};
use ahjo_core::NodeId;
use ahjo_node_kit::{Listing, NodeClient};
use ahjo_testkit::app::{Served, Started, serve, until};
use ahjo_testkit::{node::Node, sessions};
use gpui::{TestAppContext, VisualTestContext, point, px};

const AREAS: &[Listing] = &[sessions::LISTING, ahjo_issue::LISTING, ahjo_relays::LISTING];
fn relay() -> String {
    let source = include_str!("fixtures/solo-lab.relay.toml")
        .replace(
            "[[step.output]]",
            "[[step.input]]\nid = \"port_second\"\nlabel = \"Second\"\n[[step.output]]",
        )
        .replace("to = \"end_done:in\"", "to = \"gate_review:in\"");
    format!(
        "{source}\n[[gate]]\nid = \"gate_review\"\ntitle = \"Review\"\nkinds = [\"user\"]\n[[wire]]\nid = \"edge_pass\"\nfrom = \"gate_review:pass\"\nto = \"end_done:in\"\n[[wire]]\nid = \"edge_feedback\"\nfrom = \"gate_review:fail\"\nto = \"fmn_work:port_in\"\n"
    )
}
fn start() -> Served<()> {
    serve(move || async move {
        let node = Node::start(AREAS, "").await.unwrap();
        let dir = node.dir().join("relays/relays");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("hello.relay.toml"), relay()).unwrap();
        Started::new(node, ())
    })
}
/// Scrolls the open card's panel, at the window's edge.
fn scroll(cx: &mut VisualTestContext, delta: f32) {
    let panel = cx.debug_bounds("card-panel").expect("card-panel");
    cx.simulate_event(gpui::ScrollEvent {
        position: point(panel.center().x, px(500.)),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(delta))),
        modifiers: Default::default(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    cx.run_until_parked();
}
fn click(cx: &mut VisualTestContext, selector: &'static str) {
    if selector.starts_with("port-") || selector == "step-goal" {
        for _ in 0..8 {
            let y = f32::from(cx.debug_bounds(selector).expect(selector).center().y);
            if (90. ..820.).contains(&y) {
                break;
            }
            scroll(cx, (500. - y).clamp(-400., 400.));
        }
    }
    // Once it holds still: the head's buttons move as its other ones come
    // and go, and a click where one was is lost.
    ahjo_testkit::app::click(cx, selector);
}
#[gpui::test]
fn undo_and_redo_replay_both_wires_of_a_removed_shared_input(cx: &mut TestAppContext) {
    let running = start();
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let settings = std::env::temp_dir()
        .join(format!("ahjo-history-{}", std::process::id()))
        .join("app.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_relays_app::build],
            Some(url),
            Some(settings),
            window,
            cx,
        )
    });
    cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    shell.update(cx, |shell, cx| {
        Host::new(shell.hub())
            .for_page("test", &[])
            .ask(
                Ask::Reveal {
                    what: "relay".into(),
                    id: "hello".into(),
                    node: Some(NodeId(running.id.clone())),
                    part: None,
                    beside: false,
                },
                cx,
            )
            .unwrap()
    });
    until(cx, "relay", |cx| {
        cx.debug_bounds("relay-card-fmn_work").is_some()
    });
    click(cx, "relay-card-fmn_work");
    until(cx, "step", |cx| cx.debug_bounds("step-save").is_some());
    // Ports are among what few steps need, behind one line.
    click(cx, "step-more");
    scroll(cx, -500.);
    until(cx, "input port", |cx| {
        cx.debug_bounds("port-port_in").is_some()
    });
    click(cx, "port-port_in");
    click(cx, "port-remove");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
    let read = || {
        rt.block_on(common::call(
            &client,
            "relay_show",
            serde_json::json!({"relay":"hello","full":true}),
        ))
        .unwrap()
    };
    let targets = |doc: &serde_json::Value| {
        doc["relay"]["wire"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|wire| {
                wire["to"]
                    .as_str()
                    .is_some_and(|to| to.starts_with("fmn_work:"))
            })
            .count()
    };
    until(cx, "remove shared input", |_| targets(&read()) == 0);
    until(cx, "undo ready", |cx| cx.debug_bounds("undo").is_some());
    click(cx, "undo");
    until(cx, "undo restores both wires", |_| targets(&read()) == 2);
    until(cx, "redo ready", |cx| cx.debug_bounds("redo").is_some());
    click(cx, "redo");
    until(cx, "redo removes both wires", |_| targets(&read()) == 0);

    // The page shortcuts operate on the same compound history as the buttons.
    // Each waits, as a click does, until the page has taken the last answer:
    // the node can have the wires back before the page has its redo.
    until(cx, "undo ready again", |cx| {
        cx.debug_bounds("undo").is_some()
    });
    cx.simulate_keystrokes("ctrl-z");
    until(cx, "keyboard undo restores both wires", |_| {
        targets(&read()) == 2
    });
    until(cx, "redo ready again", |cx| {
        cx.debug_bounds("redo").is_some()
    });
    cx.simulate_keystrokes("ctrl-shift-z");
    until(cx, "keyboard redo removes both wires", |_| {
        targets(&read()) == 0
    });
    until(cx, "undo ready a third time", |cx| {
        cx.debug_bounds("undo").is_some()
    });
    cx.simulate_keystrokes("ctrl-z");
    until(cx, "second keyboard undo", |_| targets(&read()) == 2);
    until(cx, "redo ready a third time", |cx| {
        cx.debug_bounds("redo").is_some()
    });
    cx.simulate_keystrokes("ctrl-y");
    until(cx, "ctrl-y redo", |_| targets(&read()) == 0);

    // Escape must leave an unsaved field in place and preserve its contents.
    until(cx, "step goal", |cx| cx.debug_bounds("step-goal").is_some());
    click(cx, "step-goal");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("Keep this keyboard draft");
    cx.simulate_keystrokes("escape");
    assert!(cx.debug_bounds("step-goal").is_some());
    cx.simulate_keystrokes("ctrl-a ctrl-c");
    assert_eq!(
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some("Keep this keyboard draft")
    );
    assert_eq!(targets(&read()), 0);
}
