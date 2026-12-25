#![cfg(unix)]
//! A run's tokens turn into money by the prices kept in Settings, and a
//! model without a price is named instead (ahjo-v3v.5).
use ahjo_app_kit::{Ask, Host};
use ahjo_core::NodeId;
use ahjo_node_kit::{Built, Listing, Setup};
use ahjo_relay_engine::{
    ExecutionEvent, ExecutionSink, Executor, LabExecutor, StepExecution, StepResult,
};
use ahjo_testkit::app::{Served, Started, click, serve, until};
use ahjo_testkit::{node::Node, sessions};
use gpui::{TestAppContext, VisualTestContext};
use serde_json::json;
use std::time::{Duration, Instant};

/// The lab's seat, whose own turn says no tokens, then one more turn of it
/// whose transcript counted a million in and a hundred thousand out.
struct Counted;
impl Executor for Counted {
    fn execute_step(
        &self,
        request: StepExecution,
        sink: ExecutionSink,
    ) -> Result<StepResult, ahjo_core::Error> {
        let (run, seat) = (request.run_id.clone(), request.step.seats[0].id.clone());
        let result = LabExecutor.execute_step(request, sink.clone())?;
        for (kind, data) in [
            ("seat_dispatch", json!({"dispatch_id":"dsp_counted"})),
            (
                "seat_result",
                json!({"dispatch_id":"dsp_counted","status":"ok","model":"gpt-6-luna",
                    "sentinel":{"run_id":run,"status":"ok"},
                    "usage":{"input":1_000_000,"cache_write":0,"cache_read":0,"output":100_000}}),
            ),
        ] {
            sink.emit(ExecutionEvent {
                kind: kind.into(),
                seat_id: seat.clone(),
                data: data.as_object().unwrap().clone(),
            })?;
        }
        Ok(result)
    }
}
fn build(setup: &Setup) -> anyhow::Result<Built> {
    ahjo_relays::build_with_executor(setup, Some(Box::new(Counted)))
}
const RELAYS: Listing = Listing {
    build: &build,
    ..ahjo_relays::LISTING
};

fn start() -> Served<String> {
    serve(move || async move {
        let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, RELAYS], "")
            .await
            .unwrap();
        let dir = node.dir().join("relays/relays");
        std::fs::create_dir_all(&dir).unwrap();
        let relay = include_str!("fixtures/solo-lab.relay.toml");
        std::fs::write(dir.join("hello.relay.toml"), relay).unwrap();
        let result = node
            .call(
                "relay_run",
                json!({"relay":"hello","input":"inp_hello","inputs":{"brief":"ship"},"cwd":node.dir()}),
            )
            .await
            .unwrap();
        let run = result["run_id"].as_str().unwrap().to_owned();
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let answer = node.call("run_show", json!({"run":run})).await.unwrap();
            let state = &answer["state"];
            if state["final"] == true || state["status"] == "blocked" {
                assert_eq!(state["status"], "succeeded", "{state}");
                break;
            }
            assert!(Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // Its step worked three hours, so its timeline has hours to write.
        let ledger = node.dir().join(format!("relays/runs/{run}.ndjson"));
        let mut has_begun = false;
        let mut lines = String::new();
        for line in std::fs::read_to_string(&ledger).unwrap().lines() {
            let mut event: serde_json::Value = serde_json::from_str(line).unwrap();
            let hour = if has_begun { 12 } else { 9 };
            event["ts"] = json!(format!("2026-12-24T{hour:02}:00:00Z"));
            has_begun |= event["type"] == "seat_dispatch";
            lines += &format!("{event}\n");
        }
        std::fs::write(&ledger, lines).unwrap();
        Started::new(node, run)
    })
}

fn shows(cx: &mut VisualTestContext, selector: &'static str) -> bool {
    cx.debug_bounds(selector).is_some()
}

/// Where the times under the run's timeline stand.
fn times(cx: &mut VisualTestContext) -> Vec<gpui::Bounds<gpui::Pixels>> {
    (0..24)
        .map_while(|at| cx.debug_bounds(Box::leak(format!("timeline-tick-{at}").into_boxed_str())))
        .collect()
}

#[gpui::test]
fn a_finished_runs_cost_follows_the_prices_kept(cx: &mut TestAppContext) {
    let running = start();
    cx.executor().allow_parking();
    cx.update(|cx| {
        ahjo_app_shell::prepare(cx);
        cx.set_app_identity("io.ahjo.cost-test", "Ahjo cost test");
    });
    let settings = std::env::temp_dir()
        .join(format!("ahjo-cost-{}", std::process::id()))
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
    shell.update(cx, |shell, cx| {
        Host::new(shell.hub())
            .for_page("test", &[])
            .ask(
                Ask::Reveal {
                    what: "run".into(),
                    id: (*running).clone(),
                    node: Some(NodeId(running.id.clone())),
                    part: None,
                    beside: false,
                },
                cx,
            )
            .unwrap()
    });
    until(cx, "the run's view", |cx| shows(cx, "run-graph"));
    let price = |cx: &mut VisualTestContext, model: &str| {
        let rows = json!([{"model":model,"from":"2026-01-01","input":2,"output":10}]);
        shell.update(cx, |shell, cx| {
            let hub = shell.hub();
            hub.update(cx, |hub, cx| {
                hub.set_value("relays", "model_prices", rows, cx)
            });
        });
    };
    price(cx, "another");
    until(cx, "the model without a price named", |cx| {
        shows(
            cx,
            "run-cost-no price for gpt-6-luna, 1 seat\u{2019}s tokens not known",
        )
    });
    price(cx, "gpt-6-luna");
    until(cx, "what the run cost, and that a turn is left out", |cx| {
        shows(cx, "run-cost-$3.00, 1 seat\u{2019}s tokens not known")
    });
    // The timeline's width is known only once it is drawn: it draws itself
    // again for it, with no other change to wait for.
    let mut counts = vec![];
    for width in [1600., 560., 1600.] {
        cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(900.)));
        cx.run_until_parked();
        let drawn = times(cx);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert_eq!(drawn, times(cx), "at {width} px");
        counts.push(drawn.len());
    }
    assert!(counts[1] < counts[0], "fewer fit a narrow one: {counts:?}");
    // On its board a step's only attempt goes without saying: a chip for
    // it stood over the seat's words (ahjo-0uph).
    click(cx, "run-graph");
    until(cx, "the run's board", |cx| {
        shows(cx, "canvas-play-inp_hello")
    });
    assert!(!shows(cx, "card-attempts-fmn_work"));
}
