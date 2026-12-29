//! A Completion notice (ahjo-yudz.8): it shows how the work ended and which
//! sessions Close work ends, is not counted as waiting, and Close work ends
//! those and no others, once the desk has closed it.

mod support;

use ahjo_app_desk::app::DeskApp;
use ahjo_app_desk::closing::Ends;
use gpui::{Entity, VisualTestContext};
use serde_json::json;
use std::time::Duration;
use support::*;

fn work(node: &FakeNode, sessions: &[(&str, &str)]) {
    node.state.lock().unwrap().work = sessions
        .iter()
        .map(|(n, w)| (n.to_string(), w.to_string()))
        .collect();
}

fn ended(node: &FakeNode) -> usize {
    let s = node.state.lock().unwrap();
    s.end_calls.iter().filter(|(_, check)| !check).count()
}

fn answers(desk: &FakeDesk) -> Vec<serde_json::Value> {
    let all = desk.posts().into_iter();
    all.filter(|(p, _)| p.starts_with("ask_answer"))
        .map(|(_, body)| body)
        .collect()
}

fn read(app: &Entity<DeskApp>, cx: &mut VisualTestContext) {
    until(cx, "the sessions to be read", |cx| {
        app.read_with(cx, |a, _| {
            a.ends().is_some_and(|e| !matches!(e, Ends::Reading))
        })
    });
}

/// Has `press` close the work and lets its undo run out.
fn close(desk: &FakeDesk, cx: &mut VisualTestContext, press: impl Fn(&mut VisualTestContext)) {
    press(cx);
    assert!(answers(desk).is_empty(), "it waits out its undo");
    cx.executor()
        .advance_clock(Duration::from_millis(ahjo_app_desk::tokens::UNDO_MS + 100));
    until(cx, "the notice to be closed", |_| !answers(desk).is_empty());
}

fn failure(app: &Entity<DeskApp>, cx: &mut VisualTestContext) -> String {
    let words = |a: &DeskApp, cx: &gpui::App| {
        let s = a.frame.read(cx).status_shown().cloned()?;
        (s.failure && s.action.is_some()).then_some(s.text)
    };
    until(cx, "the failure to be said", |cx| {
        app.read_with(cx, |a, cx| words(a, cx).is_some())
    });
    app.read_with(cx, |a, cx| words(a, cx).unwrap())
}

/// Whether the status line says a failure.
fn failed(app: &Entity<DeskApp>, cx: &mut VisualTestContext) -> bool {
    app.read_with(cx, |a, cx| {
        (a.frame.read(cx).status_shown()).is_some_and(|s| s.failure)
    })
}

#[gpui::test]
fn close_work_keeps_his_words_and_ends_the_sessions_shown(cx: &mut gpui::TestAppContext) {
    let desk = FakeDesk::start(vec![notice("AH7", "finished")]);
    let node = FakeNode::start(&["hut-lead"], &[]);
    work(
        &node,
        &[("hut-lead", ""), ("hut-art", "its agent is working")],
    );
    let dir = scratch("notice-close");
    let (app, cx) = open_told(&desk, &node, &dir, cx);
    read(&app, cx);
    assert!(cx.debug_bounds("ends-read").is_some());
    for gone in ["elsewhere", "drop", "send", "good"] {
        assert!(cx.debug_bounds(gone).is_none(), "{gone} is not offered");
    }
    app.read_with(cx, |a, _| {
        assert_eq!((a.waiting(), a.waiting_on(0)), (0, 0), "it asks nothing");
        assert_eq!(a.queue().len(), 1, "and stands in the list");
    });

    cx.simulate_input("Good hut.");
    close(&desk, cx, |cx| cx.simulate_keystrokes("ctrl-enter"));
    until(cx, "the sessions to be ended", |_| ended(&node) == 1);
    assert_eq!(answers(&desk)[0]["verdict"], "close work");
    assert_eq!(answers(&desk)[0]["comment"], "Good hut.");
    assert!(node.sent().is_empty(), "closed work wakes nobody");
    let calls = node.state.lock().unwrap().end_calls.clone();
    assert!(calls.iter().all(|(issue, _)| issue == "ahjo-test"));
    until(cx, "what ended to be said", |cx| {
        app.read_with(cx, |a, cx| {
            let toast = a.frame.read(cx).toast.as_ref().map(|t| t.text.clone());
            toast.is_some_and(|t| t.contains("ended hut-lead"))
        })
    });
    let _ = std::fs::remove_dir_all(dir);
}

/// Enter in his words, when he has it send.
#[gpui::test]
fn enter_closes_a_notice_where_it_sends(cx: &mut gpui::TestAppContext) {
    let desk = FakeDesk::start(vec![notice("AH7", "finished")]);
    let node = FakeNode::start(&[], &[]);
    let dir = scratch("notice-enter");
    let (app, cx) = open_told(&desk, &node, &dir, cx);
    read(&app, cx);
    cx.update(|window, cx| {
        app.update(cx, |a, cx| a.toggle_enter_sends(window, cx));
    });
    cx.run_until_parked();
    cx.simulate_input("Good hut.");
    close(&desk, cx, |cx| cx.simulate_keystrokes("enter"));
    assert_eq!(answers(&desk)[0]["comment"], "Good hut.");
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn undo_keeps_the_notice_open_and_ends_nothing(cx: &mut gpui::TestAppContext) {
    let desk = FakeDesk::start(vec![notice("AH7", "finished")]);
    let node = FakeNode::start(&["hut-lead"], &[]);
    work(&node, &[("hut-lead", "")]);
    let dir = scratch("notice-undo");
    let (app, cx) = open_told(&desk, &node, &dir, cx);
    read(&app, cx);
    click(cx, "close-work");
    app.update(cx, |a, cx| a.undo_answer(cx));
    cx.executor()
        .advance_clock(Duration::from_millis(ahjo_app_desk::tokens::UNDO_MS + 100));
    cx.run_until_parked();
    assert!(answers(&desk).is_empty());
    assert_eq!(ended(&node), 0);
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn a_session_he_was_not_shown_is_ended_only_when_he_says(cx: &mut gpui::TestAppContext) {
    let desk = FakeDesk::start(vec![notice("AH7", "failed")]);
    let node = FakeNode::start(&["hut-lead"], &[]);
    work(&node, &[("hut-lead", "")]);
    let dir = scratch("notice-unseen");
    let (app, cx) = open_told(&desk, &node, &dir, cx);
    read(&app, cx);
    work(&node, &[("hut-lead", ""), ("hut-late", "")]);
    close(&desk, cx, |cx| click(cx, "close-work"));
    let words = failure(&app, cx);
    assert!(
        words.contains("hut-late") && !words.contains("hut-lead"),
        "{words}"
    );
    assert_eq!(ended(&node), 0);
    click(cx, "status-action");
    until(cx, "them to be ended", |_| ended(&node) == 1);
    assert!(node.state.lock().unwrap().work.is_empty(), "both ended");
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn a_node_that_cannot_read_ends_nothing_and_the_notice_stays_closed(cx: &mut gpui::TestAppContext) {
    let desk = FakeDesk::start(vec![notice("AH7", "blocked")]);
    let node = FakeNode::start(&["hut-lead"], &[]);
    work(&node, &[("hut-lead", "")]);
    node.state.lock().unwrap().end_fails = Some("the relay runs could not be read".into());
    let dir = scratch("notice-unread");
    let (app, cx) = open_told(&desk, &node, &dir, cx);
    read(&app, cx);
    app.read_with(cx, |a, _| {
        assert!(matches!(a.ends(), Some(Ends::Failed(w)) if w.contains("relay runs")));
    });
    close(&desk, cx, |cx| click(cx, "close-work"));
    let words = failure(&app, cx);
    assert!(words.starts_with("AH7 is closed, but"), "{words}");
    app.read_with(cx, |a, _| {
        assert_eq!(a.ask(&(0, "AH7".into())).unwrap().status, "closed");
    });
    assert_eq!(ended(&node), 0);
    // Tried again, it can read: he is shown the name before it ends.
    node.state.lock().unwrap().end_fails = None;
    click(cx, "status-action");
    until(cx, "the session to be named", |cx| {
        failure(&app, cx).contains("hut-lead")
    });
    assert_eq!(ended(&node), 0);
    click(cx, "status-action");
    until(cx, "them to be ended", |_| ended(&node) == 1);
    assert!(!failed(&app, cx), "they ended: nothing says they did not");
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn send_back_tells_the_lead_and_ends_nothing(cx: &mut gpui::TestAppContext) {
    let desk = FakeDesk::start(vec![notice("AH7", "finished")]);
    let node = FakeNode::start(&["hut-lead"], &[]);
    work(&node, &[("hut-lead", "")]);
    let dir = scratch("notice-back");
    let (app, cx) = open_told(&desk, &node, &dir, cx);
    read(&app, cx);
    click(cx, "send-back");
    assert!(answers(&desk).is_empty(), "it needs a reason");
    cx.simulate_input("The door still leaks.");
    click(cx, "send-back");
    until(cx, "the lead to be told", |_| !node.sent().is_empty());
    assert!(!failed(&app, cx), "the refusal is answered: it goes");
    assert_eq!(
        answers(&desk),
        [
            json!({"round": 1, "verdict": "send back", "comment": "The door still leaks.", "to_tell": true})
        ]
    );
    let (session, note) = node.sent()[0].clone();
    assert_eq!(session, "hut-lead");
    assert!(note.contains("sent it back"), "{note}");
    assert_eq!(ended(&node), 0);
    let _ = std::fs::remove_dir_all(dir);
}
