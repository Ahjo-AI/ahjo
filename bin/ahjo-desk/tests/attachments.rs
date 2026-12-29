//! A drop on the work, not just on the answer field, belongs to that round.
mod support;
use support::*;

#[gpui::test]
fn a_file_dropped_on_the_stage_goes_with_the_answer(cx: &mut gpui::TestAppContext) {
    let dir = scratch("file-drop");
    let desk = FakeDesk::start(vec![picture_ask("AH7"), picture_ask("AH8")]);
    let (app, cx) = open(&desk, &dir, cx);
    app.update(cx, |a, cx| a.open(Some((0, "AH7".into())), cx));
    let path = dir.join("notes.txt");
    std::fs::write(&path, b"123").unwrap();
    let position = centre(cx, "stage");
    cx.simulate_event(gpui::FileDropEvent::Entered {
        position,
        paths: gpui::ExternalPaths(std::iter::once(path).collect()),
    });
    cx.simulate_event(gpui::FileDropEvent::Submit { position });
    app.update(cx, |a, cx| a.open(Some((0, "AH8".into())), cx));
    until(cx, "the upload", |cx| {
        app.read_with(cx, |a, _| {
            a.drafts.values().any(|d| !d.attachments.is_empty())
        })
    });
    assert!(app.read_with(cx, |a, _| a.draft().attachments.is_empty()));
    let file = sent_file("notes.txt", b"123");
    app.update(cx, |a, cx| {
        a.open(Some((0, "AH7".into())), cx);
        assert_eq!(a.draft().file_names[&file], "notes.txt");
        a.send(ahjo_app_desk::answer::Verdict::Send, cx);
    });
    until(cx, "the answer", |_| desk.posts().len() == 2);
    let posts = desk.posts();
    assert_eq!(
        posts[0],
        ("attached notes.txt".into(), serde_json::json!("123"))
    );
    assert_eq!(posts[1].0, "ask_answer AH7");
    assert_eq!(posts[1].1["attachments"][0]["name"], "notes.txt");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn hover_files_cross_to_list_leave_escape_and_remove(cx: &mut gpui::TestAppContext) {
    let dir = scratch("hover-files");
    let desk = FakeDesk::start(vec![picture_ask("AH7")]);
    let (app, cx) = open(&desk, &dir, cx);
    app.update(cx, |a, cx| {
        a.open(Some((0, "AH7".into())), cx);
        a.draft_mut()
            .unwrap()
            .attachments
            .push("pasted-1.png".into());
        cx.notify();
    });
    let button = centre(cx, "answer-files");
    let away = centre(cx, "stage");
    let pause = |cx: &mut gpui::VisualTestContext| {
        cx.run_until_parked();
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(400));
        cx.run_until_parked();
    };
    cx.simulate_mouse_move(button, None, gpui::Modifiers::none());
    assert!(cx.debug_bounds("popup").is_none());
    pause(cx);
    click(cx, "answer-files");
    let file = centre(cx, "remove-pasted-1.png");
    cx.simulate_mouse_move(away, None, gpui::Modifiers::none());
    cx.simulate_mouse_move(file, None, gpui::Modifiers::none());
    pause(cx);
    assert!(cx.debug_bounds("popup").is_some());
    cx.simulate_mouse_move(away, None, gpui::Modifiers::none());
    pause(cx);
    assert!(cx.debug_bounds("popup").is_none());
    click(cx, "answer-files");
    assert!(cx.debug_bounds("popup").is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("popup").is_none());
    click(cx, "answer-files");
    click(cx, "open-pasted-1.png");
    assert!(
        cx.opened_url()
            .unwrap()
            .ends_with("/api/desk/attached/pasted-1.png?name=")
    );
    click(cx, "remove-pasted-1.png");
    assert!(cx.debug_bounds("answer-files").is_none());
    assert!(cx.debug_bounds("popup").is_none());
    std::fs::remove_dir_all(dir).unwrap();
}
