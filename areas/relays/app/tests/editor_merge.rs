#![cfg(unix)]
mod common;
use ahjo_app_kit::{Ask, Host};
use ahjo_core::NodeId;
use ahjo_node_kit::{Listing, NodeClient};
use ahjo_testkit::app::{Served, Started, serve, until};
use ahjo_testkit::{node::Node, sessions};
use gpui::{Modifiers, TestAppContext};
use serde_json::json;

const AREAS: &[Listing] = &[sessions::LISTING, ahjo_issue::LISTING, ahjo_relays::LISTING];
fn start() -> Served<()> {
    serve(move || async move {
        let node = Node::start(AREAS, "").await.unwrap();
        let folder = node.dir().join("relays/relays");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("hello.relay.toml"),
            include_str!("fixtures/solo-lab.relay.toml"),
        )
        .unwrap();
        Started::new(node, ())
    })
}
#[gpui::test]
fn saving_merges_untouched_concurrent_fields_and_refuses_a_same_field_change(
    cx: &mut TestAppContext,
) {
    let running = start();
    let settings = std::env::temp_dir()
        .join(format!("ahjo-editor-merge-{}", std::process::id()))
        .join("app.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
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
    cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(900.)));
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
    until(cx, "step", |cx| {
        cx.debug_bounds("relay-card-fmn_work").is_some()
    });
    let point = cx.debug_bounds("relay-card-fmn_work").unwrap().center();
    cx.simulate_click(point, Modifiers::none());
    until(cx, "editor", |cx| cx.debug_bounds("step-goal").is_some());
    let point = cx.debug_bounds("step-delete").unwrap().center();
    cx.simulate_click(point, Modifiers::none());
    until(cx, "delete confirmation", |cx| {
        cx.debug_bounds("delete-keep").is_some()
    });
    let point = cx.debug_bounds("delete-keep").unwrap().center();
    cx.simulate_click(point, Modifiers::none());
    until(cx, "delete cancelled", |cx| {
        cx.debug_bounds("step-delete").is_some()
    });
    assert!(cx.debug_bounds("step-goal").is_some());
    let point = cx.debug_bounds("step-goal").unwrap().center();
    cx.simulate_click(point, Modifiers::none());
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("My goal");
    let point = cx.debug_bounds("step-more").unwrap().center();
    cx.simulate_click(point, Modifiers::none());
    until(cx, "environment field", |cx| {
        cx.debug_bounds("step-node").is_some()
    });
    let point = cx.debug_bounds("step-node").unwrap().center();
    cx.simulate_click(point, Modifiers::none());
    cx.simulate_input("studio/linux");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
    let renamed_rev = rt.block_on(async {
        let doc = common::call(&client, "relay_show", json!({"relay":"hello","full":true}))
            .await
            .unwrap();
        let edited = common::call(
            &client,
            "relay_edit",
            json!({
                "relay":"hello", "rev":doc["relay"]["rev"],
                "changes":[{"update_step":{"id":"fmn_work","title":"Renamed elsewhere"}}]
            }),
        )
        .await
        .unwrap();
        edited["relay"]["rev"].as_i64().unwrap()
    });
    let point = cx.debug_bounds("step-save").unwrap().center();
    cx.simulate_click(point, Modifiers::none());
    until(cx, "merged save", |cx| {
        cx.debug_bounds("step-goal").is_none()
    });
    rt.block_on(async {
        let doc = common::call(
            &client,
            "relay_show",
            serde_json::json!({"relay":"hello","full":true}),
        )
        .await
        .unwrap();
        assert_eq!(doc["relay"]["step"][0]["title"], "Renamed elsewhere");
        assert_eq!(doc["relay"]["step"][0]["brief"]["goal"], "My goal");
        assert_eq!(doc["relay"]["step"][0]["node"], "studio/linux");
        assert_eq!(doc["relay"]["rev"], renamed_rev + 1);
        assert_eq!(doc["relay"]["updated_by"], "user");
    });
    until(cx, "step again", |cx| {
        cx.debug_bounds("relay-card-fmn_work").is_some()
    });
    let point = cx.debug_bounds("relay-card-fmn_work").unwrap().center();
    cx.simulate_click(point, Modifiers::none());
    until(cx, "editor reopened", |cx| {
        cx.debug_bounds("step-goal").is_some()
    });
    let point = cx.debug_bounds("step-goal").unwrap().center();
    cx.simulate_click(point, Modifiers::none());
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("My second goal");
    rt.block_on(async {let doc =common::call(&client, "relay_show", serde_json::json!({"relay":"hello","full":true})).await.unwrap();let f=&doc["relay"]["step"][0];let mut brief=f["brief"].clone();brief["goal"]=json!("Other goal");common::call(&client, "relay_edit", serde_json::json!({"relay":"hello", "rev":doc["relay"]["rev"],"changes":[{"edit_step":{"id":"fmn_work","title":f["title"],"brief":brief}}]})).await.unwrap();});
    let point = cx.debug_bounds("step-save").unwrap().center();
    cx.simulate_click(point, Modifiers::none());
    until(cx, "same field conflict", |cx| {
        cx.debug_bounds("step-error-The brief was changed elsewhere while this window was open. Close it and open the card again to see the change.").is_some()
    });
    let point = cx.debug_bounds("step-goal").unwrap().center();
    cx.simulate_click(point, Modifiers::none());
    cx.simulate_keystrokes("ctrl-a ctrl-c");
    assert_eq!(
        cx.read_from_clipboard().and_then(|v| v.text()).as_deref(),
        Some("My second goal")
    );
    // A click beside the panel saves too; refused, the panel stays with
    // what was typed.
    let board = cx.debug_bounds("relays-board").unwrap();
    let beside = board.bottom_left() + gpui::point(gpui::px(30.), gpui::px(-90.));
    cx.simulate_input("My third goal");
    // The title is changed on both sides too, so this refusal reads unlike
    // the one already shown.
    rt.block_on(async {
        let doc = common::call(&client, "relay_show", json!({"relay":"hello","full":true}))
            .await
            .unwrap();
        common::call(
            &client,
            "relay_edit",
            json!({
                "relay":"hello", "rev":doc["relay"]["rev"],
                "changes":[{"update_step":{"id":"fmn_work","title":"Other title"}}]
            }),
        )
        .await
        .unwrap();
    });
    let point = cx.debug_bounds("step-title").unwrap().center();
    cx.simulate_click(point, Modifiers::none());
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("My title");
    cx.simulate_click(beside, Modifiers::none());
    until(cx, "that save refused", |cx| {
        cx.debug_bounds("step-error-The title was changed elsewhere while this window was open. Close it and open the card again to see the change.; The brief was changed elsewhere while this window was open. Close it and open the card again to see the change.").is_some()
    });
    let point = cx.debug_bounds("step-goal").unwrap().center();
    cx.simulate_click(point, Modifiers::none());
    cx.simulate_keystrokes("ctrl-a ctrl-c");
    assert_eq!(
        cx.read_from_clipboard().and_then(|v| v.text()).as_deref(),
        Some("My third goal")
    );
}
