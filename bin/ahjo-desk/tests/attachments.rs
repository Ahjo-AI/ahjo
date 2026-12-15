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
    app.update(cx, |a, cx| {
        a.open(Some((0, "AH7".into())), cx);
        assert_eq!(a.draft().file_names["file-1"], "notes.txt");
        a.send(ahjo_app_desk::answer::Verdict::Send, cx);
    });
    until(cx, "the answer", |_| desk.posts().len() == 2);
    let posts = desk.posts();
    assert_eq!(
        posts[0],
        ("/api/asks/AH7/files".into(), serde_json::json!(123))
    );
    assert_eq!(posts[1].0, "/api/asks/AH7/answer");
    assert_eq!(posts[1].1["attachments"], serde_json::json!(["file-1"]));
    std::fs::remove_dir_all(dir).unwrap();
}
