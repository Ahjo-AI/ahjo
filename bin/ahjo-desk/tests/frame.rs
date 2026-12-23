//! The Desk on the kit's frame, against a desk of the test's own: Escape
//! closes one thing at a time, an error stays until he closes it, and an
//! edit to `desk.json` made outside the Desk applies at once.

mod support;

use ahjo_app_desk::desk::Config;
use ahjo_testkit::app::bounds;
use std::time::Duration;
use support::*;

/// Escape closes only what stands on top: the menu, then the theme picker
/// over Settings, then Settings; the ask in front is never touched.
#[gpui::test]
fn escape_closes_only_the_top_layer(cx: &mut gpui::TestAppContext) {
    let desk = FakeDesk::start(vec![
        doc_ask("AH1", "A document."),
        doc_ask("AH2", "Another."),
    ]);
    let dir = scratch("escape");
    let (app, cx) = open(&desk, &dir, cx);
    let current = |cx: &mut gpui::VisualTestContext| {
        app.read_with(cx, |a, _| a.current_ask().map(|a| a.id.clone()))
    };
    let first = current(cx);

    click(cx, "menu-open");
    until(cx, "the menu", |cx| {
        app.read_with(cx, |a, cx| a.menu_open(cx))
    });
    cx.simulate_keystrokes("escape");
    until(cx, "the menu to close", |cx| {
        app.read_with(cx, |a, cx| !a.menu_open(cx))
    });
    assert_eq!(current(cx), first, "the ask in front stays");
    assert!(bounds(cx, "list-left").is_some(), "the list stays");

    cx.simulate_keystrokes("ctrl-,");
    until(cx, "Settings", |cx| bounds(cx, "settings-layer").is_some());
    click(cx, "theme-open");
    until(cx, "the theme picker", |cx| {
        bounds(cx, "theme-picker").is_some()
    });
    cx.simulate_keystrokes("escape");
    until(cx, "the picker to close", |cx| {
        bounds(cx, "theme-picker").is_none()
    });
    assert!(
        app.read_with(cx, |a, cx| a.settings_open(cx)),
        "Settings stay under the picker"
    );
    cx.simulate_keystrokes("escape");
    until(cx, "Settings to close", |cx| {
        app.read_with(cx, |a, cx| !a.settings_open(cx))
    });
    assert_eq!(current(cx), first, "the ask in front stays");
    let _ = std::fs::remove_dir_all(dir);
}

/// What went wrong is said in the answer's flow and stays long after a
/// moment's word would have gone, until he closes it.
#[gpui::test]
fn an_error_stays_until_closed(cx: &mut gpui::TestAppContext) {
    let desk = FakeDesk::start(vec![doc_ask("AH1", "A document.")]);
    let dir = scratch("error-stays");
    let (app, cx) = open(&desk, &dir, cx);
    app.update(cx, |a, cx| a.fail("The desk could not be read", cx));
    until(cx, "the error", |cx| bounds(cx, "status-text").is_some());
    // In the answer's flow: beside the list, above the question, over
    // neither.
    let (status, list, turns) = (
        bounds(cx, "status").unwrap(),
        bounds(cx, "list-left").unwrap(),
        bounds(cx, "turns").unwrap(),
    );
    assert!(
        status.left() >= list.right(),
        "{status:?} over the list {list:?}"
    );
    assert!(
        status.bottom() <= turns.top(),
        "{status:?} over the question {turns:?}"
    );
    cx.executor().advance_clock(Duration::from_secs(60));
    until(cx, "a frame", |_| true);
    assert!(
        bounds(cx, "status-text").is_some(),
        "the error is still on screen a minute later"
    );
    click(cx, "status-close");
    until(cx, "the error to close", |cx| {
        bounds(cx, "status-text").is_none()
    });
    let _ = std::fs::remove_dir_all(dir);
}

/// `desk.json` edited outside the Desk (by hand, or by an agent) applies
/// at once: here the list is put away.
#[gpui::test]
fn an_outside_edit_to_desk_json_is_picked_up(cx: &mut gpui::TestAppContext) {
    let desk = FakeDesk::start(vec![doc_ask("AH1", "A document.")]);
    let dir = scratch("outside-edit");
    let (app, cx) = open(&desk, &dir, cx);
    assert!(bounds(cx, "list-left").is_some(), "the list shows");
    let edited = Config {
        fold_list: true,
        tell_session: false,
        ..Default::default()
    };
    std::fs::write(
        dir.join("desk.json"),
        ahjo_app_kit::settings_file::text(&edited),
    )
    .expect("the edit");
    until(cx, "the edit to apply", |cx| {
        app.read_with(cx, |a, _| a.config.fold_list)
    });
    until(cx, "the list to slide away", |cx| {
        bounds(cx, "list-left").is_none()
    });
    let _ = std::fs::remove_dir_all(dir);
}

/// Off the reply field, the page keys walk the asks a list's height at a
/// time, as many as the list shows less one, and Home and End go to its
/// ends; the ask opened takes the keyboard into his reply, as any ask
/// opened does. In the reply they are the field's; Ctrl with them still
/// steps one ask.
#[gpui::test]
fn the_page_keys_move_a_list_height_and_home_and_end_reach_the_ends(cx: &mut gpui::TestAppContext) {
    let asks = (0..40)
        .map(|i| doc_ask(&format!("AP{i:02}"), "A document."))
        .collect();
    let desk = FakeDesk::start(asks);
    let dir = scratch("pages");
    let (app, cx) = open(&desk, &dir, cx);
    let at = |cx: &mut gpui::VisualTestContext| {
        app.read_with(cx, |a, _| {
            let listed = a.listed();
            let page = ahjo_app_kit::widgets::cursor::page_in(&a.rail, 0..listed.len());
            (
                listed.iter().position(|k| Some(k) == a.current.as_ref()),
                listed.len(),
                page,
            )
        })
    };
    let replying = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, cx| app.read(cx).words.read(cx).is_focused(window))
    };
    // A key on the ask itself, as after a click on it.
    let on_ask = |key: &str, cx: &mut gpui::VisualTestContext| {
        app.update(cx, |a, cx| a.aim(ahjo_app_desk::app::Aim::Surface, cx));
        cx.run_until_parked();
        assert!(!replying(cx));
        cx.simulate_keystrokes(key);
        cx.run_until_parked();
    };
    assert!(replying(cx), "an opened ask has the keyboard in the reply");
    on_ask("home", cx);
    let (first, n, page) = at(cx);
    assert_eq!(first, Some(0));
    assert!(
        page > 1 && page + 1 < n,
        "the list shows some of {n} asks: {page}"
    );
    on_ask("pagedown", cx);
    assert_eq!(at(cx).0, Some(page), "one page down");
    assert!(replying(cx), "the ask opened has the keyboard in the reply");
    cx.simulate_keystrokes("pagedown");
    assert_eq!(at(cx).0, Some(page), "in the reply, the key is the field's");
    cx.simulate_keystrokes("ctrl-pagedown");
    assert_eq!(at(cx).0, Some(page + 1), "Ctrl steps one ask from anywhere");
    on_ask("end", cx);
    assert_eq!(at(cx).0, Some(n - 1));
    on_ask("pageup", cx);
    assert_eq!(at(cx).0, Some(n - 1 - page), "one page up");
    for _ in 0..6 {
        on_ask("pageup", cx);
    }
    assert_eq!(at(cx).0, Some(0), "stopping at the top");
    let _ = std::fs::remove_dir_all(dir);
}

/// The list put away by its own Close comes back from the rail, which
/// stays at the window's edge whatever the list does: closing the list
/// once left no way back the user could see.
#[gpui::test]
fn the_list_put_away_comes_back_from_the_rail(cx: &mut gpui::TestAppContext) {
    let desk = FakeDesk::start(vec![doc_ask("AH1", "A document.")]);
    let dir = scratch("list-back");
    let (app, cx) = open(&desk, &dir, cx);
    until(cx, "the list", |cx| bounds(cx, "list-left").is_some());
    let toggle = bounds(cx, "list-toggle").expect("the list's button on the rail");
    click(cx, "list-close");
    until(cx, "the list to go", |cx| bounds(cx, "list-left").is_none());
    assert!(
        app.read_with(cx, |a, _| a.config.fold_list),
        "put away, and kept so"
    );
    assert_eq!(
        bounds(cx, "list-toggle"),
        Some(toggle),
        "its way back stays where it was, on the rail"
    );
    click(cx, "list-toggle");
    until(cx, "the list to come back", |cx| {
        bounds(cx, "list-left").is_some()
    });
    let _ = std::fs::remove_dir_all(dir);
}
