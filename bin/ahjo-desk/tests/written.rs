//! A Markdown or text file attached to an ask is read in the app, against
//! a desk of the test's own.

mod support;

use serde_json::json;
use support::*;

fn attached() -> FakeDesk {
    let mut ask = picture_ask("AH1");
    ask["media"] = json!([
        {"id": "m1", "path": "CONTRIBUTING.md", "caption": ""},
        {"id": "m2", "path": "notes.txt", "caption": ""},
    ]);
    let desk = FakeDesk::start(vec![ask]);
    let long: String = (1..=200).map(|n| format!("Paragraph {n}.\n\n")).collect();
    let files = [
        ("m1", format!("# How to help\n\n{long}")),
        ("m2", "plain words\n".to_string()),
    ];
    desk.state.lock().unwrap().files = files
        .into_iter()
        .map(|(id, words)| (id.to_string(), words.into_bytes()))
        .collect();
    desk
}

/// The file's words come onto the sheet, scroll to their end and copy;
/// the next file starts at its top with nothing selected.
#[gpui::test]
fn an_attached_text_is_read_on_the_sheet(cx: &mut gpui::TestAppContext) {
    let desk = attached();
    let dir = scratch("written");
    let (app, cx) = open(&desk, &dir, cx);
    until(cx, "the Markdown file on the sheet", |cx| {
        cx.run_until_parked();
        cx.debug_bounds("written").is_some()
    });
    let at = centre(cx, "written-room");
    let scroll = app.read_with(cx, |a, _| a.written_scroll.clone());
    assert!(
        scroll.max_offset().y > gpui::px(1000.),
        "the file runs well past the room: {:?}",
        scroll.max_offset()
    );
    for _ in 0..400 {
        wheel(cx, at, 10.);
        if scroll.offset().y <= -scroll.max_offset().y {
            break;
        }
    }
    assert_eq!(scroll.offset().y, -scroll.max_offset().y);
    let (word, _) = app
        .read_with(cx, |a, _| a.written.borrow().where_is("Paragraph 200"))
        .expect("the last line is drawn");
    let ui = cx.update(|window, _| window.ui_scale());
    let word = word.map(|v| v * ui) + gpui::point(gpui::px(4.), gpui::px(4.));
    for clicks in 1..=3 {
        cx.simulate_event(gpui::MouseDownEvent {
            position: word,
            button: gpui::MouseButton::Left,
            click_count: clicks,
            ..Default::default()
        });
        cx.simulate_mouse_up(word, gpui::MouseButton::Left, Default::default());
    }
    cx.simulate_keystrokes("ctrl-c");
    let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()));
    assert_eq!(copied.as_deref(), Some("Paragraph 200."));

    app.update(cx, |a, cx| a.show_item(1, cx));
    until(cx, "the text file on the sheet", |cx| {
        cx.run_until_parked();
        app.read_with(cx, |a, _| {
            a.written.borrow().where_is("plain words").is_some()
        })
    });
    assert_eq!(scroll.offset().y, gpui::px(0.));
    assert_eq!(app.read_with(cx, |a, _| a.written.borrow().copied()), None);
    let _ = std::fs::remove_dir_all(dir);
}

/// It takes no marks: N, which notes a picture as a whole, writes in the
/// answer instead.
#[gpui::test]
fn an_attached_text_takes_no_marks(cx: &mut gpui::TestAppContext) {
    let desk = attached();
    let dir = scratch("written-marks");
    let (app, cx) = open(&desk, &dir, cx);
    app.update(cx, |a, cx| a.note(cx));
    cx.run_until_parked();
    assert!(app.read_with(cx, |a, _| a.marks().is_empty()));
    let _ = std::fs::remove_dir_all(dir);
}
