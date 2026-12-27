#![cfg(unix)]
mod common;
use ahjo_app_kit::{Ask, Host};
use ahjo_core::NodeId;
use ahjo_node_kit::{Built, Listing, NodeClient, Setup};
use ahjo_testkit::app::{Served, Started, click, serve, until};
use ahjo_testkit::{node::Node, sessions};
use gpui::{Entity, TestAppContext, VisualTestContext};
use serde_json::json;

fn build(setup: &Setup) -> anyhow::Result<Built> {
    ahjo_relays::build_with_executor(setup, Some(Box::new(ahjo_relay_engine::LabExecutor)))
}
const RELAYS: Listing = Listing {
    build: &build,
    ..ahjo_relays::LISTING
};
fn start() -> Served<()> {
    serve(move || async move {
        let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, RELAYS], "")
            .await
            .unwrap();
        let dir = node.dir().join("relays/relays");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("attempts.relay.toml"),
            include_str!("fixtures/attempts.relay.toml"),
        )
        .unwrap();
        Started::new(node, ())
    })
}
/// A run whose gate failed the step's two attempts.
fn run_of_two_attempts(rt: &tokio::runtime::Runtime, client: &NodeClient) -> String {
    rt.block_on(async {
        let started = common::call(
            client,
            "relay_run",
            json!({"relay":"attempts","input":"inp_start","expected_rev":1,"inputs":{"brief":"hello"}}),
        )
        .await
        .unwrap();
        let id = started["run_id"].as_str().unwrap().to_owned();
        let ended = json!({"run":id,"until":"final","timeout":60});
        let run = common::call(client, "run_wait", ended).await.unwrap();
        assert_eq!(run["status"], "failed", "{run}");
        id
    })
}
/// The app's window on the node, with only the Relays page.
fn window<'a>(
    cx: &'a mut TestAppContext,
    url: String,
    name: &str,
) -> (Entity<ahjo_app_shell::Shell>, &'a mut VisualTestContext) {
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let settings = std::env::temp_dir()
        .join(format!("ahjo-{name}-{}", std::process::id()))
        .join("app.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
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
    (shell, cx)
}
/// What `ahjo view open relays --run <run>` asks of the page.
fn reveal(
    shell: &Entity<ahjo_app_shell::Shell>,
    node: &str,
    run: &str,
    cx: &mut VisualTestContext,
) {
    shell.update(cx, |shell, cx| {
        Host::new(shell.hub())
            .for_page("test", &[])
            .ask(
                Ask::Reveal {
                    what: "run".into(),
                    id: run.to_owned(),
                    node: Some(NodeId(node.to_owned())),
                    part: None,
                    beside: false,
                },
                cx,
            )
            .unwrap();
    });
}
/// Presses the step's attempts on the run shown, and waits for their popup
/// with both.
fn open_attempts(cx: &mut VisualTestContext) {
    // The steps, their attempts and the timeline over them arrive one after
    // another, and move the control.
    until(cx, "the step's attempts", |cx| {
        cx.debug_bounds("run-timeline").is_some()
            && (cx.debug_bounds("run-step-attempts-fmn_work"))
                .is_some_and(|b| (120. ..800.).contains(&f32::from(b.center().y)))
    });
    click(cx, "run-step-attempts-fmn_work");
    until(cx, "attempts window", |cx| {
        cx.debug_bounds("attempts-window").is_some()
    });
    until(cx, "both attempts", |cx| {
        cx.debug_bounds("attempt-card-1").is_some() && cx.debug_bounds("attempt-card-2").is_some()
    });
}
/// ahjo-uyc9: the attempts' popup belongs to the run it was opened from.
/// Showing another run let the run's state go but left its popup on the
/// stack, empty, taking every press until its close control was pressed.
#[gpui::test]
fn showing_another_run_closes_the_attempts_popup(cx: &mut TestAppContext) {
    let running = start();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
    let first = run_of_two_attempts(&rt, &client);
    let second = run_of_two_attempts(&rt, &client);
    let (shell, cx) = window(cx, running.url.clone(), "attempt-other-run");
    reveal(&shell, &running.id, &first, cx);
    open_attempts(cx);
    let open = |cx: &mut VisualTestContext| {
        shell.read_with(cx, |shell, cx| {
            shell.hub().read(cx).frame.read(cx).stack.iter().count()
        })
    };
    assert_eq!(open(cx), 1, "the attempts' popup is on the stack");
    reveal(&shell, &running.id, &second, cx);
    until(cx, "the popup's content gone", |cx| {
        cx.debug_bounds("attempts-window").is_none()
    });
    assert_eq!(open(cx), 0, "nothing is left on the stack to take presses");
    // The other run is the one shown, and its own attempts open.
    open_attempts(cx);
    assert_eq!(open(cx), 1);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(open(cx), 0, "Escape closes the attempts' popup");
    assert!(cx.debug_bounds("attempts-window").is_none());
}
/// The attempts share the room as the window changes: it is known only once
/// drawn, and they draw again for it (ahjo-uxl2).
#[gpui::test]
fn the_attempts_share_the_room_as_the_window_changes(cx: &mut TestAppContext) {
    let running = start();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
    let run_id = run_of_two_attempts(&rt, &client);
    let (shell, cx) = window(cx, running.url.clone(), "attempt-room");
    reveal(&shell, &running.id, &run_id, cx);
    open_attempts(cx);
    for width in [1100., 1440.] {
        cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(900.)));
        cx.run_until_parked();
        let drawn = cx.debug_bounds("attempt-card-2").unwrap();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert_eq!(Some(drawn), cx.debug_bounds("attempt-card-2"), "{width} px");
    }
}
/// The attempts cover the run's page: a press on the cover where the
/// page's own Send and Graph are under it reaches neither of them.
#[gpui::test]
fn a_press_on_the_attempts_never_reaches_the_page_under_them(cx: &mut TestAppContext) {
    let running = start();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
    let run_id = run_of_two_attempts(&rt, &client);
    let (shell, cx) = window(cx, running.url.clone(), "attempt-cover");
    reveal(&shell, &running.id, &run_id, cx);
    until(cx, "the run's head", |cx| {
        cx.debug_bounds("run-send").is_some() && cx.debug_bounds("run-graph").is_some()
    });
    let send = cx.debug_bounds("run-send").unwrap().center();
    let graph = cx.debug_bounds("run-graph").unwrap().center();
    open_attempts(cx);
    let stack = |cx: &mut VisualTestContext| {
        shell.read_with(cx, |shell, cx| {
            shell.hub().read(cx).frame.read(cx).stack.iter().count()
        })
    };
    let before = stack(cx);
    for at in [send, graph] {
        cx.simulate_click(at, gpui::Modifiers::none());
        cx.run_until_parked();
    }
    assert_eq!(
        stack(cx),
        before,
        "nothing opened from the page under the attempts"
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("attempts-window").is_none());
    assert!(
        cx.debug_bounds("run-step-attempts-fmn_work").is_some()
            && cx.debug_bounds("relays-run-graph").is_none(),
        "the page under the attempts still shows its steps, not its graph"
    );
}
