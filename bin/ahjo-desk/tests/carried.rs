//! What he wrote for a round that ended before he sent it (ahjo-o25f).

mod support;

use ahjo_app_desk::app::DeskApp;
use gpui::{Entity, VisualTestContext};
use serde_json::{Value, json};
use support::*;

/// The Desk on asks AH1 and AH2, with `words` written on AH1.
fn write<'a>(
    desk: &FakeDesk,
    name: &str,
    words: &str,
    cx: &'a mut gpui::TestAppContext,
) -> (Entity<DeskApp>, &'a mut VisualTestContext) {
    let (app, cx) = open(desk, &scratch(name), cx);
    app.update(cx, |a, cx| a.open(Some((0, "AH1".into())), cx));
    cx.run_until_parked();
    cx.simulate_input(words);
    cx.run_until_parked();
    (app, cx)
}

/// AH1 as the desk has it from now on, read by the app.
fn becomes(
    desk: &FakeDesk,
    app: &Entity<DeskApp>,
    cx: &mut VisualTestContext,
    more: &[(&str, Value)],
) {
    let read = {
        let mut state = desk.state.lock().unwrap();
        for (field, value) in more {
            state.asks[0][*field] = value.clone();
        }
        state.asks[0]["revision"] = json!(9);
        state.read
    };
    app.update(cx, |a, cx| a.refresh_all(cx));
    until(cx, "it read", |cx| {
        desk.read() > read
            && app.read_with(cx, |a, _| {
                a.ask(&(0, "AH1".into())).is_some_and(|a| a.revision == 9)
            })
    });
    cx.run_until_parked();
}

fn status(app: &Entity<DeskApp>, cx: &mut VisualTestContext) -> ahjo_app_kit::frame::Status {
    app.read_with(cx, |a, cx| a.frame.read(cx).status_shown().cloned())
        .expect("it is said")
}

fn withdraw(app: &Entity<DeskApp>, cx: &mut VisualTestContext) {
    app.update(cx, |a, cx| {
        let at = a.frame.read(cx).status_shown().unwrap().at;
        a.frame.update(cx, |f, cx| f.withdraw(at, cx));
    });
    cx.run_until_parked();
}

#[gpui::test]
fn what_he_wrote_goes_into_his_answer_to_the_new_round(cx: &mut gpui::TestAppContext) {
    let desk = FakeDesk::start(vec![picture_ask("AH1"), picture_ask("AH2")]);
    let (app, cx) = write(&desk, "carried-round", "The darker one.", cx);
    app.update(cx, |a, _| {
        let draft = a.draft_mut().unwrap();
        draft.pick = Some(0);
        draft.attachments = vec!["plan".into()];
    });
    becomes(&desk, &app, cx, &[("round", json!(2))]);
    app.read_with(cx, |a, cx| {
        let draft = a.draft();
        assert_eq!(draft.words, "The darker one.");
        assert_eq!(a.words.read(cx).text, "The darker one.");
        assert_eq!(draft.attachments, ["plan"]);
        assert_eq!(draft.pick, None, "a pick was of what the old round showed");
    });
    let is_said = |cx: &mut VisualTestContext| {
        let said = status(&app, cx).text;
        assert!(said.starts_with("New round on AH1."), "{said}");
    };
    is_said(cx);
    // Other words cover it: it is said again.
    app.update(cx, |a, cx| a.fail("Not reached", cx));
    cx.run_until_parked();
    assert_eq!(status(&app, cx).text, "Not reached");
    withdraw(&app, cx);
    is_said(cx);
    // Once he has closed it, no more.
    withdraw(&app, cx);
    app.read_with(cx, |a, cx| {
        assert!(a.frame.read(cx).status_shown().is_none())
    });
    assert!(desk.posts().is_empty(), "his to send");
}

/// A mark without words says what it was and where in his answer to the new
/// round, as on the browser page; one the desk has says nothing (ahjo-89jn).
#[gpui::test]
fn a_mark_without_words_goes_into_his_answer_to_the_new_round(cx: &mut gpui::TestAppContext) {
    let had = json!({"id": "p1", "kind": "pin", "media": "m1", "points": [[0.1, 0.1]]});
    let mut first = picture_ask("AH1");
    first["marks"] = json!([had]);
    let desk = FakeDesk::start(vec![first.clone(), picture_ask("AH2")]);
    let (app, cx) = write(&desk, "carried-mark", "Nearly.", cx);
    let pin = json!({"id": "p2", "kind": "pin", "media": "m1", "points": [[0.25, 0.5]]});
    app.update(cx, |a, _| {
        let mark = serde_json::from_value(pin).unwrap();
        a.edit_marks(|marks| marks.push(mark));
    });
    let next = [
        ("round", json!(2)),
        ("marks", json!([])),
        ("history", json!([first])),
    ];
    becomes(&desk, &app, cx, &next);
    let words = app.read_with(cx, |a, _| a.draft().words.clone());
    let told = "Round 1, slate.png · Pin, 25% from the left and 50% from the top";
    assert_eq!(words, format!("Nearly.\n\n{told}"));
}

#[gpui::test]
fn what_he_wrote_on_an_ask_closed_meanwhile_is_his_to_copy(cx: &mut gpui::TestAppContext) {
    let desk = FakeDesk::start(vec![picture_ask("AH1"), picture_ask("AH2")]);
    let (app, cx) = write(&desk, "carried-closed", "  The darker one.", cx);
    let answer = json!({"verdict": "accept", "options": [], "comment": "", "at": ""});
    let closed = [("status", json!("answered")), ("answer", answer)];
    becomes(&desk, &app, cx, &closed);
    let said = status(&app, cx);
    assert!(said.failure, "it stays until he closes it");
    assert!(said.text.starts_with("AH1 closed before"), "{}", said.text);
    let kept = |cx: &mut VisualTestContext| app.read_with(cx, |a, _| a.drafts.len());
    // Other words cover it: it is kept, and said again.
    app.update(cx, |a, cx| a.fail("Not reached", cx));
    cx.run_until_parked();
    assert_eq!((&*status(&app, cx).text, kept(cx)), ("Not reached", 1));
    withdraw(&app, cx);
    let (label, copy) = status(&app, cx).action.unwrap();
    assert_eq!(label, "Copy your words");
    cx.update(|window, cx| copy(window, cx));
    let copied = cx.update(|_, cx| cx.read_from_clipboard()).unwrap();
    assert_eq!(copied.text().as_deref(), Some("  The darker one."));
    cx.run_until_parked();
    assert_eq!(kept(cx), 0, "he has them");
    app.read_with(cx, |a, cx| {
        assert!(a.frame.read(cx).status_shown().is_none())
    });
}

/// His own answer is no news to him: not while it waits out its undo, on
/// its way, or once the desk has it.
#[gpui::test]
fn an_answer_he_sent_is_not_said_to_be_unsent(cx: &mut gpui::TestAppContext) {
    let desk = FakeDesk::start(vec![picture_ask("AH1"), picture_ask("AH2")]);
    let (app, cx) = write(&desk, "carried-sent", "The darker one.", cx);
    app.update(cx, |a, cx| a.send(ahjo_app_desk::answer::Verdict::Send, cx));
    let undo = std::time::Duration::from_millis(ahjo_app_desk::tokens::UNDO_MS);
    cx.executor().advance_clock(undo);
    until(cx, "it sent", |cx| {
        app.read_with(cx, |a, _| {
            a.ask(&(0, "AH1".into())).is_some_and(|a| !a.is_open())
        })
    });
    app.update(cx, |a, cx| a.refresh_all(cx));
    cx.run_until_parked();
    let said = app.read_with(cx, |a, cx| a.frame.read(cx).status_shown().cloned());
    assert!(!said.is_some_and(|s| s.failure), "nothing was lost");
    app.read_with(cx, |a, _| assert!(a.drafts.is_empty()));
}

#[gpui::test]
fn a_file_still_on_its_way_goes_into_his_answer_to_the_new_round(cx: &mut gpui::TestAppContext) {
    let dir = scratch("carried-file");
    let desk = FakeDesk::start(vec![picture_ask("AH1")]);
    let (app, cx) = open(&desk, &dir, cx);
    app.update(cx, |a, cx| a.open(Some((0, "AH1".into())), cx));
    let path = dir.join("notes.txt");
    std::fs::write(&path, b"123").unwrap();
    let position = centre(cx, "stage");
    // The desk takes nothing in until the new round is there.
    let held = desk.state.lock().unwrap();
    cx.simulate_event(gpui::FileDropEvent::Entered {
        position,
        paths: gpui::ExternalPaths(std::iter::once(path).collect()),
    });
    cx.simulate_event(gpui::FileDropEvent::Submit { position });
    app.update(cx, |a, cx| {
        a.desks[0].asks[0].round = 2;
        a.send(ahjo_app_desk::answer::Verdict::Send, cx);
    });
    let said = status(&app, cx).text;
    assert!(said.starts_with("Wait for the files"), "{said}");
    drop(held);
    until(cx, "the upload", |cx| {
        app.read_with(cx, |a, _| !a.draft().attachments.is_empty())
    });
    app.read_with(cx, |a, _| {
        assert_eq!(
            a.draft().file_names[&sent_file("notes.txt", b"123")],
            "notes.txt"
        );
        assert_eq!(a.drafts.len(), 1, "none is left on the old round");
    });
    std::fs::remove_dir_all(dir).unwrap();
}
