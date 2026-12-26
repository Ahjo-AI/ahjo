//! An area its node closed sends no frame: the page says why it is closed,
//! not that it is reading (ahjo-sbb7).
#![cfg(unix)]
use ahjo_testkit::app::{Started, click, serve, until};
use ahjo_testkit::{fresh_dir, node::Node, sessions};
use gpui::TestAppContext;

#[gpui::test]
fn a_closed_area_is_said_instead_of_reading(cx: &mut TestAppContext) {
    let running = serve(|| async {
        let dir = fresh_dir("ahjo-harness-closed");
        std::fs::write(dir.join("agents"), "").unwrap();
        let node = Node::start_in(dir, &[sessions::LISTING, ahjo_harness::LISTING], "")
            .await
            .unwrap();
        Started::new(node, ())
    });
    let settings = fresh_dir("ahjo-harness-closed-settings").join("app.json");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_harness_app::build],
            Some(url),
            Some(settings),
            window,
            cx,
        )
    });
    until(cx, "the page's views", |cx| {
        cx.debug_bounds("harness-sub-skills").is_some()
    });
    click(cx, "harness-sub-skills");
    until(cx, "why the area is closed", |cx| {
        cx.debug_bounds("agents-frame-error").is_some()
    });
}
