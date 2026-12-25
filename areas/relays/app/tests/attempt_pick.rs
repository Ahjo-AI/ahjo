#![cfg(unix)]
mod common;
use ahjo_app_kit::{Ask, Host};
use ahjo_core::NodeId;
use ahjo_node_kit::{Built, Listing, NodeClient, Setup};
use ahjo_testkit::app::{Served, Started, click, serve, until};
use ahjo_testkit::{node::Node, sessions};
use gpui::{Entity, TestAppContext, VisualTestContext};
use serde_json::json;
use std::time::{Duration, Instant};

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
        // A node from before nobody could put the user on a gate started
        // runs on such an older board; this one stands in for it.
        std::fs::write(node.dir().join("relays/old-node-runs"), "").unwrap();
        std::fs::write(
            dir.join("pick.relay.toml"),
            include_str!("fixtures/pick.relay.toml"),
        )
        .unwrap();
        Started::new(node, ())
    })
}
/// Starts a run of the pick relay and rejects it twice, so its gate asks
/// which of two attempts to keep.
fn run_to_pick_gate(rt: &tokio::runtime::Runtime, client: &NodeClient) -> String {
    rt.block_on(async {
        let started = common::call(
            client,
            "relay_run",
            json!({"relay":"pick","input":"inp_start","expected_rev":1,"inputs":{"brief":"hello"}}),
        )
        .await
        .unwrap();
        let id = started["run_id"].as_str().unwrap().to_owned();
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut last_seq = 0;
        let mut verdicts = 0;
        loop {
            let run = common::call(client, "run_show", json!({"run":id}))
                .await
                .unwrap();
            assert!(Instant::now() < deadline, "waiting for pick gate: {run}");
            if let Some(gate) = run["asks"]
                .as_array()
                .and_then(|g| g.first())
                .and_then(|a| a.get("request"))
            {
                if !gate["pick"].is_null() {
                    break;
                }
                let seq = gate["requested_seq"].as_u64().unwrap();
                if seq != last_seq {
                    common::call(
                        client,
                        "run_reject",
                        json!({"run":id,"gate":"gate_review","seq":seq,"reason":"try again"}),
                    )
                    .await
                    .unwrap();
                    last_seq = seq;
                    verdicts += 1;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(verdicts, 2);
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
/// Presses the gate's Compare on the run shown, and waits for the
/// attempts' popup with both attempts.
fn open_attempts(cx: &mut VisualTestContext) {
    // The gate input and frozen relay both arrive asynchronously and can
    // move the compare control. Wait for both before positioning the scroll.
    until(cx, "gate and relay loaded", |cx| {
        cx.debug_bounds("gate-request-loaded").is_some()
            && [
                "run-step-fmn_work-done",
                "run-step-fmn_work-blocked",
                "run-step-fmn_work-running",
                "run-step-fmn_work-pending",
            ]
            .iter()
            .any(|selector| cx.debug_bounds(selector).is_some())
            && cx.debug_bounds("gate-compare").is_some()
    });
    for _ in 0..12 {
        let at = cx.debug_bounds("gate-compare").unwrap().center();
        let y = f32::from(at.y);
        if (120. ..800.).contains(&y) {
            break;
        }
        // The wheel turns over the control, as a person's does: the page
        // scrolls under it, and an area inside the page that scrolls too
        // keeps a wheel turned over it (ahjo-1b8b.3).
        let over = if y < 900. {
            at
        } else {
            gpui::point(at.x, gpui::px(880.))
        };
        cx.simulate_event(gpui::ScrollEvent {
            position: over,
            delta: gpui::ScrollDelta::Pixels(gpui::point(
                gpui::px(0.),
                gpui::px((500. - y).clamp(-400., 400.)),
            )),
            modifiers: Default::default(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        cx.run_until_parked();
    }
    let y = f32::from(cx.debug_bounds("gate-compare").unwrap().center().y);
    assert!(
        (120. ..800.).contains(&y),
        "compare control is outside viewport: {y}"
    );
    click(cx, "gate-compare");
    until(cx, "attempts window", |cx| {
        cx.debug_bounds("attempts-window").is_some()
    });
    until(cx, "both attempts", |cx| {
        cx.debug_bounds("attempt-card-1").is_some() && cx.debug_bounds("attempt-card-2").is_some()
    });
}
#[gpui::test]
fn comparing_and_picking_attempt_records_the_reason(cx: &mut TestAppContext) {
    let running = start();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
    let run_id = run_to_pick_gate(&rt, &client);
    let (shell, cx) = window(cx, running.url.clone(), "attempt-pick");
    reveal(&shell, &running.id, &run_id, cx);
    open_attempts(cx);
    // The attempts share the room as the window changes: it is known only
    // once drawn, and they draw again for it.
    for width in [1100., 1440.] {
        cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(900.)));
        cx.run_until_parked();
        let drawn = cx.debug_bounds("attempt-card-2").unwrap();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert_eq!(Some(drawn), cx.debug_bounds("attempt-card-2"), "{width} px");
    }
    click(cx, "attempt-pip-1");
    click(cx, "attempt-pick-reason");
    cx.simulate_input("The first reads better");
    click(cx, "attempts-pick-go");
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        let picked = rt.block_on(async {
            let doc = common::call(&client, "run_show", json!({"run":run_id,"attempts":true}))
                .await
                .unwrap();
            doc["attempts"]["steps"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|step| step["attempts"].as_array().unwrap().iter())
                .any(|attempt| {
                    attempt["attempt"] == 1
                        && attempt["picked"]["reason"]["text"] == "The first reads better"
                })
        });
        if picked {
            break;
        }
        assert!(Instant::now() < deadline, "pick was not recorded");
        std::thread::sleep(Duration::from_millis(20));
    }
    loop {
        let run = rt.block_on(async {
            common::call(&client, "run_show", json!({"run":run_id}))
                .await
                .unwrap()["state"]
                .clone()
        });
        if run["final"] == true {
            assert_eq!(run["status"], "picked", "{run}");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "picked run did not reach End: {run}"
        );
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }
}
/// ahjo-uyc9: the attempts' popup belongs to the run it was opened from.
/// Showing another run let the run's state go but left its popup on the
/// stack, empty, taking every press until its close control was pressed.
#[gpui::test]
fn showing_another_run_closes_the_attempts_popup(cx: &mut TestAppContext) {
    let running = start();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
    let first = run_to_pick_gate(&rt, &client);
    let second = run_to_pick_gate(&rt, &client);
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
/// The attempts cover the run's page: a press on the cover where the
/// page's own Send and Graph are under it reaches neither of them.
#[gpui::test]
fn a_press_on_the_attempts_never_reaches_the_page_under_them(cx: &mut TestAppContext) {
    let running = start();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
    let run_id = run_to_pick_gate(&rt, &client);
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
        [
            "run-step-fmn_work-done",
            "run-step-fmn_work-blocked",
            "run-step-fmn_work-running",
            "run-step-fmn_work-pending",
        ]
        .iter()
        .any(|selector| cx.debug_bounds(selector).is_some()),
        "the page under the attempts still shows its steps, not its graph"
    );
}
