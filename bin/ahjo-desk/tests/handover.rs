//! An answer whose session is gone goes on (ahjo-vr6w): the failure that
//! says the session was not told offers one press, which sends the
//! answer to the live session working on the ask's project, or else
//! starts a fresh one in the project's folder with the answer as its
//! brief, and ties the ask to it on the desk.

mod support;

use serde_json::{Value, json};
use support::*;

/// AH93's case: an ask from another store's project (`ctx-rhn`, Context
/// Citadel) on this desk, whose session ended with a restart.
fn gone_ask(id: &str, bead: &str, session: &str, updated: &str) -> Value {
    let mut ask = picture_ask(id);
    ask["bead"] = json!(bead);
    ask["session"] = json!(session);
    ask["updated_at"] = json!(updated);
    ask
}

const PROJECTS: &[(&str, &str, &str)] = &[
    ("/srv/ahjo", "Ahjo", "ahjo"),
    ("/srv/context-citadel", "Context Citadel", "ctx"),
];

/// His answer, in words, sent.
fn answer(cx: &mut gpui::VisualTestContext, desk: &FakeDesk) {
    cx.simulate_input("Use the smaller index.");
    cx.run_until_parked();
    click(cx, "send");
    until(cx, "the answer to be posted", |_| {
        desk.posts().iter().any(|(p, _)| p.ends_with("/answer"))
    });
}

/// The failure's words and its one act, once it offers one.
fn offered(
    app: &gpui::Entity<ahjo_app_desk::app::DeskApp>,
    cx: &mut gpui::VisualTestContext,
) -> (String, String) {
    until(cx, "the failure to offer an act", |cx| {
        app.read_with(cx, |a, cx| {
            a.frame
                .read(cx)
                .status_shown()
                .is_some_and(|s| s.action.is_some())
        })
    });
    app.read_with(cx, |a, cx| {
        let s = a.frame.read(cx).status_shown().unwrap().clone();
        (s.text, s.action.unwrap().0)
    })
}

#[gpui::test]
fn a_gone_session_s_answer_starts_a_fresh_session_in_its_project(cx: &mut gpui::TestAppContext) {
    let desk = FakeDesk::start(vec![gone_ask(
        "AH93",
        "ctx-rhn",
        "brain-retrieval-quality",
        "2026-12-10T09:00:00+00:00",
    )]);
    // Another project's session lives; it owns none of this one's asks.
    let node = FakeNode::start(&["ahjo-lead"], PROJECTS);
    let dir = scratch("handover-start");
    let (app, cx) = open_told(&desk, &node, &dir, cx);
    answer(cx, &desk);

    let (words, act) = offered(&app, cx);
    assert!(words.contains("brain-retrieval-quality is gone"), "{words}");
    assert_eq!(act, "Start a session in Context Citadel");
    assert!(node.sent().is_empty(), "nothing was told yet");

    click(cx, "status-action");
    until(cx, "the ask tied to the fresh session", |_| {
        desk.posts().iter().any(|(p, _)| p.ends_with("/session"))
    });
    // A second press starts nothing more.
    if cx.debug_bounds("status-action").is_some() {
        click(cx, "status-action");
    }
    let launched = node.launched();
    assert_eq!(launched.len(), 1, "{launched:?}");
    assert_eq!(launched[0]["folder"], "/srv/context-citadel");
    assert_eq!(launched[0]["issue"], "ctx-rhn");
    let brief = launched[0]["brief"].as_str().unwrap();
    assert!(brief.contains("Desk: WisQi answered AH93"), "{brief}");
    assert!(
        brief.contains("His answer: Use the smaller index."),
        "{brief}"
    );
    assert!(brief.contains("`desk take AH93`"), "{brief}");
    let tie = desk
        .posts()
        .into_iter()
        .find(|(p, _)| p.ends_with("/session"))
        .unwrap();
    assert_eq!(
        tie,
        (
            "/api/asks/AH93/session".into(),
            json!({"session": "fresh-0"})
        )
    );
    until(cx, "the toast that it has it", |cx| {
        cx.debug_bounds("toast").is_some()
            && app.read_with(cx, |a, _| {
                a.ask(&(0, "AH93".into()))
                    .is_some_and(|a| a.session == "fresh-0")
            })
    });
    let _ = std::fs::remove_dir_all(dir);
}

/// One session per project: where a live session already works on the
/// project's asks, the answer goes there instead of to a new one.
#[gpui::test]
fn a_gone_session_s_answer_goes_to_the_project_s_live_session(cx: &mut gpui::TestAppContext) {
    let desk = FakeDesk::start(vec![
        gone_ask(
            "AH93",
            "ctx-rhn",
            "brain-retrieval-quality",
            "2026-12-10T09:00:00+00:00",
        ),
        gone_ask(
            "AH95",
            "ctx-q2",
            "ctx-gardener",
            "2026-12-11T09:00:00+00:00",
        ),
    ]);
    let node = FakeNode::start(&["ctx-gardener"], PROJECTS);
    let dir = scratch("handover-owner");
    let (app, cx) = open_told(&desk, &node, &dir, cx);
    answer(cx, &desk);

    let (words, act) = offered(&app, cx);
    assert!(
        words.contains("ctx-gardener works on Context Citadel's asks"),
        "{words}"
    );
    assert_eq!(act, "Send to ctx-gardener");

    click(cx, "status-action");
    until(cx, "the ask tied to the live session", |_| {
        desk.posts().iter().any(|(p, _)| p.ends_with("/session"))
    });
    assert!(node.launched().is_empty(), "no session is started");
    let sent = node.sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].0, "ctx-gardener");
    assert!(
        sent[0].1.contains("brain-retrieval-quality, is gone"),
        "{}",
        sent[0].1
    );
    let tie = desk
        .posts()
        .into_iter()
        .find(|(p, _)| p.ends_with("/session"))
        .unwrap();
    assert_eq!(
        tie,
        (
            "/api/asks/AH93/session".into(),
            json!({"session": "ctx-gardener"})
        )
    );
    // Done: the toast says so, and "Sending…" is said no more.
    until(cx, "the toast that it has it", |cx| {
        cx.debug_bounds("toast").is_some()
    });
    let status = app.read_with(cx, |a, cx| {
        a.frame.read(cx).status_shown().map(|s| s.text.clone())
    });
    assert_eq!(status, None, "the sending is not left standing");
    let _ = std::fs::remove_dir_all(dir);
}

/// A session that is there but was not reached is no reason to start
/// another: the failure says so and offers nothing.
#[gpui::test]
fn a_live_session_not_reached_offers_nothing(cx: &mut gpui::TestAppContext) {
    let desk = FakeDesk::start(vec![gone_ask(
        "AH93",
        "ctx-rhn",
        "brain-retrieval-quality",
        "2026-12-10T09:00:00+00:00",
    )]);
    let node = FakeNode::start(&["brain-retrieval-quality"], PROJECTS);
    node.state.lock().unwrap().deaf = vec!["brain-retrieval-quality".into()];
    let dir = scratch("handover-there");
    let (app, cx) = open_told(&desk, &node, &dir, cx);
    answer(cx, &desk);
    until(cx, "the failure", |cx| {
        app.read_with(cx, |a, cx| {
            a.frame.read(cx).status_shown().is_some_and(|s| s.failure)
        })
    });
    let status = app.read_with(cx, |a, cx| a.frame.read(cx).status_shown().unwrap().clone());
    assert!(
        status.text.contains("brain-retrieval-quality was not told"),
        "{}",
        status.text
    );
    assert!(
        status.action.is_none(),
        "a session that is there is not replaced"
    );
    assert!(node.launched().is_empty());
    let _ = std::fs::remove_dir_all(dir);
}
