#![cfg(unix)]
mod common;
use ahjo_node_kit::{Listing, NodeClient};
use ahjo_testkit::app::{Served, Started, click, serve, until};
use ahjo_testkit::{node::Node, sessions};
use gpui::{TestAppContext, VisualTestContext};

const AREAS: &[Listing] = &[sessions::LISTING, ahjo_issue::LISTING, ahjo_relays::LISTING];
fn start() -> Served<()> {
    serve(move || async move {
        let node = Node::start(AREAS, "").await.unwrap();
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
/// Every reply on `on` in a relay_list_comments answer, oldest comment
/// first.
fn replies_on(doc: &serde_json::Value, on: &str) -> Vec<serde_json::Value> {
    (doc["comments"]["comments"].as_array().into_iter().flatten())
        .filter(|comment| comment["on"] == on)
        .flat_map(|comment| comment["replies"].as_array().cloned().unwrap_or_default())
        .collect()
}
fn has(cx: &mut VisualTestContext, selector: &str) -> bool {
    cx.debug_bounds(Box::leak(selector.to_owned().into_boxed_str()))
        .is_some()
}
/// Show Flow in the panel, from the relay's "…" menu.
fn show_flow(cx: &mut VisualTestContext) {
    until(cx, "the relay's menu", |cx| has(cx, "relay-more"));
    click(cx, "relay-more");
    until(cx, "Show Flow", |cx| has(cx, "menu-label-Show Flow"));
    click(cx, "menu-label-Show Flow");
}
#[gpui::test]
fn a_comment_mark_opens_its_comments_and_preserves_edits(cx: &mut TestAppContext) {
    let running = start();
    let settings = std::env::temp_dir()
        .join(format!("ahjo-comments-{}", std::process::id()))
        .join("app.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_relays_app::build],
            Some(url),
            Some(settings),
            window,
            cx,
        )
    });
    let relay = format!("relay-{}-hello", running.id);
    until(cx, "relay", |cx| has(cx, &relay));
    click(cx, &relay);
    until(cx, "reply pin", |cx| has(cx, "canvas-comment-pin-fmn_work"));
    // Each card's comment mark sits astride its top-right corner, as a count
    // on a corner does: on the card, over none of its words.
    for id in ["inp_hello", "fmn_work", "end_done"] {
        let card = cx
            .debug_bounds(Box::leak(format!("relay-card-{id}").into_boxed_str()))
            .unwrap();
        let pin = cx
            .debug_bounds(Box::leak(
                format!("canvas-comment-pin-{id}").into_boxed_str(),
            ))
            .unwrap();
        let corner = (
            f32::from(card.origin.x + card.size.width),
            f32::from(card.origin.y),
        );
        let middle = (f32::from(pin.center().x), f32::from(pin.center().y));
        assert!(
            (middle.0 - corner.0).abs() <= 1. && (middle.1 - corner.1).abs() <= 1.,
            "{id}: the mark {pin:?} is not on the corner of {card:?}"
        );
    }
    click(cx, "canvas-comment-pin-fmn_work");
    until(cx, "open replies", |cx| has(cx, "canvas-comment-field"));
    click(cx, "canvas-comment-field");
    cx.simulate_input("First reply");
    click(cx, "canvas-comment-save-fmn_work");
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let read = || {
        runtime.block_on(async {
            let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
            common::call(
                &client,
                "relay_list_comments",
                serde_json::json!({"relay":"hello"}),
            )
            .await
            .unwrap()
        })
    };
    let mut id = String::new();
    until(cx, "saved reply", |_| {
        let doc = read();
        if let Some(reply) = replies_on(&doc, "fmn_work").first() {
            id = reply["id"].as_str().unwrap().into();
            reply["text"] == "First reply"
        } else {
            false
        }
    });
    let entry = format!("canvas-reply-{id}-you");
    until(cx, "rendered author and entry", |cx| has(cx, &entry));
    let edit = format!("canvas-reply-edit-{id}");
    click(cx, &edit);
    click(cx, "canvas-comment-field");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("Changed reply");
    click(cx, "canvas-comment-close-fmn_work");
    cx.run_until_parked();
    assert!(
        has(cx, "canvas-comment-field"),
        "dirty replies must stay open"
    );
    click(cx, "canvas-comment-save-fmn_work");
    until(cx, "edited reply", |_| {
        replies_on(&read(), "fmn_work")[0]["text"] == "Changed reply"
    });
    // The node has the reply before the page has its answer, and until it
    // does the draft is unsaved and the comments refuse to close.
    until(cx, "the page took the save", |cx| {
        !has(cx, "canvas-comment-discard")
    });
    click(cx, "canvas-comment-close-fmn_work");
    until(cx, "closed replies", |cx| !has(cx, "canvas-comment-field"));
    // Closed, the comments are a count on the mark, which opens them again.
    click(cx, "canvas-comment-pin-fmn_work");
    until(cx, "reopened replies", |cx| has(cx, &entry));
    click(cx, &format!("canvas-reply-delete-{id}"));
    until(cx, "deleted reply", |_| {
        replies_on(&read(), "fmn_work").is_empty()
    });
    until(cx, "deleted entry removed", |cx| !has(cx, &entry));
    click(cx, "canvas-comment-field");
    cx.simulate_input("Preserve this draft");
    runtime.block_on(async {
        let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
        common::call(&client, "relay_comment", serde_json::json!({"relay":"hello", "on":"fmn_work", "text":"Concurrent reply", "author":"reviewer"})).await.unwrap();
    });
    click(cx, "canvas-comment-save-fmn_work");
    until(cx, "stale reply rejected", |cx| {
        has(cx, "canvas-comment-error")
    });
    click(cx, "canvas-comment-field");
    cx.simulate_keystrokes("ctrl-a ctrl-c");
    assert_eq!(
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some("Preserve this draft")
    );
    let doc = read();
    let entries = replies_on(&doc, "fmn_work");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["text"], "Concurrent reply");
}

/// Flow, the relay in words, shown from the relay's menu in place of
/// Activity, is a place comments are written too: Comment beside a step opens a
/// field in place, Ctrl+Enter keeps it, and it reads there.
#[gpui::test]
fn a_comment_is_written_in_flow_beside_its_step(cx: &mut TestAppContext) {
    let running = start();
    let settings = std::env::temp_dir()
        .join(format!("ahjo-flow-comments-{}", std::process::id()))
        .join("app.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_relays_app::build],
            Some(url),
            Some(settings),
            window,
            cx,
        )
    });
    let relay = format!("relay-{}-hello", running.id);
    until(cx, "relay", |cx| has(cx, &relay));
    click(cx, &relay);
    show_flow(cx);
    until(cx, "Comment beside the step", |cx| {
        has(cx, "flow-comment-fmn_work")
    });
    click(cx, "flow-comment-fmn_work");
    until(cx, "field in place", |cx| has(cx, "flow-comment-field"));
    cx.simulate_input("Keep it short");
    cx.simulate_keystrokes("ctrl-enter");
    until(cx, "the reply read in place", |cx| {
        has(cx, "flow-comments-fmn_work") && !has(cx, "flow-comment-field")
    });
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let doc = runtime.block_on(async {
        let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
        common::call(
            &client,
            "relay_list_comments",
            serde_json::json!({"relay":"hello"}),
        )
        .await
        .unwrap()
    });
    assert_eq!(replies_on(&doc, "fmn_work")[0]["text"], "Keep it short");
}

/// A comment an agent left on a wire is read in Activity, named by the cards
/// the wire joins, and opens on the wire on the board when chosen there.
#[gpui::test]
fn a_comment_on_a_wire_shows_in_activity_and_opens_on_the_board(cx: &mut TestAppContext) {
    let running = start();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
    // As an agent leaves it: on the wire from the step to its end.
    let wrote = runtime.block_on(common::call(
        &client,
        "relay_annotate",
        serde_json::json!({
            "relay":"hello", "on":"edge_done", "text":"Only when it passed", "author":"test"
        }),
    ));
    assert!(wrote.is_ok(), "{wrote:?}");
    let settings = std::env::temp_dir()
        .join(format!("ahjo-wire-comments-{}", std::process::id()))
        .join("app.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_relays_app::build],
            Some(url),
            Some(settings),
            window,
            cx,
        )
    });
    let relay = format!("relay-{}-hello", running.id);
    until(cx, "relay", |cx| has(cx, &relay));
    click(cx, &relay);
    let doc = runtime
        .block_on(common::call(
            &client,
            "relay_list_comments",
            serde_json::json!({"relay":"hello"}),
        ))
        .unwrap();
    let id = replies_on(&doc, "edge_done")[0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let entry = format!("activity-reply-edge_done-{id}");
    until(cx, "the wire's reply in Activity", |cx| has(cx, &entry));
    // Kept off the board until asked for.
    assert!(!has(cx, "canvas-comment-edge_done"));
    click(cx, &entry);
    until(cx, "the wire's replies on the board", |cx| {
        has(cx, "canvas-comment-edge_done") && has(cx, "canvas-comment-field")
    });
}

#[gpui::test]
fn a_wide_window_shows_its_panel_beside_the_board_and_a_narrow_one_behind_its_toggle(
    cx: &mut TestAppContext,
) {
    let running = start();
    let settings = std::env::temp_dir()
        .join(format!("ahjo-beside-{}", std::process::id()))
        .join("app.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_relays_app::build],
            Some(url),
            Some(settings),
            window,
            cx,
        )
    });
    cx.simulate_resize(gpui::size(gpui::px(1920.), gpui::px(1080.)));
    let relay = format!("relay-{}-hello", running.id);
    until(cx, "relay", |cx| has(cx, &relay));
    click(cx, &relay);
    until(cx, "Activity beside the board", |cx| {
        has(cx, "relays-flow") && has(cx, "activity-write") && has(cx, "relay-card-fmn_work")
    });
    // Flow takes Activity's place; a step chosen in it is marked on both.
    show_flow(cx);
    until(cx, "Flow beside the board", |cx| {
        has(cx, "flow-title-fmn_work")
    });
    click(cx, "flow-title-fmn_work");
    until(cx, "the step marked in Flow", |cx| {
        has(cx, "flow-chosen-fmn_work")
    });
    // Narrower, the board alone, the panel behind its toggle.
    cx.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(900.)));
    until(cx, "the board alone", |cx| {
        !has(cx, "relays-flow") && has(cx, "relay-card-fmn_work")
    });
    click(cx, "relay-flow");
    until(cx, "Flow opened by hand", |cx| {
        has(cx, "relays-flow") && has(cx, "flow-step-fmn_work")
    });
    // Kept as left, wider again.
    click(cx, "relay-flow");
    until(cx, "Flow closed by hand", |cx| !has(cx, "relays-flow"));
    cx.simulate_resize(gpui::size(gpui::px(1920.), gpui::px(1080.)));
    cx.run_until_parked();
    assert!(!has(cx, "relays-flow"));
}

thread_local! {
    static SENT: std::cell::RefCell<Option<ahjo_app_kit::Ask>> =
        const { std::cell::RefCell::new(None) };
}
/// A stand-in for the terminals that answers Send.
struct Sessions;
impl ahjo_app_kit::Page for Sessions {
    const ID: &'static str = "sessions";
    const TITLE: &'static str = "Sessions";
    const ANSWERS: &'static [ahjo_app_kit::Answers] = &[ahjo_app_kit::Answers::Send];
    fn answer(
        &mut self,
        ask: ahjo_app_kit::Ask,
        _: &'static str,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) {
        SENT.with(|sent| *sent.borrow_mut() = Some(ask));
    }
}
impl gpui::Render for Sessions {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        gpui::div()
    }
}
/// From a comment on a relay to the agent who works on it: the board hands
/// the relay to Send, named as `ahjo relay show` takes it.
#[gpui::test]
fn a_relays_board_sends_the_relay_to_a_session(cx: &mut TestAppContext) {
    let running = start();
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_relays_app::build, |host, window, cx| {
                ahjo_app_kit::mount(host, window, cx, |_, _, _| Sessions)
            }],
            Some(url),
            None,
            window,
            cx,
        )
    });
    let relay = format!("relay-{}-hello", running.id);
    click(cx, "tab-relays");
    click(cx, &relay);
    click(cx, "relay-send");
    until(cx, "the relay handed to Send", |_| {
        SENT.with(|sent| {
            matches!(&*sent.borrow(), Some(ahjo_app_kit::Ask::Send { reference, target: None })
                if reference.starts_with("relay hello on "))
        })
    });
}

/// Comments opened over another card's dot cover it: the press is the
/// comments', and no wire comes off underneath (ahjo-dezi).
#[gpui::test]
fn open_comments_cover_the_dots_under_them(cx: &mut TestAppContext) {
    let running = start();
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[ahjo_relays_app::build], Some(url), None, window, cx)
    });
    let relay = format!("relay-{}-hello", running.id);
    until(cx, "relay", |cx| has(cx, &relay));
    click(cx, &relay);
    until(cx, "the board", |cx| has(cx, "canvas-comment-pin-fmn_work"));
    click(cx, "canvas-comment-pin-fmn_work");
    until(cx, "the field", |cx| has(cx, "canvas-comment-field"));
    cx.run_until_parked();
    let open = cx.debug_bounds("canvas-comment-fmn_work").unwrap();
    let dot = cx.debug_bounds("relay-port-end_done:in").unwrap().center();
    assert!(open.contains(&dot), "{dot:?} under {open:?}");
    let away = gpui::point(dot.x, open.bottom() + gpui::px(60.));
    let left = gpui::MouseButton::Left;
    cx.simulate_mouse_down(dot, left, gpui::Modifiers::none());
    cx.simulate_mouse_move(away, left, gpui::Modifiers::none());
    cx.simulate_mouse_up(away, left, gpui::Modifiers::none());
    // Long enough for a wire taken off to be saved.
    for _ in 0..20 {
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let doc = runtime.block_on(async {
        let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
        common::call(
            &client,
            "relay_show",
            serde_json::json!({"relay":"hello","full":true}),
        )
        .await
        .unwrap()
    });
    assert_eq!(doc["relay"]["wire"].as_array().unwrap().len(), 2);
    assert!(has(cx, "canvas-comment-field"));
}

/// Open comments are whole in the board's view, however near its edge their
/// card stands, in a wide window and a narrow one (ahjo-91ng).
#[gpui::test]
fn open_comments_are_whole_in_view_on_any_card(cx: &mut TestAppContext) {
    let running = start();
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[ahjo_relays_app::build], Some(url), None, window, cx)
    });
    let relay = format!("relay-{}-hello", running.id);
    until(cx, "relay", |cx| has(cx, &relay));
    click(cx, &relay);
    let pin = "canvas-comment-pin-fmn_work";
    until(cx, "the board", |cx| has(cx, pin));
    // This node has not every area, which a notice says over the board.
    until(cx, "the notice", |cx| has(cx, "status-close"));
    click(cx, "status-close");
    for (width, height) in [(1600., 1000.), (1100., 700.), (800., 500.)] {
        cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(height)));
        cx.run_until_parked();
        // The card's mark in the board's middle, and near each corner.
        for (across, down) in [
            (0.5, 0.5),
            (0.05, 0.1),
            (0.95, 0.1),
            (0.05, 0.8),
            (0.95, 0.8),
        ] {
            let board = cx.debug_bounds("relay-canvas").unwrap();
            let to =
                board.origin + gpui::point(board.size.width * across, board.size.height * down);
            let by = to - cx.debug_bounds(pin).unwrap().center();
            cx.simulate_event(gpui::ScrollEvent {
                position: board.origin + gpui::point(gpui::px(4.), gpui::px(4.)),
                delta: gpui::ScrollDelta::Pixels(by),
                modifiers: Default::default(),
                touch_phase: gpui::TouchPhase::Moved,
                source: gpui::ScrollSource::Pointer,
            });
            cx.run_until_parked();
            click(cx, pin);
            until(
                cx,
                &format!("the field at {across} {down} of {width}"),
                |cx| has(cx, "canvas-comment-field"),
            );
            cx.run_until_parked();
            for part in ["canvas-comment-fmn_work", "canvas-comment-save-fmn_work"] {
                let part = cx.debug_bounds(part).expect("drawn");
                assert!(
                    part.left() >= board.left()
                        && part.top() >= board.top()
                        && part.right() <= board.right()
                        && part.bottom() <= board.bottom(),
                    "{across} {down} of {width}: {part:?} in {board:?}"
                );
            }
            click(cx, "canvas-comment-close-fmn_work");
            until(cx, "closed", |cx| !has(cx, "canvas-comment-field"));
        }
    }
}
