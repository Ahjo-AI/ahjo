//! An area its node closed sends no frame: the page says why it is closed,
//! not that it is reading (ahjo-sbb7).
#![cfg(unix)]
use ahjo_testkit::app::{Started, serve, until};
use ahjo_testkit::{fresh_dir, node::Node, sessions};
use gpui::TestAppContext;

#[gpui::test]
fn a_closed_area_is_said_instead_of_reading(cx: &mut TestAppContext) {
    let running = serve(|| async {
        let dir = fresh_dir("ahjo-relays-closed");
        std::fs::write(dir.join("agents"), "").unwrap();
        let node = Node::start_in(
            dir,
            &[sessions::LISTING, ahjo_issue::LISTING, ahjo_relays::LISTING],
            "",
        )
        .await
        .unwrap();
        Started::new(node, ())
    });
    let settings = fresh_dir("ahjo-relays-closed-settings").join("app.json");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_relays_app::build],
            Some(url),
            Some(settings),
            window,
            cx,
        )
    });
    until(cx, "why the area is closed", |cx| {
        cx.debug_bounds("relays-error").is_some()
    });
    assert!(cx.debug_bounds("relays-list-reading").is_none());
}
