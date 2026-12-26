//! What happens on Send, Drop and Undo (AH144): the next ask is in front at
//! once and takes his typing, his answers go to the desk one at a time in
//! his order, and one the desk refuses is on its row again without moving
//! him. The gesture that shows it changes nothing he can reach.

mod support;

use ahjo_app_desk::answer::Verdict;
use ahjo_app_desk::app::DeskApp;
use ahjo_app_desk::tokens;
use gpui::{Entity, VisualTestContext};
use std::time::Duration;
use support::*;

/// Asks AH1, AH2 and AH3, listed in that order, the first in front.
fn three(dir: &std::path::Path, cx: &mut gpui::TestAppContext) -> (FakeDesk, Opened) {
    let asks = (1..=3).map(|n| {
        let mut ask = picture_ask(&format!("AH{n}"));
        ask["created_at"] = format!("2026-11-23T09:0{}:00+00:00", 9 - n).into();
        ask
    });
    let desk = FakeDesk::start(asks.collect());
    let (app, cx) = open(&desk, dir, cx);
    let cx = cx.clone();
    (desk, Opened { app, cx })
}

struct Opened {
    app: Entity<DeskApp>,
    cx: VisualTestContext,
}

fn front(app: &Entity<DeskApp>, cx: &VisualTestContext) -> Option<String> {
    app.read_with(cx, |a, _| a.current_ask().map(|ask| ask.id.clone()))
}

fn waiting(app: &Entity<DeskApp>, cx: &VisualTestContext) -> Vec<String> {
    app.read_with(cx, |a, _| a.queue().into_iter().map(|key| key.1).collect())
}

fn moves(app: &Entity<DeskApp>, cx: &VisualTestContext) -> bool {
    app.read_with(cx, |a, _| a.is_moving())
}

/// Runs what moves to its end, a frame drawn there.
fn settle(cx: &mut VisualTestContext) {
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

#[gpui::test]
fn the_next_ask_takes_his_typing_as_the_gesture_starts(cx: &mut gpui::TestAppContext) {
    let dir = scratch("send-next");
    let (desk, Opened { app, mut cx }) = three(&dir, cx);
    let cx = &mut cx;
    cx.simulate_input("The darker one.");
    let rest = |cx: &mut VisualTestContext| {
        ["send", "turns", "answer-column"].map(|part| cx.debug_bounds(part).unwrap())
    };
    let before = rest(cx);
    cx.simulate_keystrokes("ctrl-enter");
    assert!(moves(&app, cx));
    assert_eq!(front(&app, cx).as_deref(), Some("AH2"));
    assert_eq!(waiting(&app, cx), ["AH2", "AH3"]);
    cx.simulate_input("Lands");
    assert!(moves(&app, cx), "typing ends nothing");
    assert_eq!(app.read_with(cx, |a, _| a.draft().words), "Lands");
    assert_eq!(rest(cx), before, "nothing he uses moves");
    settle(cx);
    assert!(!moves(&app, cx));
    assert_eq!(rest(cx), before);
    until(cx, "the answer", |_| !desk.posts().is_empty());
    assert_eq!(desk.posts()[0].1["comment"], "The darker one.");
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn what_he_chooses_while_it_moves_ends_it(cx: &mut gpui::TestAppContext) {
    let dir = scratch("send-ends");
    let (_desk, Opened { app, mut cx }) = three(&dir, cx);
    let cx = &mut cx;
    app.update(cx, |a, cx| a.send(Verdict::LooksGood, cx));
    cx.run_until_parked();
    assert!(moves(&app, cx));
    // An option of the ask that is opening is where it comes to rest.
    click(cx, "option-1");
    assert!(!moves(&app, cx));
    assert_eq!(app.read_with(cx, |a, _| a.draft().pick), Some(1));
    app.update(cx, |a, cx| a.send(Verdict::Send, cx));
    cx.run_until_parked();
    assert!(moves(&app, cx));
    app.update(cx, |a, cx| a.open(Some((0, "AH3".into())), cx));
    assert!(!moves(&app, cx), "his own choice snaps");
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn less_motion_asked_for_moves_nothing(cx: &mut gpui::TestAppContext) {
    let dir = scratch("send-still");
    let (_desk, Opened { app, mut cx }) = three(&dir, cx);
    let cx = &mut cx;
    cx.update(|_, cx| cx.set_reduce_motion(true));
    app.update(cx, |a, cx| a.send(Verdict::LooksGood, cx));
    assert!(!moves(&app, cx));
    assert_eq!(front(&app, cx).as_deref(), Some("AH2"));
    let _ = std::fs::remove_dir_all(dir);
}

/// What the status line says went wrong.
fn failure(app: &Entity<DeskApp>, cx: &VisualTestContext) -> Option<String> {
    app.read_with(cx, |a, cx| {
        let said = a.frame.read(cx).status_shown().cloned()?;
        said.failure.then(|| said.text.to_string())
    })
}

#[gpui::test]
fn answers_reach_the_desk_in_the_order_he_gave_them(cx: &mut gpui::TestAppContext) {
    let dir = scratch("send-order");
    let (desk, Opened { app, mut cx }) = three(&dir, cx);
    let cx = &mut cx;
    desk.hold(true);
    app.update(cx, |a, cx| {
        a.send(Verdict::Elsewhere, cx);
        a.send(Verdict::LooksGood, cx);
        a.drop_ask(cx);
        assert!(a.current.is_none() && a.queue().is_empty());
    });
    until(cx, "the first", |_| !desk.came().is_empty());
    // Past Drop's undo: it goes too, once the ones before it are there.
    cx.executor()
        .advance_clock(Duration::from_millis(tokens::UNDO_MS + 200));
    cx.run_until_parked();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(desk.came(), ["/api/asks/AH1/answer"], "one at a time");
    desk.hold(false);
    until(cx, "all three", |_| desk.posts().len() == 3);
    let said = ["AH1/answer", "AH2/answer", "AH3/drop"];
    assert_eq!(desk.came(), said.map(|to| format!("/api/asks/{to}")));
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn a_desk_that_takes_its_time_holds_up_no_other(cx: &mut gpui::TestAppContext) {
    let slow = FakeDesk::start(vec![picture_ask("AH1")]);
    let quick = FakeDesk::start(vec![picture_ask("KQ1"), picture_ask("KQ2")]);
    let dir = scratch("send-desks");
    let (app, cx) = open_desks(&[("Slow", &slow), ("Quick", &quick)], &dir, cx);
    until(cx, "the asks", |cx| waiting(&app, cx).len() == 3);
    slow.hold(true);
    app.update(cx, |a, cx| {
        a.open(Some((0, "AH1".into())), cx);
        a.send(Verdict::LooksGood, cx);
        a.send(Verdict::LooksGood, cx);
    });
    until(cx, "the other desk's", |_| !quick.posts().is_empty());
    assert!(slow.posts().is_empty());
    // Seen alone, the other desk's list has no row for one refused here.
    app.update(cx, |a, cx| a.set_only(Some(1), cx));
    slow.state.lock().unwrap().refuse = true;
    slow.hold(false);
    until(cx, "why it was not sent", |cx| {
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.debug_bounds("sent-line").is_some()
    });
    click(cx, "sent-line");
    assert_eq!(front(&app, cx).as_deref(), Some("AH1"));
    let _ = std::fs::remove_dir_all(dir);
}

/// A new round came while his answer to the old one was on its way: no row
/// is left to say it was refused, so it is said until he closes it.
#[gpui::test]
fn an_answer_whose_round_is_over_says_it_was_not_sent(cx: &mut gpui::TestAppContext) {
    let dir = scratch("send-old-round");
    let (desk, Opened { app, mut cx }) = three(&dir, cx);
    let cx = &mut cx;
    desk.hold(true);
    app.update(cx, |a, cx| a.send(Verdict::LooksGood, cx));
    until(cx, "it to go", |_| !desk.came().is_empty());
    {
        let mut state = desk.state.lock().unwrap();
        state.asks[0]["round"] = 2.into();
        state.asks[0]["revision"] = 2.into();
        state.refuse = true;
    }
    let read = desk.read();
    app.update(cx, |a, cx| a.refresh_all(cx));
    until(cx, "the new round", |_| desk.read() > read);
    desk.hold(false);
    until(cx, "why it was not sent", |cx| {
        cx.executor().advance_clock(Duration::from_millis(100));
        failure(&app, cx).is_some()
    });
    let said = failure(&app, cx).unwrap();
    assert!(
        said.starts_with("Not sent · ") && said.ends_with("AH1 to look at"),
        "{said}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn ctrl_z_takes_back_a_drop_after_his_own_words(cx: &mut gpui::TestAppContext) {
    let dir = scratch("send-ctrl-z");
    let (desk, Opened { app, mut cx }) = three(&dir, cx);
    let cx = &mut cx;
    app.update(cx, |a, cx| a.drop_ask(cx));
    settle(cx);
    cx.simulate_input("Lands");
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(app.read_with(cx, |a, _| a.draft().words), "");
    assert_eq!(front(&app, cx).as_deref(), Some("AH2"));
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(front(&app, cx).as_deref(), Some("AH1"));
    // In full view what is said of it shows too.
    app.update(cx, |a, cx| a.toggle_full(cx));
    settle(cx);
    app.update(cx, |a, cx| a.drop_ask(cx));
    settle(cx);
    assert!(cx.debug_bounds("sent-line").is_some());
    click(cx, "undo");
    assert_eq!(front(&app, cx).as_deref(), Some("AH1"));
    assert!(desk.came().is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn the_window_closes_once_his_answers_are_there(cx: &mut gpui::TestAppContext) {
    let dir = scratch("send-close");
    let (desk, Opened { app, mut cx }) = three(&dir, cx);
    let cx = &mut cx;
    desk.hold(true);
    app.update(cx, |a, cx| a.send(Verdict::LooksGood, cx));
    assert!(!cx.simulate_close(), "it stays while they go");
    // One that comes back keeps it open.
    desk.state.lock().unwrap().refuse = true;
    desk.hold(false);
    until(cx, "it to come back", |cx| {
        cx.executor().advance_clock(Duration::from_millis(100));
        waiting(&app, cx).len() == 3
    });
    settle(cx);
    assert_eq!(cx.windows().len(), 1);
    desk.state.lock().unwrap().refuse = false;
    desk.hold(true);
    app.update(cx, |a, cx| a.send(Verdict::LooksGood, cx));
    assert!(!cx.simulate_close());
    desk.hold(false);
    until(cx, "the window to close", |cx| cx.windows().is_empty());
    assert_eq!(desk.posts().len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn a_drop_he_could_still_undo_goes_before_the_window_closes(cx: &mut gpui::TestAppContext) {
    let dir = scratch("drop-close");
    let (desk, Opened { app, mut cx }) = three(&dir, cx);
    let cx = &mut cx;
    app.update(cx, |a, cx| a.drop_ask(cx));
    assert!(!cx.simulate_close());
    until(cx, "the window to close", |cx| cx.windows().is_empty());
    assert_eq!(desk.came().len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

/// The window waits for the session to be told too, and stays to say it
/// was not.
#[gpui::test]
fn the_window_closes_once_the_agent_is_told(cx: &mut gpui::TestAppContext) {
    let dir = scratch("tell-close");
    let asks = ["AH1", "AH2"].map(|id| {
        let mut ask = picture_ask(id);
        ask["session"] = "cc-lamps".into();
        ask
    });
    let desk = FakeDesk::start(asks.to_vec());
    let node = FakeNode::start(&["cc-lamps"], &[]);
    let (app, cx) = open_told(&desk, &node, &dir, cx);
    node.state.lock().unwrap().deaf = vec!["cc-lamps".into()];
    app.update(cx, |a, cx| a.send(Verdict::LooksGood, cx));
    assert!(!cx.simulate_close());
    until(cx, "the failure", |cx| {
        app.read_with(cx, |a, cx| {
            let said = a.frame.read(cx).status_shown().map(|s| s.text.clone());
            said.is_some_and(|said| said.contains("was not told"))
        })
    });
    settle(cx);
    assert_eq!(cx.windows().len(), 1);
    node.state.lock().unwrap().deaf.clear();
    app.update(cx, |a, cx| a.send(Verdict::LooksGood, cx));
    assert!(!cx.simulate_close());
    until(cx, "the window to close", |cx| cx.windows().is_empty());
    assert_eq!(node.state.lock().unwrap().sent.len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

/// He closes the window while his answer is on its way, and the session then
/// asks something for hours: he hears that the desk has the answer, and that
/// only the session is not told if he leaves now (ahjo-7wo3).
#[gpui::test]
fn what_he_leaves_without_is_said_as_it_is(cx: &mut gpui::TestAppContext) {
    let dir = scratch("tell-close-waits");
    let mut ask = picture_ask("AH1");
    ask["session"] = "cc-lamps".into();
    let desk = FakeDesk::start(vec![ask]);
    let node = FakeNode::start(&["cc-lamps"], &[]);
    node.state.lock().unwrap().asking = vec!["cc-lamps".into()];
    let (app, cx) = open_told(&desk, &node, &dir, cx);
    let said = |cx: &VisualTestContext| {
        app.read_with(cx, |a, cx| {
            let said = a.frame.read(cx).status_shown().map(|s| s.text.clone());
            said.unwrap_or_default()
        })
    };
    desk.hold(true);
    app.update(cx, |a, cx| a.send(Verdict::LooksGood, cx));
    assert!(!cx.simulate_close());
    let words = said(cx);
    assert!(words.starts_with("Finishing with your last"), "{words}");
    desk.hold(false);
    until(cx, "that the desk has it", |cx| {
        said(cx).starts_with("The desk has your answers. Closing once")
    });
    assert_eq!(cx.windows().len(), 1);
    assert!(cx.simulate_close(), "a second close leaves");
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn a_read_of_the_desk_cuts_no_throw_short(cx: &mut gpui::TestAppContext) {
    let desk = FakeDesk::start(vec![picture_ask("AH1")]);
    let dir = scratch("send-last");
    let (app, cx) = open(&desk, &dir, cx);
    desk.hold(true);
    app.update(cx, |a, cx| a.send(Verdict::LooksGood, cx));
    let read = desk.read();
    app.update(cx, |a, cx| a.refresh_all(cx));
    until(cx, "the read", |cx| {
        desk.read() > read && app.read_with(cx, |a, _| a.current.is_none())
    });
    cx.run_until_parked();
    assert!(moves(&app, cx));
    desk.hold(false);
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn a_refused_answer_is_on_its_row_and_he_stays_where_he_is(cx: &mut gpui::TestAppContext) {
    let dir = scratch("send-refused");
    let (desk, Opened { app, mut cx }) = three(&dir, cx);
    let cx = &mut cx;
    app.update(cx, |a, cx| a.pick(1, cx));
    cx.run_until_parked();
    cx.simulate_input("The darker one.");
    desk.state.lock().unwrap().refuse = true;
    cx.simulate_keystrokes("ctrl-enter");
    assert!(cx.debug_bounds("latest").is_some());
    until(cx, "it to come back", |cx| {
        cx.executor().advance_clock(Duration::from_millis(100));
        waiting(&app, cx) == ["AH1", "AH2", "AH3"]
    });
    settle(cx);
    assert!(cx.debug_bounds("refused").is_some());
    assert!(cx.debug_bounds("latest").is_none(), "it is in one place");
    assert_eq!(front(&app, cx).as_deref(), Some("AH2"), "he stays");
    app.read_with(cx, |a, _| {
        let why = a.refusal(0, a.ask(&(0, "AH1".into())).unwrap()).unwrap();
        assert!(why.starts_with("Not sent · ") && why.contains("restarting"));
    });
    // Whole again when he opens it, and sent the same way.
    app.update(cx, |a, cx| a.open(Some((0, "AH1".into())), cx));
    cx.run_until_parked();
    let draft = app.read_with(cx, |a, _| a.draft());
    assert_eq!((draft.pick, &*draft.words), (Some(1), "The darker one."));
    desk.state.lock().unwrap().refuse = false;
    cx.simulate_keystrokes("ctrl-enter");
    until(cx, "it to go", |_| !desk.posts().is_empty());
    assert!(cx.debug_bounds("refused").is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn with_nothing_in_front_a_refused_answer_opens_its_ask(cx: &mut gpui::TestAppContext) {
    let desk = FakeDesk::start(vec![picture_ask("AH1")]);
    let dir = scratch("send-refused-last");
    let (app, cx) = open(&desk, &dir, cx);
    desk.state.lock().unwrap().refuse = true;
    app.update(cx, |a, cx| a.send(Verdict::LooksGood, cx));
    assert_eq!(front(&app, cx), None);
    until(cx, "its ask", |cx| {
        cx.executor().advance_clock(Duration::from_millis(100));
        front(&app, cx).is_some()
    });
    let _ = std::fs::remove_dir_all(dir);
}

/// With the list away what is said of his answer stands over the column's
/// head: the ask under it never moves (ahjo-st3i).
#[gpui::test]
fn with_the_list_away_what_is_said_moves_nothing(cx: &mut gpui::TestAppContext) {
    let dir = scratch("send-folded");
    let (desk, Opened { app, mut cx }) = three(&dir, cx);
    let cx = &mut cx;
    app.update(cx, |a, cx| a.toggle_fold(cx));
    // It slides by the clock on the wall, which `settle` does not move.
    until(cx, "the list to slide away", |cx| {
        cx.debug_bounds("list-left").is_none()
    });
    settle(cx);
    let at = |cx: &mut VisualTestContext| cx.debug_bounds("turns").unwrap().origin;
    let before = at(cx);
    click(cx, "drop");
    assert!(cx.debug_bounds("sent-line").is_some());
    assert_eq!(at(cx), before);
    settle(cx);
    click(cx, "undo");
    assert_eq!(front(&app, cx).as_deref(), Some("AH1"));
    assert_eq!(at(cx), before);
    settle(cx);
    desk.state.lock().unwrap().refuse = true;
    app.update(cx, |a, cx| a.send(Verdict::LooksGood, cx));
    until(cx, "why it was not sent", |cx| {
        cx.executor().advance_clock(Duration::from_millis(100));
        app.read_with(cx, |a, _| a.queue().len() == 3)
    });
    cx.executor().advance_clock(Duration::from_secs(60));
    settle(cx);
    assert_eq!(at(cx), before);
    click(cx, "sent-line");
    assert_eq!(front(&app, cx).as_deref(), Some("AH1"));
    let _ = std::fs::remove_dir_all(dir);
}

/// A read while Done is on its way still has the last check: that is no
/// word on the new one.
#[gpui::test]
fn the_last_failed_check_is_not_taken_for_the_one_he_started(cx: &mut gpui::TestAppContext) {
    let dir = scratch("done-held");
    let mut job = picture_ask("AH1");
    job["kind"] = "hands".into();
    job["session"] = "cc-lamps".into();
    job["check"] = serde_json::json!({"ok": false, "summary": "no lamp in out/"});
    let desk = FakeDesk::start(vec![job]);
    let node = FakeNode::start(&["cc-lamps"], &[]);
    let (app, cx) = open_told(&desk, &node, &dir, cx);
    desk.hold(true);
    click(cx, "done");
    until(cx, "Done to be on its way", |_| !desk.came().is_empty());
    // A second press while it is starts nothing more.
    click(cx, "done");

    desk.state.lock().unwrap().asks[0]["title"] = "Read meanwhile".into();
    app.update(cx, |a, cx| a.refresh_all(cx));
    until(cx, "the read", |cx| {
        app.read_with(cx, |a, _| {
            a.current_ask()
                .is_some_and(|ask| ask.title == "Read meanwhile")
        })
    });
    assert_eq!(failure(&app, cx), None);

    desk.hold(false);
    until(cx, "the check to run", |cx| {
        app.read_with(cx, |a, _| {
            let check = a.current_ask().and_then(|ask| ask.check.as_ref());
            check.is_some_and(|check| check.running)
        })
    });
    assert_eq!(desk.came(), ["/api/asks/AH1/done"]);
    {
        let ask = &mut desk.state.lock().unwrap().asks[0];
        ask["check"] = serde_json::json!({"ok": true, "summary": "1 lamp"});
        ask["status"] = "answered".into();
        ask["answer"] = serde_json::json!({"verdict": "acknowledge"});
    }
    for _ in 0..2 {
        let read = desk.read();
        app.update(cx, |a, cx| a.refresh_all(cx));
        until(cx, "the desk read again", |_| desk.read() > read);
        until(cx, "the agent told", |_| !node.sent().is_empty());
    }
    settle(cx);
    assert_eq!(node.sent().len(), 1);
    assert_eq!(failure(&app, cx), None);
    let _ = std::fs::remove_dir_all(dir);
}
