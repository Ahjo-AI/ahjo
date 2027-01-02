//! Drop (ahjo-q1zg): an ask no longer worth answering leaves his list
//! and goes to the desk's drop with his words, once it has waited out an
//! undo.

mod support;

use serde_json::json;
use support::*;

#[gpui::test]
fn a_dropped_ask_leaves_the_list(cx: &mut gpui::TestAppContext) {
    let desk = FakeDesk::start(vec![picture_ask("AH7"), picture_ask("AH8")]);
    let dir = scratch("drop");
    let (app, cx) = open(&desk, &dir, cx);
    app.update(cx, |a, cx| a.open(Some((0, "AH7".into())), cx));
    cx.run_until_parked();
    cx.simulate_input("An experiment I am burying.");
    cx.run_until_parked();

    click(cx, "drop");
    assert!(
        desk.posts().is_empty(),
        "nothing goes while it can be undone"
    );
    let undo = std::time::Duration::from_millis(ahjo_app_desk::tokens::UNDO_MS);
    cx.executor().advance_clock(undo);
    until(cx, "the drop to be posted", |_| !desk.posts().is_empty());
    assert_eq!(
        desk.posts(),
        vec![(
            "ask_end AH7".to_string(),
            json!({"how": "drop", "round": 1, "comment": "An experiment I am burying."})
        )]
    );
    until(cx, "the desk's word that it is dropped", |cx| {
        app.read_with(cx, |a, _| {
            a.ask(&(0, "AH7".into()))
                .is_some_and(|a| a.status == "dropped")
        })
    });
    cx.executor().advance_clock(undo);
    cx.run_until_parked();
    app.read_with(cx, |a, _| {
        assert!(!a.queue().contains(&(0, "AH7".into())), "off his list");
        // AH124: what he dropped stays findable with what he decided,
        // marked as dropped.
        assert!(a.answered().contains(&(0, "AH7".into())), "kept, marked");
        assert_eq!(
            a.ask(&(0, "AH7".into())).and_then(|a| a.taken_off()),
            Some("Dropped")
        );
    });
    let _ = std::fs::remove_dir_all(dir);
}
