#![cfg(unix)]
//! Every element on the board opens its panel in the window's edge panel:
//! a gate's sets its loop's attempts and, in a run, says which attempt the work
//! is on; an end's says how a run ends there; an input's starts a run; a
//! wire's names its two cards and takes it off the board. On a run's
//! board each reads what the card did and is.
use ahjo_app_kit::Host;
use ahjo_node_kit::{Built, Listing, Setup};
use ahjo_relay_engine::{ExecutionSink, Executor, LabExecutor, StepExecution, StepResult};
use ahjo_testkit::app::{Served, Started, bounds, click, serve, until};
use ahjo_testkit::{node::Node, sessions};
use gpui::{
    AnyElement, App, Context, Render, SharedString, TestAppContext, VisualTestContext, Window, div,
    prelude::*, px, size,
};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The lab, whose step works on in its second attempt while `hold` stands.
struct Held(Arc<AtomicBool>);
impl Executor for Held {
    fn execute_step(
        &self,
        execution: StepExecution,
        sink: ExecutionSink,
    ) -> Result<StepResult, ahjo_core::Error> {
        let most = Instant::now() + Duration::from_secs(20);
        while execution.attempt == 2 && self.0.load(Ordering::SeqCst) && Instant::now() < most {
            std::thread::sleep(Duration::from_millis(5));
        }
        LabExecutor.execute_step(execution, sink)
    }
}

/// The run open in the side panel stays there when the node cannot read it,
/// or cannot list its runs, and the panel says so in its place.
#[gpui::test]
fn the_relays_keep_an_open_run_that_could_not_be_read(cx: &mut TestAppContext) {
    let running = start(true);
    let id = running.run.clone().unwrap();
    let place = format!("run/{}/{id}", running.id);
    let runs = (running.settings.parent().unwrap()).join("relays/runs");
    std::fs::write(runs.join(format!("{id}.ndjson")), "not a run\n").unwrap();
    let (shell, cx) = restarted_at(cx, &running, &place);
    until(cx, "why the run is not shown", |cx| {
        has(cx, "relays-panel-unread")
    });
    assert_eq!(left_now(&shell, cx).remove(0).1.as_ref(), Some(&place));
}

#[gpui::test]
fn the_relays_keep_an_open_run_when_none_could_be_listed(cx: &mut TestAppContext) {
    let running = start(true);
    let place = format!("run/{}/{}", running.id, running.run.clone().unwrap());
    let runs = (running.settings.parent().unwrap()).join("relays/runs");
    std::fs::rename(&runs, runs.with_file_name("aside")).unwrap();
    std::fs::write(&runs, "").unwrap();
    let (shell, cx) = restarted_at(cx, &running, &place);
    until(cx, "why the run is not shown", |cx| {
        has(cx, "relays-panel-unread")
    });
    assert_eq!(left_now(&shell, cx).remove(0).1.as_ref(), Some(&place));
}

/// The app started again with the Relays panel left at `place`.
fn restarted_at<'a>(
    cx: &'a mut TestAppContext,
    running: &Served<Fixture>,
    place: &str,
) -> (
    gpui::Entity<ahjo_app_shell::Shell>,
    &'a mut VisualTestContext,
) {
    let tab = json!({ "page": "relays", "name": "relays-panel", "place": place });
    ahjo_testkit::app::left_open(running.settings.parent().unwrap(), vec![tab], 0);
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (url, settings) = (running.url.clone(), running.settings.clone());
    cx.add_window_view(move |window, cx| {
        let pages = &[ahjo_relays_app::build as ahjo_app_kit::Build];
        ahjo_app_shell::start(pages, Some(url), Some(settings), window, cx)
    })
}

/// A fix the user reviews, sent back to the fixer up to three times.
const RELAY: &str = r#"schema = 7
id = "msn_fix"
slug = "fix"
title = "Fix"
rev = 1

[[input_card]]
id = "inp_bug"
title = "Bug"
inputs = [{ name = "report", kind = "text", required = true }]

[[step]]
id = "fmn_fix"
formation = "solo"
title = "Fix"
[step.brief]
goal = "Fix the bug."
[[step.input]]
id = "port_in"
label = "Report"
[[step.output]]
id = "port_out"
label = "Change"
[[step.seat]]
id = "seat_fix"
label = "Fixer"
harness = "openai-codex"
effort = "medium"

[[gate]]
id = "gate_review"
title = "Review"
kinds = ["user"]
criterion = "The change fixes the cause."

[[limit]]
id = "lim_tries"
title = "Tries"
scope = "fmn_fix"
attempts = 3
when_spent = "fail"

[[end]]
id = "end_done"
title = "Done"
outcome = "done"

[[wire]]
id = "edge_bug"
from = "inp_bug:out"
to = "fmn_fix:port_in"

[[wire]]
id = "edge_fixed"
from = "fmn_fix:port_out"
to = "gate_review:in"

[[wire]]
id = "edge_again"
from = "gate_review:fail"
to = "fmn_fix:port_in"

[[wire]]
id = "edge_done"
from = "gate_review:pass"
to = "end_done:in"
"#;

struct Fixture {
    relay: PathBuf,
    settings: PathBuf,
    run: Option<String>,
    hold: Arc<AtomicBool>,
}

/// The gate's judge, for a run.
const JUDGE: &str = r#"
[[step]]
id = "fmn_judge"
formation = "solo"
title = "Judge"
[step.brief]
goal = "Judge the fix."
[[step.input]]
id = "port_in"
label = "Fix"
[[step.output]]
id = "port_out"
label = "Verdict"
[[step.seat]]
id = "seat_judge"
label = "Judge"
harness = "openai-codex"
effort = "medium"

[[wire]]
id = "edge_judge"
from = "gate_review:judge"
to = "fmn_judge:port_in"

[[wire]]
id = "edge_verdict"
from = "fmn_judge:port_out"
to = "gate_review:judge"
"#;

fn start(with_run: bool) -> Served<Fixture> {
    // A run's gate is a check that nothing passes: nobody can start a run
    // on a gate the user decides, as the board's is.
    let check = "kinds = [\"code\"]\ncheck = \"output_absent\"\ncheck_version = \"1\"\ncheck_value = \"lab-fake output\"";
    let text = match with_run {
        true => RELAY.replace("kinds = [\"user\"]", check),
        false => RELAY.to_owned(),
    };
    start_on(text, with_run)
}

fn start_on(text: String, with_run: bool) -> Served<Fixture> {
    serve(move || async move {
        let hold = Arc::new(AtomicBool::new(true));
        let relays = Listing {
            build: Box::leak(Box::new({
                let hold = hold.clone();
                move |setup: &Setup| -> anyhow::Result<Built> {
                    ahjo_relays::build_with_executor(setup, Some(Box::new(Held(hold.clone()))))
                }
            })),
            ..ahjo_relays::LISTING
        };
        let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, relays], "")
            .await
            .unwrap();
        let dir = node.dir().join("relays/relays");
        std::fs::create_dir_all(&dir).unwrap();
        let relay = dir.join("fix.relay.toml");
        std::fs::write(&relay, text).unwrap();
        let run = if with_run {
            let answer = node
                .call(
                    "relay_run",
                    json!({"relay": "fix", "input": "inp_bug", "inputs": {"report": "it breaks"}, "cwd": node.dir()}),
                )
                .await
                .unwrap();
            Some(answer["run_id"].as_str().unwrap().to_owned())
        } else {
            None
        };
        let settings = node.dir().join("app.json");
        Started::new(
            node,
            Fixture {
                relay,
                settings,
                run,
                hold,
            },
        )
    })
}

fn open<'a>(cx: &'a mut TestAppContext, running: &Served<Fixture>) -> &'a mut VisualTestContext {
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (url, settings) = (running.url.clone(), running.settings.clone());
    let (_, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_relays_app::build],
            Some(url),
            Some(settings),
            window,
            cx,
        )
    });
    // A laptop's width: the board, the side panel and a card's panel (480
    // wide) all fit, as the cards the tests click must be on the page.
    cx.simulate_resize(size(px(1366.), px(768.)));
    cx
}

fn has(cx: &mut VisualTestContext, selector: &str) -> bool {
    bounds(cx, selector).is_some()
}

/// Opens the fixture's relay on the board.
fn open_relay(cx: &mut VisualTestContext, running: &Served<Fixture>) {
    let title = format!("relay-{}-fix", running.id);
    until(cx, "the relay listed", |cx| has(cx, &title));
    click(cx, &title);
    until(cx, "the board", |cx| has(cx, "relay-card-end_done"));
}

/// Whether the relay as saved holds `line`.
fn saved(running: &Served<Fixture>, line: &str) -> bool {
    std::fs::read_to_string(&running.relay)
        .unwrap()
        .lines()
        .any(|l| l.trim() == line)
}

#[gpui::test]
fn clicking_a_gate_opens_its_panel_where_its_attempts_are_set(cx: &mut TestAppContext) {
    let running = start(false);
    let cx = open(cx, &running);
    let title = format!("relay-{}-fix", running.id);
    until(cx, "the relay listed", |cx| has(cx, &title));
    click(cx, &title);
    // The fail exit carries the loop it starts.
    until(cx, "the gate's attempts on the board", |cx| {
        has(cx, "gate-tries-gate_review: ↺ up to 3 attempts")
    });
    click(cx, "relay-card-gate_review");
    until(cx, "the gate's panel", |cx| {
        has(cx, "decider-judge") && has(cx, "tries-more")
    });
    click(cx, "tries-more");
    until(cx, "four attempts saved", |_| {
        saved(&running, "attempts = 4")
    });
    until(cx, "four attempts on the board", |cx| {
        has(cx, "gate-tries-gate_review: ↺ up to 4 attempts")
    });
    click(cx, "tries-less");
    until(cx, "back to three", |_| saved(&running, "attempts = 3"));
    click(cx, "spent-best");
    until(cx, "the best goes on when they are spent", |_| {
        saved(&running, r#"when_spent = "best""#)
    });
    // The panel is the window's edge panel; Escape from inside it puts it
    // away, and so does its Close.
    assert!(has(cx, "card-panel"), "the gate's panel stands at the edge");
    click(cx, "step-title");
    cx.simulate_keystrokes("escape");
    until(cx, "Escape puts the panel away", |cx| {
        !has(cx, "card-panel")
    });
    click(cx, "relay-card-gate_review");
    until(cx, "the panel again", |cx| has(cx, "panel-close"));
    click(cx, "panel-close");
    until(cx, "Close puts it away", |cx| !has(cx, "card-panel"));
}

/// A card's panel is about that card: a click elsewhere on the page puts it
/// away, its edits saved, one on another card shows that card, and a pan
/// keeps it. A step added by that click comes after the card.
#[gpui::test]
fn a_click_outside_the_panel_closes_it(cx: &mut TestAppContext) {
    let running = start(false);
    let cx = open(cx, &running);
    open_relay(cx, &running);
    click(cx, "relay-card-gate_review");
    until(cx, "the gate's panel", |cx| has(cx, "decider-judge"));
    let empty = |cx: &mut VisualTestContext| {
        let board = bounds(cx, "relays-board").expect("the board");
        board.bottom_left() + gpui::point(px(30.), px(-90.))
    };
    // Moving the board is work beside the panel.
    let from = empty(cx);
    let to = from + gpui::point(px(40.), px(0.));
    cx.simulate_mouse_down(from, gpui::MouseButton::Left, gpui::Modifiers::none());
    cx.simulate_mouse_move(to, gpui::MouseButton::Left, gpui::Modifiers::none());
    cx.simulate_mouse_up(to, gpui::MouseButton::Left, gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(has(cx, "card-panel"), "a pan keeps the panel");
    // Another card takes its place.
    click(cx, "relay-card-fmn_fix");
    until(cx, "the step's panel", |cx| {
        has(cx, "step-title") && !has(cx, "decider-judge")
    });
    let at = empty(cx);
    cx.simulate_click(at, gpui::Modifiers::none());
    until(cx, "a click beside it closes it", |cx| {
        !has(cx, "card-panel")
    });
    // Clicked away from right after typing: saved, and the other card opens.
    let retitle = |cx: &mut VisualTestContext, title: &str| {
        click(cx, "relay-card-fmn_fix");
        until(cx, "the step's panel", |cx| {
            has(cx, "step-title") && !has(cx, "run-input-0")
        });
        click(cx, "step-title");
        cx.simulate_keystrokes("ctrl-a");
        cx.simulate_input(title);
    };
    retitle(cx, "Repair");
    click(cx, "canvas-start-inp_bug");
    until(cx, "the input's panel in its place", |cx| {
        has(cx, "run-input-0")
    });
    assert!(saved(&running, r#"title = "Repair""#));
    // Undo works on the open card, which stays.
    until(cx, "undo ready", |cx| has(cx, "undo"));
    click(cx, "undo");
    until(cx, "the title put back", |_| {
        !saved(&running, r#"title = "Repair""#)
    });
    assert!(has(cx, "card-panel"), "Undo leaves the panel open");
    // Add step closes the open step's panel too, and goes after that step.
    until(cx, "redo ready", |cx| has(cx, "redo"));
    retitle(cx, "Mend");
    click(cx, "new-step");
    until(cx, "a step after the one that was open", |_| {
        let relay = std::fs::read_to_string(&running.relay).unwrap();
        relay.matches(r#"from = "fmn_fix:port_out""#).count() == 2
    });
    assert!(saved(&running, r#"title = "Mend""#));
    // So does what the head's menu adds, though the menu's click closed the
    // panel: the limit is on the step that was open, not on the last one.
    until(cx, "the new step's panel", |cx| {
        has(cx, "card-panel") && has(cx, "board-ready")
    });
    click(cx, "relay-card-fmn_fix");
    until(cx, "the first step's panel", |cx| {
        has(cx, "step-title") && has(cx, "board-ready")
    });
    click(cx, "relay-more");
    until(cx, "the head's menu", |cx| has(cx, "menu-label-Add limit"));
    click(cx, "menu-label-Add limit");
    until(cx, "a limit on the step that was open", |_| {
        let relay = std::fs::read_to_string(&running.relay).unwrap();
        relay.matches(r#"scope = "fmn_fix""#).count() == 2
    });
}

/// Something else open in the panel, over the card.
struct Cover;
impl Render for Cover {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().debug_selector(|| "cover".into()).size_full()
    }
}
impl ahjo_app_kit::panel::PanelView for Cover {
    fn label(&self, _: &App) -> SharedString {
        "Cover".into()
    }
    fn head(&mut self, _: &mut Window, _: &mut Context<Self>) -> AnyElement {
        div().into_any_element()
    }
}

/// What a click elsewhere has no way to save keeps the panel open, which
/// says why.
#[gpui::test]
fn a_click_outside_keeps_what_was_not_saved(cx: &mut TestAppContext) {
    let running = start(false);
    let cx = open(cx, &running);
    open_relay(cx, &running);
    let beside = |cx: &mut VisualTestContext| {
        let board = bounds(cx, "relays-board").expect("the board");
        let at = board.bottom_left() + gpui::point(px(30.), px(-90.));
        cx.simulate_click(at, gpui::Modifiers::none());
    };
    // Tall, so that the ports at the panel's foot can be clicked.
    cx.simulate_resize(size(px(1366.), px(2000.)));
    // A label for a port that was never added is in no write.
    click(cx, "relay-card-fmn_fix");
    until(cx, "the step's panel", |cx| has(cx, "step-more"));
    click(cx, "step-more");
    until(cx, "the port's label", |cx| has(cx, "port-label"));
    click(cx, "port-label");
    cx.simulate_input("Notes");
    cx.simulate_keystrokes("ctrl-a ctrl-c");
    let typed = cx.read_from_clipboard().and_then(|v| v.text());
    assert_eq!(typed.as_deref(), Some("Notes"));
    beside(cx);
    until(cx, "the port said to be missing", |cx| {
        has(
            cx,
            "step-error-The new port is not added yet. Press + Input port or + Output port, or clear its label and kind.",
        )
    });
    assert!(has(cx, "card-panel"));
    // Under a tab it stays, also when another card is clicked, which waits
    // for it.
    let cover = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            let shell = window
                .root::<ahjo_app_shell::Shell>()
                .flatten()
                .expect("the shell");
            let host = Host::new(shell.read(cx).hub()).for_page("relays", &[]);
            let cover = cx.new(|_| Cover);
            host.show_panel(ahjo_app_kit::panel::Panel::new("cover", cover), cx);
        });
    };
    cover(cx);
    until(cx, "a tab over it", |cx| {
        has(cx, "cover") && has(cx, "card-panel")
    });
    click(cx, "relay-card-gate_review");
    until(cx, "the unsaved card kept", |cx| has(cx, "port-label"));
    click(cx, "panel-tab-close-relays/cover");
    until(cx, "alone again", |cx| !has(cx, "panel-tab-relays/cover"));
    click(cx, "port-label");
    cx.simulate_keystrokes("ctrl-a backspace");
    beside(cx);
    until(cx, "closed once it is cleared", |cx| !has(cx, "card-panel"));
    // A card closed under a tab leaves the keyboard in the panel: the same
    // key closes that tab next.
    cover(cx);
    until(cx, "something else open", |cx| has(cx, "cover"));
    click(cx, "relay-card-fmn_fix");
    until(cx, "the card under it", |cx| has(cx, "card-panel"));
    assert!(has(cx, "cover") && !has(cx, "panel-tab-relays/card"));
    let card = ahjo_testkit::app::held_still(cx, "panel-under");
    // Clear of the grip on the panel's edge.
    let corner = card.origin + gpui::point(px(30.), px(4.));
    cx.simulate_click(corner, gpui::Modifiers::none());
    cx.simulate_keystrokes("ctrl-w");
    until(cx, "the card closed", |cx| {
        has(cx, "cover") && !has(cx, "card-panel")
    });
    cx.simulate_keystrokes("ctrl-w");
    until(cx, "the other closed too", |cx| {
        !has(cx, "panel-tab-relays/cover")
    });
}

/// A run blocked at a gate that gave no verdict has reached it (ahjo-athh).
#[gpui::test]
fn a_gate_the_run_is_blocked_at_says_so(cx: &mut TestAppContext) {
    let judged = RELAY.replace("kinds = [\"user\"]", "kinds = [\"judge\"]");
    // The lab's judge says nothing a verdict can be read from.
    let running = start_on(format!("{judged}{JUDGE}"), true);
    running.hold.store(false, Ordering::SeqCst);
    let run = running.run.clone().unwrap();
    let cx = open(cx, &running);
    let row = format!("run-row-{run}");
    until(cx, "the run under Blocked", |cx| {
        has(cx, "relays-section-blocked") && has(cx, &row)
    });
    click(cx, &row);
    until(cx, "the run's view", |cx| has(cx, "run-graph"));
    click(cx, "run-graph");
    until(cx, "the gate on the run's board", |cx| {
        has(cx, "relay-card-gate_review")
    });
    click(cx, "relay-card-gate_review");
    until(cx, "the block in the gate's details", |cx| {
        has(cx, "gate-run-blocked")
    });
    assert!(!has(cx, "gate-run-not-reached"));
}

#[gpui::test]
fn a_runs_gate_says_which_attempt_the_work_is_on(cx: &mut TestAppContext) {
    let running = start(true);
    let run = running.run.clone().unwrap();
    let cx = open(cx, &running);
    let row = format!("run-row-{run}");
    until(cx, "the run listed", |cx| has(cx, &row));
    click(cx, &row);
    until(cx, "the run's view", |cx| has(cx, "run-graph"));
    click(cx, "run-graph");
    until(cx, "the second attempt", |cx| {
        has(cx, "gate-tries-gate_review: ↺ attempt 2 of 3")
    });
    // In a run the gate opens its details beside it; no panel.
    click(cx, "relay-card-gate_review");
    until(cx, "the plan on the gate's card", |cx| {
        has(cx, "run-details")
            && has(
                cx,
                "run-fact: Goes back to Fix, up to 3 attempts; then the run fails",
            )
    });
    assert!(!has(cx, "card-panel"));
    assert!(!has(cx, "tries-more") && !has(cx, "step-save"));
    running.hold.store(false, Ordering::SeqCst);
    until(cx, "the third attempt", |cx| {
        has(cx, "gate-tries-gate_review: ↺ attempt 3 of 3")
    });
    // The input says what the run was given; the end, whether it ended
    // there. A press outside a card only closes it.
    cx.simulate_keystrokes("escape");
    until(cx, "the gate's card closed", |cx| !has(cx, "run-details"));
    click(cx, "relay-card-inp_bug");
    until(cx, "what the run was given", |cx| {
        has(cx, "run-given-report: it breaks")
    });
    click(cx, "popup-close");
    until(cx, "× closed the input's card", |cx| {
        !has(cx, "run-details")
    });
    click(cx, "relay-card-end_done");
    until(cx, "the end's card", |cx| {
        has(cx, "run-fact: Has not ended here")
    });
    cx.simulate_keystrokes("escape");
    until(cx, "put away", |cx| !has(cx, "run-details"));
    assert!(!has(cx, "card-panel"));
}

#[gpui::test]
fn an_ends_panel_says_how_a_run_ends_there(cx: &mut TestAppContext) {
    let running = start(false);
    let cx = open(cx, &running);
    open_relay(cx, &running);
    click(cx, "relay-card-end_done");
    until(cx, "the end's panel", |cx| has(cx, "outcome-rejected"));
    assert!(
        !has(cx, "step-goal"),
        "an end has no words beyond its title"
    );
    click(cx, "outcome-rejected");
    until(cx, "rejected saved", |_| {
        saved(&running, r#"outcome = "rejected""#)
    });
}

#[gpui::test]
fn an_inputs_panel_says_what_a_run_takes(cx: &mut TestAppContext) {
    let running = start(false);
    // The card also gives an output, with a long explanation.
    let takes = r#"inputs = [{ name = "report", kind = "text", required = true }]"#;
    let gives = r#"outputs = [{ name = "change", kind = "text", required = false, from = "fmn_fix:port_out", description = "What was changed and why, the files it touches, how it was tried and what was left for later, so that the next person need not ask." }]"#;
    let relay = RELAY.replace(takes, &format!("{takes}\n{gives}"));
    std::fs::write(&running.relay, relay).unwrap();
    let cx = open(cx, &running);
    open_relay(cx, &running);
    // The ▶ starts a run; the names under it open the card's panel.
    click(cx, "canvas-start-inp_bug");
    until(cx, "the input's panel", |cx| has(cx, "run-input-0"));
    // What a run takes is the card's own: one more, named and saved.
    assert!(has(cx, "run-input-0") && !has(cx, "run-input-1"));
    click(cx, "add-input");
    until(cx, "a blank input", |cx| has(cx, "input-name-1"));
    click(cx, "input-name-1");
    cx.simulate_input("severity");
    // A long explanation wraps: its field grows with it.
    let tall = |cx: &mut VisualTestContext| bounds(cx, "input-about-1").unwrap().size.height;
    let one_line = tall(cx);
    let output = bounds(cx, "output-about-0").unwrap().size.height;
    assert!(output > one_line * 2., "so does one already written");
    click(cx, "input-about-1");
    cx.simulate_input(&"how much it hurts whoever meets it, ".repeat(6));
    cx.run_until_parked();
    assert!(tall(cx) > one_line * 2., "it is read whole");
    click(cx, "input-optional-1");
    click(cx, "step-save");
    until(cx, "the input saved", |_| {
        let relay = std::fs::read_to_string(&running.relay).unwrap();
        relay
            .split_once(r#"name = "severity""#)
            .is_some_and(|(_, rest)| {
                rest.contains("how much it hurts") && !rest.contains("required = true")
            })
    });
    // A notification, the default, is the only way to ask about a gate
    // he decides: no choice is offered.
    click(cx, "canvas-start-inp_bug");
    until(cx, "the panel again", |cx| has(cx, "run-input-0"));
    assert!(!has(cx, "channel-session"));
}

#[gpui::test]
fn a_click_on_a_wire_opens_its_panel_where_it_comes_off(cx: &mut TestAppContext) {
    let running = start(false);
    let cx = open(cx, &running);
    open_relay(cx, &running);
    // Just short of the end's way in, on the wire from the gate's pass.
    // The board moves when a panel opens beside it, so the wire is found
    // again each time.
    let on_wire = |cx: &mut VisualTestContext| {
        let port = bounds(cx, "relay-port-end_done:in").unwrap();
        gpui::point(port.left() - gpui::px(8.), port.center().y)
    };
    let at = on_wire(cx);
    cx.simulate_click(at, gpui::Modifiers::none());
    until(cx, "the wire's panel", |cx| has(cx, "wire-from"));
    assert!(has(cx, "wire-to"));
    // Each end opens its card's panel in its place.
    click(cx, "wire-from");
    until(cx, "the gate's panel", |cx| has(cx, "decider-judge"));
    let at = on_wire(cx);
    cx.simulate_click(at, gpui::Modifiers::none());
    until(cx, "the wire's panel again", |cx| has(cx, "wire-delete"));
    click(cx, "wire-delete");
    until(cx, "the wire gone", |_| {
        !saved(&running, r#"id = "edge_done""#)
    });
    until(cx, "its panel put away", |cx| !has(cx, "card-panel"));
}

/// Whether an action stands in the relay's head, on the line with its
/// menu, rather than hidden under it.
fn in_head(cx: &mut VisualTestContext, selector: &str) -> bool {
    let more = bounds(cx, "relay-more").expect("the head's menu");
    bounds(cx, selector).is_some_and(|at| at.top() < more.bottom())
}

/// A narrow head keeps the relay's name, Start and its menu: what has no
/// room beside them goes into the menu, Activity first, rather than being
/// cut off at the window's edge, from the first frame at that width. The
/// menu offers what it took first, together, before its own rows.
#[gpui::test]
fn a_narrow_head_puts_what_has_no_room_into_its_menu(cx: &mut TestAppContext) {
    let running = start(false);
    let cx = open(cx, &running);
    open_relay(cx, &running);
    until(cx, "Activity in the head", |cx| in_head(cx, "relay-flow"));
    assert!(in_head(cx, "new-step"));
    cx.simulate_resize(size(px(560.), px(768.)));
    // The one frame drawn at the new width already leaves Activity out.
    assert!(!in_head(cx, "relay-flow"));
    let edge = cx.update(|window, _| window.viewport_size().width);
    let more = bounds(cx, "relay-more").unwrap();
    assert!(more.right() <= edge, "{more:?} past {edge:?}");
    // Whatever stays in the head ends before the menu does; what has no
    // room is not drawn at all.
    let step = bounds(cx, "new-step");
    assert!(step.is_none_or(|step| step.right() <= more.left()));
    let step_folded = step.is_none();
    click(cx, "relay-more");
    until(cx, "Activity among the menu's rows", |cx| {
        has(cx, "menu-label-Activity") || has(cx, "menu-label-Hide activity")
    });
    let activity = bounds(cx, "menu-label-Activity")
        .or_else(|| bounds(cx, "menu-label-Hide activity"))
        .unwrap();
    let gate = bounds(cx, "menu-label-Add gate").unwrap();
    assert!(
        activity.top() < gate.top(),
        "{activity:?} not above {gate:?}"
    );
    if step_folded {
        let step = bounds(cx, "menu-label-Add step").unwrap();
        assert!(
            step.top() < activity.top(),
            "{step:?} not above {activity:?}"
        );
    }
    cx.simulate_resize(size(px(1366.), px(768.)));
    cx.simulate_keystrokes("escape");
    until(cx, "Activity back in the head", |cx| {
        in_head(cx, "relay-flow")
    });
}

/// The first panel's tabs as the settings keep them now: each one's label
/// and place.
fn left_now(
    shell: &gpui::Entity<ahjo_app_shell::Shell>,
    cx: &mut VisualTestContext,
) -> Vec<(String, Option<String>)> {
    shell.update(cx, |s, cx| {
        s.hub().update(cx, |h, cx| {
            h.keep_panels(cx);
            let kept = h.settings.panels.clone().expect("a panel is kept");
            let tabs = kept.all[0].parts[0].tabs.iter();
            tabs.map(|t| (t.label.clone(), t.place.clone())).collect()
        })
    })
}

#[gpui::test]
fn after_a_restart_the_relays_are_at_the_view_they_had(cx: &mut TestAppContext) {
    let running = start(true);
    let place = format!("run/{}/{}", running.id, running.run.clone().unwrap());
    let (shell, cx) = restarted_at(cx, &running, &place);
    until(cx, "the run in the panel", |cx| {
        let tab = left_now(&shell, cx).remove(0);
        tab.0 != ahjo_testkit::app::LEFT_TAB && tab.1.as_ref() == Some(&place)
    });
}

/// A run deleted while the app was closed is not waited for: the panel is at
/// the list once the node's runs are listed, also while another cannot be
/// read.
#[gpui::test]
fn after_a_restart_the_relays_leave_a_run_that_is_gone(cx: &mut TestAppContext) {
    leaves_a_gone_run(cx, false);
}

#[gpui::test]
fn a_run_that_is_gone_is_left_beside_one_that_cannot_be_read(cx: &mut TestAppContext) {
    leaves_a_gone_run(cx, true);
}

fn leaves_a_gone_run(cx: &mut TestAppContext, other_is_torn: bool) {
    let running = start(true);
    if other_is_torn {
        let id = running.run.clone().unwrap();
        let runs = (running.settings.parent().unwrap()).join("relays/runs");
        std::fs::write(runs.join(format!("{id}.ndjson")), "not a run\n").unwrap();
    }
    let place = format!("run/{}/gone", running.id);
    let (shell, cx) = restarted_at(cx, &running, &place);
    until(cx, "the panel at the list", |cx| {
        let tab = left_now(&shell, cx).remove(0);
        tab.0 != ahjo_testkit::app::LEFT_TAB && tab.1.is_none()
    });
}
