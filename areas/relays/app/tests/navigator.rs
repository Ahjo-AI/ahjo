#![cfg(unix)]
use ahjo_node_kit::{Built, Listing, Setup};
use ahjo_testkit::app::{Served, Started, click, serve, until};
use ahjo_testkit::{node::Node, sessions};
use gpui::{TestAppContext, VisualTestContext};
use serde_json::json;
use std::time::{Duration, Instant};

fn lab(setup: &Setup) -> anyhow::Result<Built> {
    ahjo_relays::build_with_executor(setup, Some(Box::new(ahjo_relay_engine::LabExecutor)))
}
const RELAYS: Listing = Listing {
    build: &lab,
    ..ahjo_relays::LISTING
};
struct Fixture {
    oldest: String,
    latest: String,
}
fn start() -> Served<Fixture> {
    serve(move || async move {
        let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, RELAYS], "")
            .await
            .unwrap();
        let dir = node.dir().join("relays/relays");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("hello.relay.toml"),
            include_str!("fixtures/solo-lab.relay.toml"),
        )
        .unwrap();
        let mut runs = Vec::new();
        for _ in 0..6 {
            let answer = node.call("relay_run", json!({"relay":"hello","input":"inp_hello","inputs":{"brief":"ship"},"cwd":node.dir()})).await.unwrap();
            let id = answer["run_id"].as_str().unwrap().to_owned();
            let deadline = Instant::now() + Duration::from_secs(15);
            loop {
                let answer = node.call("run_show", json!({"run":id})).await.unwrap();
                let state = &answer["state"];
                if state["final"] == true || state["status"] == "blocked" {
                    assert_eq!(state["status"], "succeeded", "{state}");
                    runs.push((state["started_at"].as_str().unwrap().to_owned(), id));
                    break;
                }
                assert!(Instant::now() < deadline);
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        runs.sort();
        Started::new(
            node,
            Fixture {
                oldest: runs.first().unwrap().1.clone(),
                latest: runs.last().unwrap().1.clone(),
            },
        )
    })
}
fn selector(cx: &mut VisualTestContext, selector: &str) -> bool {
    cx.debug_bounds(Box::leak(selector.to_owned().into_boxed_str()))
        .is_some()
}
#[gpui::test]
fn the_overview_selects_nothing_and_a_reveal_opens_the_exact_run(cx: &mut TestAppContext) {
    let running = start();
    let settings = std::env::temp_dir()
        .join(format!("ahjo-nav-{}", std::process::id()))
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
    let title = format!("relay-{}-hello", running.id);
    let oldest = format!("run-row-{}", running.oldest);
    let latest = format!("run-row-{}", running.latest);
    until(cx, "both feeds on the overview", |cx| {
        selector(cx, &title) && selector(cx, &latest) && selector(cx, &oldest)
    });
    assert!(selector(cx, "relays-landing"));
    assert!(!selector(cx, "relays-board"));
    assert!(!selector(cx, &format!("run-detail-{}", running.latest)));
    shell.update(cx, |s, cx| {
        ahjo_app_kit::Host::new(s.hub())
            .for_page("test", &[])
            .ask(
                ahjo_app_kit::ask::Ask::Reveal {
                    what: "run".into(),
                    id: running.oldest.clone(),
                    node: Some(ahjo_core::NodeId(running.id.clone())),
                    part: Some("fmn_work".into()),
                    beside: false,
                },
                cx,
            )
            .unwrap();
    });
    until(cx, "deep-linked run and step", |cx| {
        selector(cx, &format!("run-detail-{}", running.oldest))
            && selector(cx, "run-reveal-fmn_work")
            && !selector(cx, "relays-landing")
    });
    assert!(selector(cx, "run-step-fmn_work-done"));
    click(cx, "inspect-fmn_work");
    until(cx, "inspect from the steps table", |cx| {
        selector(cx, "run-attempt-1")
    });
    click(cx, "edit-board");
    until(cx, "board", |cx| selector(cx, "return-run"));
    click(cx, "return-run");
    until(cx, "same run and inspected step", |cx| {
        selector(cx, "run-attempt-1")
            && selector(cx, &format!("run-detail-{}", running.oldest))
            && selector(cx, "run-reveal-fmn_work")
    });
    click(cx, "relay-overview");
    until(cx, "overview again", |cx| selector(cx, &latest));
    click(cx, &title);
    until(cx, "relay opened by its name", |cx| {
        selector(cx, "relay-card-fmn_work")
    });
    // The relay's panel lists all its runs; the oldest opens from there.
    let listed = format!("relay-run-{}", running.oldest);
    until(cx, "the relay's runs", |cx| selector(cx, &listed));
    click(cx, &listed);
    until(cx, "older run", |cx| {
        selector(cx, &format!("run-detail-{}", running.oldest)) && !selector(cx, "activity-write")
    });
    click(cx, "relay-overview");
    until(cx, "back at runs", |cx| selector(cx, &latest));
    click(cx, "relay-filter");
    cx.simulate_input(&running.oldest);
    until(cx, "filtered run", |cx| {
        selector(cx, &oldest) && !selector(cx, &latest)
    });
    // A slipped letter still finds the relay, and its runs with it.
    cx.simulate_keystrokes("ctrl-a backspace");
    cx.simulate_input("hlelo");
    until(cx, "found despite the slip", |cx| {
        selector(cx, &title) && selector(cx, &latest)
    });
    cx.simulate_keystrokes("ctrl-a backspace");
    cx.simulate_input("zebra");
    until(cx, "nothing else is, and the list says so", |cx| {
        !selector(cx, &title) && selector(cx, "relays-list-no-match")
    });
    assert!(
        !selector(cx, "relays-list-none"),
        "a filter that matches nothing is not an empty node"
    );
}
