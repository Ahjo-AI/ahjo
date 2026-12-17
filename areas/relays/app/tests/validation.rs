#![cfg(unix)]
mod common;
use ahjo_app_kit::link::client::LinkState;
use ahjo_node_kit::{Listing, NodeClient};
use ahjo_testkit::app::{Served, Started, serve, until};
use ahjo_testkit::{node::Node, sessions};
use gpui::TestAppContext;

const AREAS: &[Listing] = &[sessions::LISTING, ahjo_issue::LISTING, ahjo_relays::LISTING];
fn start() -> Served<()> {
    serve(move || async move {
        let node = Node::start(AREAS, "").await.unwrap();
        let folder = node.dir().join("relays/relays");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("hello.relay.toml"),
            include_str!("fixtures/solo-lab.relay.toml").replace("[[wire]]\nid = \"edge_start\"\nfrom = \"inp_hello:out\"\nto = \"fmn_work:port_in\"\n\n", ""),
        )
        .unwrap();
        Started::new(node, ())
    })
}
#[gpui::test]
fn run_is_only_emphasized_for_a_current_runnable_relay(cx: &mut TestAppContext) {
    let running = start();
    let settings = std::env::temp_dir()
        .join(format!("ahjo-relays-validation-{}", std::process::id()))
        .join("app.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (url, path) = (running.url.clone(), settings.clone());
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[ahjo_relays_app::build], Some(url), Some(path), window, cx)
    });
    until(cx, "link", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub().read(cx).fleet.here().state == LinkState::Open
        })
    });
    let selector = Box::leak(format!("relay-{}-hello", running.id).into_boxed_str());
    until(cx, "relay listed", |cx| cx.debug_bounds(selector).is_some());
    ahjo_testkit::app::click(cx, selector);
    until(cx, "the selected relay opens", |cx| {
        cx.debug_bounds(selector).is_some() && cx.debug_bounds("relay-card-inp_hello").is_some()
    });
    let rt = tokio::runtime::Runtime::new().unwrap();
    let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
    let report = rt
        .block_on(common::call(
            &client,
            "relay_validate",
            serde_json::json!({"relay":"hello"}),
        ))
        .unwrap();
    assert!(
        report["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["code"] == "relay_not_runnable")
    );
    // Wait for the page's independent validation request, then check its
    // styling for the input without an outgoing wire.
    until(cx, "invalid validation", |cx| {
        cx.debug_bounds("relay-validation-complete").is_some()
    });
    assert!(cx.debug_bounds("relay-run-quiet").is_some());
    assert!(cx.debug_bounds("relay-run-ready").is_none());
    assert!(cx.debug_bounds("prepare-run").is_none());
    let rail = cx.debug_bounds("relays-rail").unwrap();
    assert_eq!(rail.size.width, gpui::px(ahjo_app_kit::theme::size::LIST));
    // It opened on its board.
    assert!(cx.debug_bounds("relay-canvas").is_some());
    // The head counts what stands between the relay and a run, and
    // lists it under the board when asked.
    until(cx, "the count of what it lacks", |cx| {
        cx.debug_bounds("relay-todo").is_some()
    });
    let todo = cx.debug_bounds("relay-todo").unwrap().center();
    cx.simulate_click(todo, gpui::Modifiers::none());
    until(cx, "the unwired Input listed as to do", |cx| {
        cx.debug_bounds("canvas-findings").is_some()
    });
    rt.block_on(async {
        let doc = common::call(&client, "relay_show", serde_json::json!({"relay":"hello","full":true})).await.unwrap();
        common::call(&client, "relay_edit", serde_json::json!({"relay":"hello", "rev":doc["relay"]["rev"], "changes":[{"create_wire":{"from":"inp_hello:out","to":"fmn_work:port_in"}}]})).await.unwrap();
        let valid = common::call(&client, "relay_validate", serde_json::json!({"relay":"hello"})).await.unwrap();
        assert_eq!(valid["errors"].as_array().unwrap().len(), 0, "{valid}");
        assert!(!valid["warnings"].as_array().unwrap().iter().any(|w| w["code"] == "relay_not_runnable"));
    });
    // The page re-reads the changed relay and validates it again. The
    // old report still says complete, so wait for the new one: complete
    // with nothing left to do.
    until(cx, "validation refreshed while editing", |cx| {
        cx.debug_bounds("relay-validation-complete").is_some()
            && cx.debug_bounds("canvas-findings").is_none()
    });
    until(cx, "wired relay is runnable", |cx| {
        cx.debug_bounds("relay-run-ready").is_some()
    });
    assert!(cx.debug_bounds("relay-run-quiet").is_none());
    assert!(cx.debug_bounds("prepare-run").is_some());
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}
