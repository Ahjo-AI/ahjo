//! The Answered list is where he looks up what he decided (AH124): every
//! ask that left Waiting stays in it, newest first, whatever its agent did
//! with it afterwards, and Find narrows it, forgiving a slipped letter.

mod support;

use serde_json::json;
use support::*;

fn left(id: &str, title: &str, status: &str, at: &str) -> serde_json::Value {
    let mut a = picture_ask(id);
    a["title"] = json!(title);
    a["status"] = json!(status);
    a["updated_at"] = json!(at);
    if status != "withdrawn" {
        a["answer"] =
            json!({"verdict": "pick", "options": ["Ember"], "comment": "warmer", "at": at});
    }
    a
}

#[gpui::test]
fn what_he_decided_stays_listed_and_is_found_by_its_words(cx: &mut gpui::TestAppContext) {
    let desk = FakeDesk::start(vec![
        left(
            "AH1",
            "Launch motion",
            "closed",
            "2026-12-01T09:00:00+00:00",
        ),
        left(
            "AH2",
            "Answered tab",
            "answered",
            "2026-12-03T09:00:00+00:00",
        ),
        left(
            "AH3",
            "Raven poses",
            "withdrawn",
            "2026-12-02T09:00:00+00:00",
        ),
        picture_ask("AH4"),
    ]);
    let dir = scratch("answered-list");
    let (app, cx) = open(&desk, &dir, cx);
    let ids = |cx: &mut gpui::VisualTestContext| {
        app.read_with(cx, |a, _| {
            a.answered()
                .into_iter()
                .map(|(_, id)| id)
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(
        ids(cx),
        ["AH2", "AH3", "AH1"],
        "closed and withdrawn stay, the open one does not, newest first"
    );

    app.update(cx, |a, cx| {
        a.set_list(ahjo_app_desk::app::List::Answered, cx)
    });
    cx.run_until_parked();
    let in_find = |cx: &mut gpui::VisualTestContext| {
        cx.update(|w, cx| app.read(cx).find.read(cx).is_focused(w))
    };
    cx.simulate_keystrokes("tab");
    assert!(in_find(cx), "Tab reaches Find");
    let before = app.read_with(cx, |a, _| a.current.clone());
    // J steps to the next ask anywhere else; in Find it is a letter.
    cx.simulate_keystrokes("j");
    assert_eq!(
        app.read_with(cx, |a, _| a.current.clone()),
        before,
        "J stayed in Find"
    );
    cx.simulate_keystrokes("backspace");
    // Typed key by key: no letter is taken as one of the Desk's keys.
    cx.simulate_keystrokes("l a n c h");
    cx.run_until_parked();
    assert_eq!(
        app.read_with(cx, |a, cx| a.find.read(cx).text.clone()),
        "lanch"
    );
    assert_eq!(ids(cx), ["AH1"], "a slipped letter is forgiven");

    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("warmer");
    cx.run_until_parked();
    assert_eq!(ids(cx), ["AH2", "AH1"], "his own words find his answers");
    cx.simulate_keystrokes("escape");
    assert_eq!(ids(cx).len(), 3, "Escape lets go of Find");
    assert!(
        app.read_with(cx, |a, _| !a.config.fold_list),
        "and leaves the list out"
    );
    cx.simulate_keystrokes("escape");
    assert!(
        app.read_with(cx, |a, _| a.config.fold_list),
        "then puts it away"
    );
    assert!(!in_find(cx), "and Find, put away, keeps no keys");
    let was = app.read_with(cx, |a, _| a.current.clone());
    cx.simulate_keystrokes("j");
    assert_ne!(
        app.read_with(cx, |a, _| a.current.clone()),
        was,
        "J steps again"
    );
    let _ = std::fs::remove_dir_all(dir);
}
