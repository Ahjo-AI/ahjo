#![cfg(unix)]
mod common;
use ahjo_app_kit::link::client::LinkState;
use ahjo_app_kit::{Ask, Host};
use ahjo_node_kit::{Area, Built, Listing, NodeClient, Setup};
use ahjo_testkit::app::{Served, Started, serve, until};
use ahjo_testkit::{node::Node, sessions};
use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const AREAS: &[Listing] = &[sessions::LISTING, ahjo_issue::LISTING, ahjo_relays::LISTING];
fn start() -> Served<()> {
    serve(move || async move {
        let node = Node::start(AREAS, "").await.unwrap();
        let folder = node.dir().join("relays/relays");
        std::fs::create_dir_all(&folder).unwrap();
        let relay = include_str!("fixtures/solo-lab.relay.toml").replace("[[step]]", "[[input_card]]\nid = \"inp_other\"\ntitle = \"Other input\"\ngoal = \"Alternative\"\ninputs = [{ name = \"second\", kind = \"text\", required = false }]\n\n[[step]]");
        std::fs::write(folder.join("hello.relay.toml"), relay).unwrap();
        Started::new(node, ())
    })
}
#[gpui::test]
fn canvas_ports_drag_move_zoom_and_undo(cx: &mut TestAppContext) {
    let running = start();
    let settings = std::env::temp_dir()
        .join(format!("ahjo-canvas-{}", std::process::id()))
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
    until(cx, "link", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub().read(cx).fleet.here().state == LinkState::Open
        })
    });
    let relay = format!("relay-{}-hello", running.id);
    until(cx, "relay", |cx| {
        cx.debug_bounds(Box::leak(relay.clone().into_boxed_str()))
            .is_some()
    });
    let click = |cx: &mut VisualTestContext, id: &str| {
        let at = cx
            .debug_bounds(Box::leak(id.to_string().into_boxed_str()))
            .expect(id)
            .center();
        cx.simulate_click(at, Modifiers::none());
    };
    click(cx, &relay);
    until(cx, "canvas", |cx| {
        cx.debug_bounds("relay-card-fmn_work").is_some()
    });
    click(cx, "canvas-fit");
    cx.run_until_parked();
    let play = cx.debug_bounds("canvas-play-inp_other").unwrap().center();
    let canvas_bounds = cx.debug_bounds("relay-canvas").unwrap();
    assert!(
        play.x >= canvas_bounds.origin.x
            && play.x <= canvas_bounds.origin.x + canvas_bounds.size.width
            && play.y >= canvas_bounds.origin.y
            && play.y <= canvas_bounds.origin.y + canvas_bounds.size.height,
        "input play must be within canvas: {play:?}, {canvas_bounds:?}"
    );
    let before = cx.debug_bounds("relay-card-fmn_work").unwrap();
    let output = cx.debug_bounds("relay-port-fmn_work:port_out").unwrap();
    assert!(
        output.center().x >= before.origin.x
            && output.center().x <= before.origin.x + before.size.width + px(12.)
    );
    let start = before.center();
    let end = point(start.x + px(45.), start.y + px(25.));
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    let rt = tokio::runtime::Runtime::new().unwrap();
    let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let layout = rt
            .block_on(common::call(
                &client,
                "layout_show",
                serde_json::json!({"relay":"hello"}),
            ))
            .unwrap();
        if layout["layout"]["card"]
            .as_array()
            .is_some_and(|a| a.iter().any(|n| n["id"] == "fmn_work"))
        {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    until(cx, "move acknowledged", |cx| {
        cx.debug_bounds("undo").is_some()
    });
    let moved = cx.debug_bounds("relay-card-fmn_work").unwrap();
    assert!(moved.origin.x > before.origin.x);
    click(cx, "undo");
    until(cx, "undo move", |cx| {
        cx.debug_bounds("relay-card-fmn_work")
            .is_some_and(|b| (f32::from(b.origin.x) - f32::from(before.origin.x)).abs() < 2.)
    });
    let canvas = cx.debug_bounds("relay-canvas").unwrap();
    let background = point(canvas.origin.x + px(10.), canvas.origin.y + px(20.));
    let pan_end = point(background.x + px(20.), background.y + px(10.));
    let before_pan = cx.debug_bounds("relay-card-fmn_work").unwrap();
    cx.simulate_mouse_down(background, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(pan_end, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(pan_end, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("relay-card-fmn_work").unwrap().origin.x > before_pan.origin.x);
    click(cx, "canvas-fit");
    cx.run_until_parked();
    let old_width = cx.debug_bounds("relay-card-fmn_work").unwrap().size.width;
    click(cx, "canvas-in");
    cx.run_until_parked();
    assert!(cx.debug_bounds("relay-card-fmn_work").unwrap().size.width > old_width);
    click(cx, "canvas-fit");
    cx.run_until_parked();
    let to = cx.debug_bounds("relay-port-end_done:in").unwrap().center();
    // The existing input can be lifted and dropped on the background, then reconnected.
    cx.simulate_mouse_down(to, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        point(to.x - px(20.), to.y + px(80.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_up(
        point(to.x - px(20.), to.y + px(80.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let doc = rt
            .block_on(common::call(
                &client,
                "relay_show",
                serde_json::json!({"relay":"hello","full":true}),
            ))
            .unwrap();
        if !doc["relay"]["wire"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["to"] == "end_done:in")
        {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    until(cx, "unwire acknowledged and validation refreshed", |cx| {
        cx.debug_bounds("undo").is_some() && cx.debug_bounds("relay-validation-complete").is_some()
    });
    click(cx, "canvas-fit");
    cx.run_until_parked();
    click(cx, "canvas-in");
    cx.run_until_parked();
    let before_wire = cx.debug_bounds("relay-card-fmn_work").unwrap();
    let from = cx
        .debug_bounds("relay-port-fmn_work:port_out")
        .unwrap()
        .center();
    let to = cx.debug_bounds("relay-port-end_done:in").unwrap().center();
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let doc = rt
            .block_on(common::call(
                &client,
                "relay_show",
                serde_json::json!({"relay":"hello","full":true}),
            ))
            .unwrap();
        if doc["relay"]["wire"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["to"] == "end_done:in")
        {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    until(cx, "wire acknowledged and validation refreshed", |cx| {
        cx.debug_bounds("undo").is_some() && cx.debug_bounds("relay-validation-complete").is_some()
    });
    let after_wire = cx.debug_bounds("relay-card-fmn_work").unwrap();
    assert!((f32::from(after_wire.origin.x) - f32::from(before_wire.origin.x)).abs() < 1.);
    assert!((f32::from(after_wire.origin.y) - f32::from(before_wire.origin.y)).abs() < 1.);
    assert!((f32::from(after_wire.size.width) - f32::from(before_wire.size.width)).abs() < 1.);
    let before_create = after_wire;
    let canvas = cx.debug_bounds("relay-canvas").unwrap();
    let at = point(canvas.origin.x + px(20.), canvas.origin.y + px(20.));
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    until(cx, "context menu", |cx| {
        cx.debug_bounds("menu-label-Gate").is_some()
    });
    cx.simulate_keystrokes("escape");
    until(cx, "menu closed with Escape", |cx| {
        cx.debug_bounds("menu-label-Gate").is_none()
    });
    let canvas = cx.debug_bounds("relay-canvas").unwrap();
    let at = point(canvas.origin.x + px(20.), canvas.origin.y + px(20.));
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    until(cx, "context menu reopened", |cx| {
        cx.debug_bounds("menu-label-Gate").is_some()
    });
    click(cx, "menu-label-Gate");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let doc = rt
            .block_on(common::call(
                &client,
                "relay_show",
                serde_json::json!({"relay":"hello","full":true}),
            ))
            .unwrap();
        if !doc["relay"]["gate"].as_array().unwrap().is_empty() {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    until(cx, "new gate acknowledged", |cx| {
        cx.debug_bounds("undo").is_some()
    });
    let after_create = cx.debug_bounds("relay-card-fmn_work").unwrap();
    assert!((f32::from(after_create.origin.x) - f32::from(before_create.origin.x)).abs() < 1.);
    assert!((f32::from(after_create.origin.y) - f32::from(before_create.origin.y)).abs() < 1.);
    assert!((f32::from(after_create.size.width) - f32::from(before_create.size.width)).abs() < 1.);
}

/// Cards a person placed stay where they were placed when the board is
/// loaded again; only Arrange's places give way to the room (ahjo-jlr).
#[gpui::test]
fn a_board_placed_by_hand_keeps_its_places_when_loaded_again(cx: &mut TestAppContext) {
    let running = serve(move || async move {
        let node = Node::start(AREAS, "").await.unwrap();
        let folder = node.dir().join("relays/relays");
        std::fs::create_dir_all(&folder).unwrap();
        let relay = include_str!("fixtures/solo-lab.relay.toml");
        std::fs::write(folder.join("hello.relay.toml"), relay).unwrap();
        let other = relay.replace("id = \"msn_hello\"", "id = \"msn_other\"");
        std::fs::write(folder.join("other.relay.toml"), other).unwrap();
        Started::new(node, ())
    });
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[ahjo_relays_app::build], Some(url), None, window, cx)
    });
    let relay = |slug: &str| -> &'static str {
        Box::leak(format!("relay-{}-{slug}", running.id).into_boxed_str())
    };
    let click = |cx: &mut VisualTestContext, id: &'static str| {
        let at = cx.debug_bounds(id).expect(id).center();
        cx.simulate_click(at, Modifiers::none());
    };
    until(cx, "relays listed", |cx| {
        cx.debug_bounds(relay("hello")).is_some() && cx.debug_bounds(relay("other")).is_some()
    });
    click(cx, relay("hello"));
    until(cx, "canvas", |cx| {
        cx.debug_bounds("relay-card-fmn_work").is_some()
    });
    click(cx, "canvas-fit");
    cx.run_until_parked();
    let left_of_input = |cx: &mut VisualTestContext| {
        let step = cx.debug_bounds("relay-card-fmn_work").unwrap().center().x;
        let input = cx.debug_bounds("relay-card-inp_hello").unwrap().center().x;
        step < input
    };
    assert!(
        !left_of_input(cx),
        "the reading rows put the step after its input"
    );

    // Whether the node's layout says a person placed the cards.
    let rt = tokio::runtime::Runtime::new().unwrap();
    let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
    let by_hand = |want: bool| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let shown = rt
                .block_on(common::call(
                    &client,
                    "layout_show",
                    serde_json::json!({"relay":"hello"}),
                ))
                .unwrap();
            if shown["layout"]["by_hand"].as_bool().unwrap_or(false) == want {
                return;
            }
            assert!(Instant::now() < deadline, "by_hand never {want}: {shown}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    // The step goes to the left of its input, by hand.
    let drag = |cx: &mut VisualTestContext| {
        let step = cx.debug_bounds("relay-card-fmn_work").unwrap();
        let input = cx.debug_bounds("relay-card-inp_hello").unwrap();
        let start = step.center();
        let end = point(input.origin.x - step.size.width, start.y);
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    };
    drag(cx);
    until(cx, "move saved", |cx| cx.debug_bounds("undo").is_some());
    by_hand(true);
    assert!(left_of_input(cx), "moved by hand");
    // Undone, the places are nobody's again, as they were.
    click(cx, "undo");
    by_hand(false);
    until(cx, "the reading rows again", |cx| !left_of_input(cx));
    drag(cx);
    by_hand(true);
    until(cx, "moved by hand again", |cx| left_of_input(cx));

    // Another relay, then this one again: the board is loaded anew.
    click(cx, relay("other"));
    until(cx, "the other relay", |cx| {
        cx.debug_bounds("undo").is_none() && cx.debug_bounds("relay-card-fmn_work").is_some()
    });
    click(cx, relay("hello"));
    until(cx, "this relay again", |cx| {
        cx.debug_bounds("relay-card-fmn_work").is_some()
    });
    click(cx, "canvas-fit");
    cx.run_until_parked();
    assert!(
        left_of_input(cx),
        "the places set by hand were laid out again"
    );
}

/// A card carried off the board and let go there, over the relays list,
/// keeps its move: the drag follows the pointer across the window and ends
/// where the button came up (ahjo-c2hi.2, `drag::Held`). It used to hear only
/// the board, so the card went back and the move was lost.
#[gpui::test]
fn a_card_let_go_off_the_board_keeps_its_move(cx: &mut TestAppContext) {
    let running = start();
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[ahjo_relays_app::build], Some(url), None, window, cx)
    });
    let relay: &'static str = Box::leak(format!("relay-{}-hello", running.id).into_boxed_str());
    until(cx, "relay", |cx| cx.debug_bounds(relay).is_some());
    let at = cx.debug_bounds(relay).unwrap().center();
    cx.simulate_click(at, Modifiers::none());
    until(cx, "canvas", |cx| {
        cx.debug_bounds("relay-card-fmn_work").is_some()
    });
    let fit = cx.debug_bounds("canvas-fit").unwrap().center();
    cx.simulate_click(fit, Modifiers::none());
    cx.run_until_parked();
    let board = cx.debug_bounds("relay-canvas").unwrap();
    let before = cx.debug_bounds("relay-card-fmn_work").unwrap();
    let start = before.center();
    // Left of the board, over the list of relays.
    let off = point(board.origin.x - px(40.), start.y);
    assert!(
        board.origin.x > px(60.),
        "the relays list stands left of the board: {board:?}"
    );
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        point(start.x - px(20.), start.y),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_move(off, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(off, MouseButton::Left, Modifiers::none());
    until(cx, "the move is saved", |cx| {
        cx.debug_bounds("undo").is_some()
    });
    let after = cx.debug_bounds("relay-card-fmn_work").unwrap();
    let carried = f32::from(before.origin.x - after.origin.x);
    assert!(
        (carried - f32::from(start.x - off.x)).abs() < 2.,
        "the card stays where it was let go: carried {carried}px of {}",
        f32::from(start.x - off.x)
    );
}

/// Delete right after moving a card is about that card, not the relay
/// (ahjo-5qzm); once the board is pressed, it is about the relay again.
#[gpui::test]
fn delete_after_moving_a_card_asks_about_that_card(cx: &mut TestAppContext) {
    let running = start();
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[ahjo_relays_app::build], Some(url), None, window, cx)
    });
    let relay: &'static str = Box::leak(format!("relay-{}-hello", running.id).into_boxed_str());
    until(cx, "relay", |cx| cx.debug_bounds(relay).is_some());
    ahjo_testkit::app::click(cx, relay);
    until(cx, "canvas", |cx| {
        cx.debug_bounds("relay-card-fmn_work").is_some()
    });
    ahjo_testkit::app::click(cx, "canvas-fit");
    let from = cx.debug_bounds("relay-card-fmn_work").unwrap().center();
    let to = point(from.x, from.y + px(60.));
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    until(cx, "the move is saved", |cx| {
        cx.debug_bounds("undo").is_some()
    });
    // An agent's edit has the relay read again; the card stays chosen.
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
    runtime.block_on(async {
        let args = serde_json::json!({"relay":"hello", "full":true});
        let shown = common::call(&client, "relay_show", args).await.unwrap();
        let args = serde_json::json!({
            "relay":"hello", "rev":shown["relay"]["rev"], "changes":[{"title":"Changed elsewhere"}]
        });
        common::call(&client, "relay_edit", args).await.unwrap();
    });
    until(cx, "read again", |cx| {
        cx.debug_bounds("pane-title-Changed elsewhere").is_some()
            && cx.debug_bounds("relay-card-fmn_work").is_some()
    });
    cx.simulate_keystrokes("delete");
    until(cx, "asked about the step", |cx| {
        cx.debug_bounds("menu-label-Delete step").is_some()
    });
    assert!(cx.debug_bounds("menu-label-Delete relay").is_none());
    cx.simulate_keystrokes("escape");
    until(cx, "let go", |cx| cx.debug_bounds("popup").is_none());
    assert!(cx.debug_bounds("relay-card-fmn_work").is_some());
    cx.simulate_keystrokes("delete");
    until(cx, "asked again", |cx| {
        cx.debug_bounds("menu-label-Delete step").is_some()
    });
    cx.simulate_keystrokes("enter");
    until(cx, "only the step is gone", |cx| {
        cx.debug_bounds("relay-card-fmn_work").is_none()
            && cx.debug_bounds("relay-card-end_done").is_some()
    });

    // Another card moved, then the empty board pressed: the key is the
    // relay's again, though that card is still there.
    let from = cx.debug_bounds("relay-card-end_done").unwrap().center();
    let to = point(from.x, from.y + px(40.));
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.simulate_keystrokes("delete");
    until(cx, "asked about the end", |cx| {
        cx.debug_bounds("menu-label-Delete end").is_some()
    });
    cx.simulate_keystrokes("escape");
    until(cx, "let go again", |cx| cx.debug_bounds("popup").is_none());
    let board = cx.debug_bounds("relay-canvas").unwrap();
    let empty = point(board.origin.x + px(12.), board.origin.y + px(6.));
    cx.simulate_click(empty, Modifiers::none());
    cx.simulate_keystrokes("delete");
    until(cx, "asked about the relay", |cx| {
        cx.debug_bounds("menu-label-Delete relay").is_some()
    });
}

/// Writes to a relay wait while `is_held`, as on a slow node, those of all but
/// its cards' places also while `holds_edits`, and the write of number
/// `holds_from` and those after it until that is 0 again; the places are then
/// refused if `refuses_places`.
#[derive(Default)]
struct Slow {
    is_held: AtomicBool,
    holds_edits: AtomicBool,
    refuses_places: AtomicBool,
    /// An edit is answered only once the pages have long heard of it.
    answers_late: AtomicBool,
    holds_from: AtomicUsize,
    waiting: AtomicUsize,
    /// The relay's own file, once the node has it.
    file: std::sync::OnceLock<std::path::PathBuf>,
}
struct SlowArea(Arc<dyn Area>, Arc<Slow>);
impl Area for SlowArea {
    fn routes(&self) -> axum::Router {
        self.0.routes()
    }
    fn commands(&self) -> Vec<ahjo_node_kit::Command> {
        let mut commands = self.0.commands();
        for command in &mut commands {
            if command.name == "relay_edit" || command.name == "layout_edit" {
                let (original, slow) = (command.call.clone(), self.1.clone());
                let is_places = command.name == "layout_edit";
                command.call = Arc::new(move |args| {
                    let (original, slow) = (original.clone(), slow.clone());
                    Box::pin(async move {
                        let number = slow.waiting.fetch_add(1, Ordering::SeqCst) + 1;
                        let is_after = |from: usize| from != 0 && number >= from;
                        while slow.is_held.load(Ordering::SeqCst)
                            || is_after(slow.holds_from.load(Ordering::SeqCst))
                            || (!is_places && slow.holds_edits.load(Ordering::SeqCst))
                        {
                            tokio::time::sleep(Duration::from_millis(5)).await;
                        }
                        if is_places && slow.refuses_places.load(Ordering::SeqCst) {
                            return Err(ahjo_core::Error::new("io", "The disk is full."));
                        }
                        let answer = original(args).await;
                        if slow.answers_late.load(Ordering::SeqCst) {
                            tokio::time::sleep(Duration::from_secs(1)).await;
                        }
                        answer
                    })
                });
            }
        }
        commands
    }
    fn channel(&self, client: ahjo_node_kit::Client) -> Option<Box<dyn ahjo_node_kit::Channel>> {
        self.0.channel(client)
    }
    fn stop(&self) -> ahjo_node_kit::BoxFuture<'_, ()> {
        self.0.stop()
    }
}
fn start_slow(slow: &Arc<Slow>) -> Served<()> {
    let slow = slow.clone();
    serve(move || async move {
        let told = slow.clone();
        let build = move |setup: &Setup| {
            let slow = slow.clone();
            Ok(match (ahjo_relays::LISTING.build)(setup)? {
                Built::Now(area) => Built::Now(Arc::new(SlowArea(area, slow))),
                Built::Then(finish) => Built::Then(Box::new(move |provided| {
                    Ok(Arc::new(SlowArea(finish(provided)?, slow)))
                })),
            })
        };
        let relays = Listing {
            build: Box::leak(Box::new(build)),
            ..ahjo_relays::LISTING
        };
        let areas = [sessions::LISTING, ahjo_issue::LISTING, relays];
        let node = Node::start(&areas, "").await.unwrap();
        let folder = node.dir().join("relays/relays");
        std::fs::create_dir_all(&folder).unwrap();
        let relay = include_str!("fixtures/solo-lab.relay.toml");
        std::fs::write(folder.join("hello.relay.toml"), relay).unwrap();
        told.file.set(folder.join("hello.relay.toml")).unwrap();
        Started::new(node, ())
    })
}

/// A delete said yes to while the card's move is still being saved is done
/// once it is (ahjo-5qzm, from its review).
#[gpui::test]
fn a_card_deleted_while_its_move_is_saved_goes(cx: &mut TestAppContext) {
    let slow = Arc::new(Slow::default());
    let running = start_slow(&slow);
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[ahjo_relays_app::build], Some(url), None, window, cx)
    });
    let relay: &'static str = Box::leak(format!("relay-{}-hello", running.id).into_boxed_str());
    until(cx, "relay", |cx| cx.debug_bounds(relay).is_some());
    ahjo_testkit::app::click(cx, relay);
    until(cx, "canvas", |cx| {
        cx.debug_bounds("relay-card-fmn_work").is_some()
    });
    ahjo_testkit::app::click(cx, "canvas-fit");
    slow.is_held.store(true, Ordering::SeqCst);
    let from = cx.debug_bounds("relay-card-fmn_work").unwrap().center();
    let to = point(from.x, from.y + px(60.));
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    until(cx, "the move is being saved", |_| {
        slow.waiting.load(Ordering::SeqCst) == 1
    });
    cx.simulate_keystrokes("delete");
    until(cx, "asked about the step", |cx| {
        cx.debug_bounds("menu-label-Delete step").is_some()
    });
    cx.simulate_keystrokes("enter");
    until(cx, "answered", |cx| cx.debug_bounds("popup").is_none());
    assert!(cx.debug_bounds("relay-card-fmn_work").is_some());
    slow.is_held.store(false, Ordering::SeqCst);
    until(cx, "the step is gone", |cx| {
        cx.debug_bounds("relay-card-fmn_work").is_none()
            && cx.debug_bounds("relay-card-end_done").is_some()
    });
}

/// A step that takes a while to be added leaves the keyboard with a user who
/// has gone on to type elsewhere (ahjo-bk6z, from its review).
#[gpui::test]
fn a_step_added_late_takes_no_keys_meant_for_another_field(cx: &mut TestAppContext) {
    let slow = Arc::new(Slow::default());
    let running = start_slow(&slow);
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[ahjo_relays_app::build], Some(url), None, window, cx)
    });
    cx.simulate_resize(gpui::size(px(1600.), px(1000.)));
    let relay: &'static str = Box::leak(format!("relay-{}-hello", running.id).into_boxed_str());
    until(cx, "relay", |cx| cx.debug_bounds(relay).is_some());
    ahjo_testkit::app::click(cx, relay);
    until(cx, "Add step", |cx| {
        cx.debug_bounds("new-step").is_some() && cx.debug_bounds("relay-card-fmn_work").is_some()
    });
    slow.is_held.store(true, Ordering::SeqCst);
    ahjo_testkit::app::click(cx, "new-step");
    until(cx, "the step is being added", |_| {
        slow.waiting.load(Ordering::SeqCst) == 1
    });
    ahjo_testkit::app::click(cx, "relay-filter");
    cx.simulate_input("he");
    slow.is_held.store(false, Ordering::SeqCst);
    until(cx, "the step open", |cx| {
        cx.debug_bounds("step-title").is_some()
    });
    cx.run_until_parked();
    cx.simulate_input("llo");
    cx.simulate_keystrokes("ctrl-a ctrl-c");
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("hello"), "typed into the filter");
}

fn drag(cx: &mut VisualTestContext, from: gpui::Point<gpui::Pixels>, by: (f32, f32)) {
    let to = point(from.x + px(by.0), from.y + px(by.1));
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
}
fn middle(cx: &mut VisualTestContext, selector: &'static str) -> gpui::Point<gpui::Pixels> {
    cx.debug_bounds(selector).expect(selector).center()
}
/// The relay's board, its writes held from here on.
fn open_held<'a>(
    slow: &Arc<Slow>,
    running: &Served<()>,
    cx: &'a mut TestAppContext,
) -> &'a mut VisualTestContext {
    open_held_in(slow, running, cx).1
}
fn open_held_in<'a>(
    slow: &Arc<Slow>,
    running: &Served<()>,
    cx: &'a mut TestAppContext,
) -> (Entity<ahjo_app_shell::Shell>, &'a mut VisualTestContext) {
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[ahjo_relays_app::build], Some(url), None, window, cx)
    });
    let relay: &'static str = Box::leak(format!("relay-{}-hello", running.id).into_boxed_str());
    until(cx, "relay", |cx| cx.debug_bounds(relay).is_some());
    ahjo_testkit::app::click(cx, relay);
    until(cx, "canvas", |cx| {
        cx.debug_bounds("relay-card-fmn_work").is_some()
    });
    ahjo_testkit::app::click(cx, "canvas-fit");
    slow.is_held.store(true, Ordering::SeqCst);
    (shell, cx)
}

/// Whether the page has the answer to every write. Asking the window to
/// close would say so too, but where it is not yet so the window's question
/// comes up and takes the next click.
fn all_saved(shell: &Entity<ahjo_app_shell::Shell>, cx: &mut VisualTestContext) -> bool {
    shell.read_with(cx, |s, cx| s.hub().read(cx).unsaved(cx).is_empty())
}

/// A move and a wire taken off while an earlier move is still being saved
/// are written after it, and the cards stay where they were let go meanwhile
/// (ahjo-ekm4).
#[gpui::test]
fn what_is_done_to_the_board_during_a_save_is_written_after_it(cx: &mut TestAppContext) {
    let slow = Arc::new(Slow::default());
    let running = start_slow(&slow);
    let cx = open_held(&slow, &running, cx);
    let work = middle(cx, "relay-card-fmn_work");
    let end = middle(cx, "relay-card-end_done");
    let apart = move |cx: &mut VisualTestContext| {
        let now = middle(cx, "relay-card-end_done").y - middle(cx, "relay-card-fmn_work").y;
        f32::from(now) - f32::from(end.y - work.y)
    };
    drag(cx, work, (0., 60.));
    until(cx, "the move is being saved", |_| {
        slow.waiting.load(Ordering::SeqCst) == 1
    });
    drag(cx, end, (0., 90.));
    cx.run_until_parked();
    assert!((apart(cx) - 30.).abs() < 3., "both shown: {}", apart(cx));
    let port = middle(cx, "relay-port-end_done:in");
    drag(cx, port, (0., -200.));
    slow.is_held.store(false, Ordering::SeqCst);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
    let read = |name: &str, full: bool| {
        let mut args = serde_json::json!({"relay":"hello"});
        if full {
            args["full"] = true.into();
        }
        (runtime.block_on(common::call(&client, name, args))).unwrap()
    };
    until(cx, "the wire is off", |_| {
        let relay = read("relay_show", true)["relay"].clone();
        relay["wire"]
            .as_array()
            .is_some_and(|wires| wires.len() == 1)
    });
    let places = read("layout_show", false)["layout"]["card"].clone();
    let y = |id: &str| {
        let card = (places.as_array().unwrap().iter()).find(|card| card["id"] == id);
        card.unwrap()["y"].as_i64().unwrap()
    };
    assert!(y("end_done") > y("fmn_work"), "both moves saved: {places}");
    cx.run_until_parked();
    assert!((apart(cx) - 30.).abs() < 3., "both kept: {}", apart(cx));
    assert!(cx.debug_bounds("relays-error").is_none());
}

/// The first of what the page says went wrong, as it is copied. Asking to
/// close during a save brought up the window's question: the press would only
/// put that away, and the keys go to the field that had them before it.
fn first_words(cx: &mut VisualTestContext) -> String {
    if cx.debug_bounds("close-guard").is_some() {
        ahjo_testkit::app::click(cx, "close-stay");
        until(cx, "the question put away", |cx| {
            cx.debug_bounds("close-guard").is_none()
        });
    }
    cx.write_to_clipboard(gpui::ClipboardItem::new_string(String::new()));
    let words = cx.debug_bounds("relays-error").unwrap();
    let at = point(words.origin.x + px(20.), words.origin.y + px(8.));
    cx.simulate_event(gpui::MouseDownEvent {
        position: at,
        button: MouseButton::Left,
        modifiers: Modifiers::none(),
        click_count: 3,
        first_mouse: false,
    });
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    cx.simulate_keystrokes("ctrl-c");
    (cx.read_from_clipboard().and_then(|item| item.text())).unwrap_or_default()
}

/// What could not be saved is said by name, each of them, and what could be
/// is saved all the same (ahjo-ekm4).
#[gpui::test]
fn what_waited_for_a_save_and_was_refused_is_named(cx: &mut TestAppContext) {
    let slow = Arc::new(Slow::default());
    let running = start_slow(&slow);
    slow.refuses_places.store(true, Ordering::SeqCst);
    let cx = open_held(&slow, &running, cx);
    let work = middle(cx, "relay-card-fmn_work");
    let end = middle(cx, "relay-card-end_done");
    drag(cx, work, (0., 60.));
    until(cx, "the move is being saved", |_| {
        slow.waiting.load(Ordering::SeqCst) == 1
    });
    drag(cx, end, (0., 60.));
    cx.simulate_keystrokes("delete");
    until(cx, "asked about the end", |cx| {
        cx.debug_bounds("menu-label-Delete end").is_some()
    });
    cx.simulate_keystrokes("enter");
    until(cx, "answered", |cx| cx.debug_bounds("popup").is_none());
    slow.is_held.store(false, Ordering::SeqCst);
    until(cx, "the end is gone, the moves said", |cx| {
        cx.debug_bounds("relay-card-end_done").is_none()
            && cx.debug_bounds("relays-error").is_some()
    });
    let said = first_words(cx);
    assert!(said.contains("The move of “Work” was not saved"), "{said}");
    assert!(said.contains("The move of “Done” was not saved"), "{said}");
}

/// Starts a move whose save is held, and takes the wire to the end off
/// while it is.
fn move_then_take_wire_off(slow: &Arc<Slow>, cx: &mut VisualTestContext) {
    let work = middle(cx, "relay-card-fmn_work");
    drag(cx, work, (0., 60.));
    until(cx, "the move is being saved", |_| {
        slow.waiting.load(Ordering::SeqCst) == 1
    });
    let port = middle(cx, "relay-port-end_done:in");
    drag(cx, port, (0., -200.));
    cx.run_until_parked();
}

/// What was refused because the relay's file was edited meanwhile stays said
/// when the relay is read again for that edit (ahjo-ekm4, from its review).
#[gpui::test]
fn a_refusal_stays_said_when_the_edited_file_is_read_again(cx: &mut TestAppContext) {
    let slow = Arc::new(Slow::default());
    let running = start_slow(&slow);
    let cx = open_held(&slow, &running, cx);
    move_then_take_wire_off(&slow, cx);
    // Its version stays as it was.
    let file = slow.file.get().unwrap();
    let mut text = std::fs::read_to_string(file).unwrap();
    text.push_str("\n[[end]]\nid = \"end_more\"\ntitle = \"More\"\noutcome = \"done\"\n");
    std::fs::write(file, text).unwrap();
    slow.is_held.store(false, Ordering::SeqCst);
    until(cx, "the file's new end", |cx| {
        cx.debug_bounds("relay-card-end_more").is_some()
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("relays-error").is_some(),
        "the refusal is said"
    );
}

/// Closing the window asks first while a change waits for a save
/// (ahjo-ekm4, from its review).
#[gpui::test]
fn closing_asks_while_a_change_waits_for_a_save(cx: &mut TestAppContext) {
    let slow = Arc::new(Slow::default());
    let running = start_slow(&slow);
    let cx = open_held(&slow, &running, cx);
    move_then_take_wire_off(&slow, cx);
    assert!(!cx.simulate_close());
    until(cx, "asked", |cx| cx.debug_bounds("close-guard").is_some());
    ahjo_testkit::app::click(cx, "close-stay");
    slow.is_held.store(false, Ordering::SeqCst);
    until(cx, "all is saved", |cx| cx.simulate_close());
}

/// Two presses of Add step during a save add two steps (ahjo-ekm4, from its
/// review).
#[gpui::test]
fn two_steps_added_during_a_save_are_two(cx: &mut TestAppContext) {
    let slow = Arc::new(Slow::default());
    let running = start_slow(&slow);
    let cx = open_held(&slow, &running, cx);
    let work = middle(cx, "relay-card-fmn_work");
    drag(cx, work, (0., 60.));
    until(cx, "the move is being saved", |_| {
        slow.waiting.load(Ordering::SeqCst) == 1
    });
    ahjo_testkit::app::click(cx, "new-step");
    ahjo_testkit::app::click(cx, "new-step");
    slow.is_held.store(false, Ordering::SeqCst);
    let file = slow.file.get().unwrap();
    until(cx, "both steps", |_| {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        text.matches("[[step]]").count() == 3
    });
}

/// Undo pressed during a save says why nothing is undone (ahjo-9i72).
#[gpui::test]
fn undo_during_a_save_says_it_is_still_saving(cx: &mut TestAppContext) {
    let slow = Arc::new(Slow::default());
    let running = start_slow(&slow);
    let cx = open_held(&slow, &running, cx);
    let work = middle(cx, "relay-card-fmn_work");
    drag(cx, work, (0., 60.));
    until(cx, "the move is being saved", |_| {
        slow.waiting.load(Ordering::SeqCst) == 1
    });
    assert!(cx.debug_bounds("toast").is_none());
    cx.simulate_keystrokes("ctrl-z");
    assert!(cx.debug_bounds("toast").is_some(), "it says why");
    slow.is_held.store(false, Ordering::SeqCst);
}

/// A second relay beside hello, by the name of Other.
fn add_other(slow: &Slow) {
    let file = slow.file.get().unwrap();
    let other = std::fs::read_to_string(file)
        .unwrap()
        .replace("msn_hello", "msn_other")
        .replace("slug = \"hello\"", "slug = \"other\"");
    std::fs::write(file.with_file_name("other.relay.toml"), other).unwrap();
}

/// A refused move stays named when another relay is asked for during the next
/// save, and until a change is made anew (ahjo-ekm4, from its second review).
#[gpui::test]
fn a_refusal_stays_said_when_another_relay_is_clicked(cx: &mut TestAppContext) {
    let slow = Arc::new(Slow::default());
    let running = start_slow(&slow);
    add_other(&slow);
    slow.refuses_places.store(true, Ordering::SeqCst);
    slow.holds_edits.store(true, Ordering::SeqCst);
    let cx = open_held(&slow, &running, cx);
    let row: &'static str = Box::leak(format!("relay-{}-other", running.id).into_boxed_str());
    until(cx, "the other relay", |cx| cx.debug_bounds(row).is_some());
    move_then_take_wire_off(&slow, cx);
    slow.is_held.store(false, Ordering::SeqCst);
    until(cx, "the move refused, the wire being saved", |cx| {
        slow.waiting.load(Ordering::SeqCst) == 2 && cx.debug_bounds("relays-error").is_some()
    });
    ahjo_testkit::app::click(cx, row);
    let said = first_words(cx);
    assert!(said.contains("The move of “Work” was not saved"), "{said}");
    slow.holds_edits.store(false, Ordering::SeqCst);
    until(cx, "all is saved", |cx| cx.simulate_close());
    let said = first_words(cx);
    assert!(said.contains("The move of “Work” was not saved"), "{said}");
}

/// A step added with its wire after a refused move leaves the refusal said
/// (ahjo-ekm4, from its second review).
#[gpui::test]
fn a_refusal_stays_said_when_a_queued_step_is_wired(cx: &mut TestAppContext) {
    let slow = Arc::new(Slow::default());
    let running = start_slow(&slow);
    slow.refuses_places.store(true, Ordering::SeqCst);
    let (shell, cx) = open_held_in(&slow, &running, cx);
    // With its wire off, Work offers the step that comes next.
    slow.is_held.store(false, Ordering::SeqCst);
    let port = middle(cx, "relay-port-end_done:in");
    drag(cx, port, (0., -200.));
    until(cx, "the wire is off", |cx| {
        cx.debug_bounds("canvas-next-fmn_work").is_some() && all_saved(&shell, cx)
    });
    slow.is_held.store(true, Ordering::SeqCst);
    let work = middle(cx, "relay-card-fmn_work");
    drag(cx, work, (0., 60.));
    until(cx, "the move is being saved", |_| {
        slow.waiting.load(Ordering::SeqCst) == 2
    });
    ahjo_testkit::app::click(cx, "canvas-next-fmn_work");
    slow.holds_from.store(4, Ordering::SeqCst);
    slow.is_held.store(false, Ordering::SeqCst);
    until(cx, "the step open, its wire being saved", |cx| {
        slow.waiting.load(Ordering::SeqCst) == 4 && cx.debug_bounds("step-title").is_some()
    });
    assert!(!cx.simulate_close());
    slow.holds_from.store(0, Ordering::SeqCst);
    until(cx, "the step and its wire are saved", |cx| {
        cx.simulate_close()
    });
    let said = first_words(cx);
    assert!(said.contains("The move of “Work” was not saved"), "{said}");
}

/// The window asks before it closes on the one change being saved, which may
/// yet be refused (ahjo-ekm4, from its second review).
#[gpui::test]
fn closing_asks_while_a_change_is_being_saved(cx: &mut TestAppContext) {
    let slow = Arc::new(Slow::default());
    let running = start_slow(&slow);
    let cx = open_held(&slow, &running, cx);
    let work = middle(cx, "relay-card-fmn_work");
    drag(cx, work, (0., 60.));
    until(cx, "the move is being saved", |_| {
        slow.waiting.load(Ordering::SeqCst) == 1
    });
    assert!(!cx.simulate_close());
    until(cx, "asked", |cx| cx.debug_bounds("close-guard").is_some());
    ahjo_testkit::app::click(cx, "close-stay");
    slow.is_held.store(false, Ordering::SeqCst);
    until(cx, "it is saved", |cx| cx.simulate_close());
}

/// The same refusal three times is said once, with how many, and goes with
/// the next change made (ahjo-ekm4, from its second review).
#[gpui::test]
fn a_move_refused_three_times_is_said_once(cx: &mut TestAppContext) {
    let slow = Arc::new(Slow::default());
    let running = start_slow(&slow);
    slow.refuses_places.store(true, Ordering::SeqCst);
    let (shell, cx) = open_held_in(&slow, &running, cx);
    for down in [60., 30., 30.] {
        let work = middle(cx, "relay-card-fmn_work");
        drag(cx, work, (0., down));
        until(cx, "the first move is being saved", |_| {
            slow.waiting.load(Ordering::SeqCst) == 1
        });
    }
    slow.is_held.store(false, Ordering::SeqCst);
    until(cx, "all three refused", |cx| {
        slow.waiting.load(Ordering::SeqCst) == 3 && all_saved(&shell, cx)
    });
    let said = first_words(cx);
    assert_eq!(said.matches("was not saved").count(), 1, "{said}");
    assert!(said.contains("(3 times)"), "{said}");
    slow.refuses_places.store(false, Ordering::SeqCst);
    let work = middle(cx, "relay-card-fmn_work");
    drag(cx, work, (0., 60.));
    until(cx, "the fourth is saved", |cx| {
        slow.waiting.load(Ordering::SeqCst) == 4 && cx.simulate_close()
    });
    assert!(cx.debug_bounds("relays-error").is_none());
}

/// Two cards of one name are refused in the same words: one of them moved
/// again and saved leaves the other's move said (ahjo-zmo5, from its review).
#[gpui::test]
fn a_refusal_stays_said_while_another_card_of_the_name_is_not_saved(cx: &mut TestAppContext) {
    let cx = move_again_of_two_alike(&["relay-card-fmn_work"], cx);
    assert!(cx.debug_bounds("relays-error").is_some());
}

/// Both moved again and saved, nothing is left undone.
#[gpui::test]
fn a_refusal_goes_once_both_cards_of_the_name_are_saved(cx: &mut TestAppContext) {
    let cx = move_again_of_two_alike(&["relay-card-fmn_work", "relay-card-end_done"], cx);
    assert!(cx.debug_bounds("relays-error").is_none());
}

/// Moves two cards of one name, both refused, then moves `again` while the
/// wire's save is held, and has all of it saved.
fn move_again_of_two_alike<'a>(
    again: &[&'static str],
    cx: &'a mut TestAppContext,
) -> &'a mut VisualTestContext {
    let slow = Arc::new(Slow::default());
    let running = start_slow(&slow);
    let file = slow.file.get().unwrap();
    let text = std::fs::read_to_string(file).unwrap();
    let same = text.replace("title = \"Done\"", "title = \"Work\"");
    assert_ne!(same, text);
    std::fs::write(file, same).unwrap();
    slow.refuses_places.store(true, Ordering::SeqCst);
    slow.holds_edits.store(true, Ordering::SeqCst);
    let (shell, cx) = open_held_in(&slow, &running, cx);
    for card in ["relay-card-fmn_work", "relay-card-end_done"] {
        let at = middle(cx, card);
        drag(cx, at, (0., 60.));
        until(cx, "the first move is being saved", |_| {
            slow.waiting.load(Ordering::SeqCst) == 1
        });
    }
    let port = middle(cx, "relay-port-end_done:in");
    drag(cx, port, (0., -200.));
    slow.is_held.store(false, Ordering::SeqCst);
    until(cx, "both refused, the wire being saved", |cx| {
        slow.waiting.load(Ordering::SeqCst) == 3 && cx.debug_bounds("relays-error").is_some()
    });
    let said = first_words(cx);
    assert!(said.contains("(2 times)"), "{said}");
    // During that save, so that what was refused is not past for the change.
    for card in again {
        let at = middle(cx, card);
        drag(cx, at, (0., 30.));
    }
    slow.refuses_places.store(false, Ordering::SeqCst);
    slow.holds_edits.store(false, Ordering::SeqCst);
    until(cx, "what was moved again is saved", |cx| {
        slow.waiting.load(Ordering::SeqCst) == 3 + again.len() && all_saved(&shell, cx)
    });
    cx
}

/// Has the move of Work refused while the wire taken off after it is still
/// being saved.
fn refuse_move_before_wire(slow: &Arc<Slow>, cx: &mut VisualTestContext) {
    slow.refuses_places.store(true, Ordering::SeqCst);
    slow.holds_edits.store(true, Ordering::SeqCst);
    move_then_take_wire_off(slow, cx);
    slow.is_held.store(false, Ordering::SeqCst);
    until(cx, "the move refused, the wire being saved", |cx| {
        slow.waiting.load(Ordering::SeqCst) == 2 && cx.debug_bounds("relays-error").is_some()
    });
}

/// A relay asked for by a link during a save opens by itself after it: what
/// was refused is still said, with the relay it was on (ahjo-zmo5).
#[gpui::test]
fn a_refusal_stays_said_when_a_linked_relay_opens_by_itself(cx: &mut TestAppContext) {
    linked_relay_opens(false, cx);
}

/// The node may tell the pages of a save before it answers it.
#[gpui::test]
fn a_linked_relay_opens_also_when_the_save_is_answered_late(cx: &mut TestAppContext) {
    linked_relay_opens(true, cx);
}

fn linked_relay_opens(answers_late: bool, cx: &mut TestAppContext) {
    let slow = Arc::new(Slow::default());
    slow.answers_late.store(answers_late, Ordering::SeqCst);
    let running = start_slow(&slow);
    add_other(&slow);
    let (shell, cx) = open_held_in(&slow, &running, cx);
    refuse_move_before_wire(&slow, cx);
    shell.update(cx, |shell, cx| {
        let ask = Ask::Reveal {
            what: "relay".into(),
            id: "other".into(),
            node: None,
            part: Some("fmn_work".into()),
            beside: false,
        };
        let host = Host::new(shell.hub()).for_page("test", &[]);
        host.ask(ask, cx).unwrap();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("relay-reveal-fmn_work").is_none());
    slow.holds_edits.store(false, Ordering::SeqCst);
    until(cx, "the other relay, by itself", |cx| {
        cx.debug_bounds("relay-reveal-fmn_work").is_some()
    });
    let said = first_words(cx);
    let named = "On “Hello”: The move of “Work” was not saved";
    assert!(said.contains(named), "{said}");
}

/// A move refused, then made again and saved, is no longer said not to be
/// (ahjo-zmo5).
#[gpui::test]
fn a_refused_move_made_again_and_saved_is_no_longer_said(cx: &mut TestAppContext) {
    let slow = Arc::new(Slow::default());
    let running = start_slow(&slow);
    let cx = open_held(&slow, &running, cx);
    refuse_move_before_wire(&slow, cx);
    let work = middle(cx, "relay-card-fmn_work");
    drag(cx, work, (0., 30.));
    let said = first_words(cx);
    assert!(said.contains("The move of “Work” was not saved"), "{said}");
    slow.refuses_places.store(false, Ordering::SeqCst);
    slow.holds_edits.store(false, Ordering::SeqCst);
    until(cx, "the second move is saved", |cx| {
        slow.waiting.load(Ordering::SeqCst) == 3 && cx.simulate_close()
    });
    assert!(cx.debug_bounds("relays-error").is_none());
}

/// Where no relay is open, nothing is said of one: neither on the overview
/// nor once the relay is deleted (ahjo-zmo5).
#[gpui::test]
fn a_refusal_goes_with_the_relay_it_was_on(cx: &mut TestAppContext) {
    let slow = Arc::new(Slow::default());
    let running = start_slow(&slow);
    let (shell, cx) = open_held_in(&slow, &running, cx);
    refuse_move_before_wire(&slow, cx);
    slow.holds_edits.store(false, Ordering::SeqCst);
    until(cx, "all is saved", |cx| all_saved(&shell, cx));
    assert!(cx.debug_bounds("relays-error").is_some());
    ahjo_testkit::app::click(cx, "relay-overview");
    until(cx, "the overview", |cx| {
        cx.debug_bounds("relay-canvas").is_none()
    });
    assert!(cx.debug_bounds("relays-error").is_none());

    let relay: &'static str = Box::leak(format!("relay-{}-hello", running.id).into_boxed_str());
    ahjo_testkit::app::click(cx, relay);
    until(cx, "the board again", |cx| {
        cx.debug_bounds("relay-card-fmn_work").is_some()
    });
    let work = middle(cx, "relay-card-fmn_work");
    drag(cx, work, (0., 60.));
    until(cx, "refused again", |cx| {
        cx.debug_bounds("relays-error").is_some()
    });
    let board = cx.debug_bounds("relay-canvas").unwrap();
    let empty = point(board.origin.x + px(12.), board.origin.y + px(6.));
    cx.simulate_click(empty, Modifiers::none());
    cx.simulate_keystrokes("delete");
    until(cx, "asked about the relay", |cx| {
        cx.debug_bounds("menu-label-Delete relay").is_some()
    });
    cx.simulate_keystrokes("enter");
    until(cx, "the relay is gone", |cx| {
        cx.debug_bounds("relay-canvas").is_none()
    });
    assert!(cx.debug_bounds("relays-error").is_none());
}
