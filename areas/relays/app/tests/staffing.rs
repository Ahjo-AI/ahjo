#![cfg(unix)]
mod common;
use ahjo_app_kit::{Ask, Host};
use ahjo_core::{NodeId, TypedCommand};
use ahjo_harness_contract::agents::{ListSavedAgents, ListedSavedAgents};
use ahjo_node_kit::{Area, Built, Listing, NodeClient, Setup};
use ahjo_relays_contract::commands::RelayDefinition;
use ahjo_testkit::app::{Gesture::*, Served, Started, in_one_turn, serve, until};
use ahjo_testkit::{node::Node, sessions};
use gpui::{Modifiers, TestAppContext, VisualTestContext, point, px};
use serde_json::json;
use std::sync::Arc;

struct AgentCatalog;
impl Area for AgentCatalog {
    fn commands(&self) -> Vec<ahjo_node_kit::Command> {
        vec![ahjo_node_kit::Command::for_request(
            ahjo_node_kit::Effect::Reads,
            |_: ListSavedAgents| async {
                let catalog: ListedSavedAgents = serde_json::from_value(json!({
                "node": "test",
                "agents": [
                    {"schema":2, "id":"reviewer", "name":"Zed", "instructions":"Review", "harness":"claude-code","model":"","effort":"low","track_record":[]},
                    {"schema":2, "id":"planner", "name":"Alpha", "instructions":"Plan", "harness":"openai-codex","model":"","effort":"medium","track_record":[]}
                ],
                "unreadable": [],
                "harnesses": [
                    {"id":"openai-codex", "efforts":["low","medium","high","xhigh"], "default_effort":"medium", "models":[{"id":"gpt-6","efforts":["low","high"]}]},
                    {"id":"claude-code", "efforts":["low","medium"], "default_effort":"medium", "models":[{"id":"opus"}]}
                ],
                "effort_policy": []
            })).unwrap();
                Ok(catalog)
            },
        )]
    }
}

fn build(_: &Setup) -> anyhow::Result<Built> {
    Ok(Built::Now(Arc::new(AgentCatalog)))
}
const AGENTS: Listing = Listing {
    name: "test-agents",
    kinds: &[],
    commands: &[ListSavedAgents::NAME],
    build: &build,
};
fn start() -> Served<()> {
    // The node checks a chosen model against this host's Codex models; give
    // it the one the catalog test node offers. Alone in its binary, so the
    // process-wide variable is safe to set.
    let codex = std::env::temp_dir().join(format!("ahjo-staffing-codex-{}", std::process::id()));
    std::fs::create_dir_all(&codex).unwrap();
    std::fs::write(
        codex.join("models_cache.json"),
        r#"{"models":[{"slug":"gpt-6","supported_reasoning_levels":[{"effort":"low"},{"effort":"high"}]}]}"#,
    )
    .unwrap();
    unsafe { std::env::set_var("CODEX_HOME", &codex) };
    serve(move || async move {
        let node = Node::start(
            &[
                sessions::LISTING,
                ahjo_issue::LISTING,
                ahjo_relays::LISTING,
                AGENTS,
            ],
            "",
        )
        .await
        .unwrap();
        let agents = node.dir().join("agents");
        std::fs::create_dir_all(&agents).unwrap();
        std::fs::write(
            agents.join("planner.toml"),
            "schema = 2\nid = \"planner\"\nname = \"Alpha\"\ninstructions = \"Plan\"\nharness = \"openai-codex\"\nmodel = \"\"\neffort = \"medium\"\n",
        ).unwrap();
        let dir = node.dir().join("relays/relays");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("hello.relay.toml"),
            include_str!("fixtures/solo-lab.relay.toml"),
        )
        .unwrap();
        Started::new(node, ())
    })
}
fn click(cx: &mut VisualTestContext, selector: &'static str) {
    if selector.starts_with("seat-") || selector.starts_with("staffing-") {
        for _ in 0..8 {
            let at = cx.debug_bounds(selector).expect(selector).center();
            let y = f32::from(at.y);
            if (90. ..820.).contains(&y) {
                break;
            }
            scroll(cx, (500. - y).clamp(-400., 400.));
        }
    }
    let at = cx.debug_bounds(selector).expect(selector).center();
    cx.simulate_click(at, Modifiers::none());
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
#[gpui::test]
fn catalog_pickers_offer_sorted_agents_and_model_efforts_and_save_the_choice(
    cx: &mut TestAppContext,
) {
    let running = start();
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let settings = std::env::temp_dir()
        .join(format!("ahjo-staffing-{}", std::process::id()))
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
    scroll(cx, -900.);
    until(cx, "seat", |cx| cx.debug_bounds("seat-seat_work").is_some());
    click(cx, "seat-seat_work");
    until(cx, "catalog", |cx| {
        cx.debug_bounds("staffing-agent-planner").is_some()
    });
    assert!(cx.debug_bounds("staffing-agent-retired").is_none());
    let alpha = cx.debug_bounds("staffing-agent-planner").unwrap();
    let zed = cx.debug_bounds("staffing-agent-reviewer").unwrap();
    assert!(
        alpha.origin.y < zed.origin.y
            || (alpha.origin.y == zed.origin.y && alpha.origin.x < zed.origin.x)
    );
    click(cx, "staffing-agent-planner");
    until(cx, "selected agent", |cx| {
        cx.debug_bounds("staffing-agent-planner-selected").is_some()
    });
    // Clear the explicit overrides. The agent supplies the effective values.
    click(cx, "staffing-harness-default");
    until(cx, "inherited harness", |cx| {
        cx.debug_bounds("staffing-harness-default-selected")
            .is_some()
    });
    click(cx, "staffing-effort-default");
    until(cx, "inherited effort", |cx| {
        cx.debug_bounds("staffing-effort-default-selected")
            .is_some()
    });
    click(cx, "staffing-effort-high");
    until(cx, "selected effort", |cx| {
        cx.debug_bounds("staffing-effort-high-selected").is_some()
    });
    click(cx, "staffing-model-gpt-6");
    until(cx, "selected model", |cx| {
        cx.debug_bounds("staffing-model-gpt-6-selected").is_some()
    });
    assert!(cx.debug_bounds("staffing-effort-low").is_some());
    assert!(cx.debug_bounds("staffing-effort-medium").is_none());
    // Each pick staffs the seat; nothing else needs pressing.
    let rt = tokio::runtime::Runtime::new().unwrap();
    let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
    let read = || {
        let body = rt
            .block_on(common::call(
                &client,
                "relay_show",
                serde_json::json!({"relay":"hello","full":true}),
            ))
            .unwrap();
        let response: RelayDefinition = serde_json::from_value(body).unwrap();
        let relay = response.relay;
        (relay.rev, relay.steps[0].seats[0].clone())
    };
    until(cx, "staffing saved", |_| {
        let (_, seat) = read();
        seat.agent == "planner"
            && seat.model == "gpt-6"
            && seat.effort == ahjo_relays_contract::Effort::High
    });
    let (rev, original) = read();
    until(cx, "history ready after staffing", |cx| {
        cx.debug_bounds("undo").is_some()
    });

    click(cx, "staffing-model-default");
    until(cx, "inherited model saved", |_| {
        let (now, seat) = read();
        now == rev + 1 && seat.model.is_empty()
    });
    until(cx, "undo ready after harness change", |cx| {
        cx.debug_bounds("undo").is_some()
    });
    click(cx, "undo");
    until(cx, "staffing undo saved", |_| read().0 == rev + 2);
    assert_eq!(read().1, original, "undo must restore the exact seat");
    // The node has the undo before the page has its answer; this pick waits
    // for it. A pick made during the undo's write is tried at the end.
    until(cx, "redo ready after the undo", |cx| {
        cx.debug_bounds("redo").is_some()
    });
    // Harness default is a distinct explicit choice when the agent has a model.
    click(cx, "staffing-model-harness-default");
    until(cx, "harness default saved", |_| {
        read().1.model == ahjo_relays_contract::HARNESS_DEFAULT_MODEL
    });

    // A pick made while an undo is writing goes on the seat as the undo
    // leaves it: the agent the undo puts back stays, with the model picked.
    // Both clicks go in one turn, so the undo's answer cannot come between.
    click(cx, "staffing-agent-reviewer");
    until(cx, "reviewer saved", |_| read().1.agent == "reviewer");
    until(cx, "undo ready after the agent change", |cx| {
        cx.debug_bounds("undo").is_some()
    });
    let (before, _) = read();
    in_one_turn(cx, &[Click("undo"), Click("staffing-model-default")]);
    until(cx, "pick during the undo saved after it", |cx| {
        let (now, seat) = read();
        now == before + 2
            && seat.agent == "planner"
            && seat.model.is_empty()
            && cx.debug_bounds("undo").is_some()
    });

    // When the node refuses the undo, its notice stays after the pick made
    // meanwhile is saved.
    let (before, _) = read();
    rt.block_on(common::call(
        &client,
        "relay_edit",
        json!({
            "relay": "hello", "rev": before,
            "changes": [{"update_step": {"id": "fmn_work", "title": "Renamed elsewhere"}}]
        }),
    ))
    .unwrap();
    in_one_turn(
        cx,
        &[Click("undo"), Click("staffing-model-harness-default")],
    );
    until(
        cx,
        "pick saved after the refused undo, its notice kept",
        |cx| {
            let (now, seat) = read();
            now == before + 2
                && seat.agent == "planner"
                && seat.model == ahjo_relays_contract::HARNESS_DEFAULT_MODEL
                && cx.debug_bounds("undo").is_some()
                && cx.debug_bounds("relays-error").is_some()
        },
    );

    // A pick made while a moved card's place is writing goes on the seat
    // once that write answers, with no further edit (ahjo-obe).
    let (before, _) = read();
    in_one_turn(
        cx,
        &[
            Drag("relay-card-fmn_work", 45., 25.),
            Click("staffing-model-default"),
        ],
    );
    until(cx, "pick during the move saved after it", |cx| {
        let (now, seat) = read();
        now == before + 1
            && seat.agent == "planner"
            && seat.model.is_empty()
            && cx.debug_bounds("undo").is_some()
    });

    // When the node refuses the places (another writer moved them), the pick
    // is still saved on the same seat. An ordinary pick first clears the
    // refused undo's notice, so the one seen after is this refusal's.
    // Undo is back once the page has the pick's answer: a card moved before
    // would wait for it, and go on the newly arranged places.
    let (before, _) = read();
    click(cx, "staffing-model-harness-default");
    until(cx, "an ordinary pick clears the notice", |cx| {
        let (now, seat) = read();
        now == before + 1
            && seat.model == ahjo_relays_contract::HARNESS_DEFAULT_MODEL
            && cx.debug_bounds("relays-error").is_none()
            // The page has the answer too, not the node alone.
            && shell.read_with(cx, |s, cx| s.hub().read(cx).unsaved(cx).is_empty())
            && cx.debug_bounds("undo").is_some()
    });
    rt.block_on(common::call(
        &client,
        "layout_edit",
        json!({"relay": "hello", "change": {"arrange": true}}),
    ))
    .unwrap();
    let places = || {
        rt.block_on(common::call(
            &client,
            "layout_show",
            json!({"relay": "hello"}),
        ))
        .unwrap()["layout"]
            .clone()
    };
    let moved_elsewhere = places();
    let (before, _) = read();
    in_one_turn(
        cx,
        &[
            Drag("relay-card-fmn_work", -45., -25.),
            Click("staffing-model-default"),
        ],
    );
    until(cx, "pick saved after the refused move", |cx| {
        let (now, seat) = read();
        now == before + 1
            && seat.agent == "planner"
            && seat.model.is_empty()
            && cx.debug_bounds("relays-error").is_some()
    });
    assert_eq!(places(), moved_elsewhere, "the node refused the move");
}
