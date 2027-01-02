//! The answer's room (ahjo-vqv7): his words and marks grow only to a share
//! of the window, and its top edge drags them shorter, so the question
//! above keeps the room he needs to read it; a double click puts it back.

mod support;

use gpui::{Modifiers, MouseButton, TestAppContext, point, px};
use support::*;

#[gpui::test]
fn the_answers_top_edge_drags_it_shorter_and_a_double_click_puts_it_back(cx: &mut TestAppContext) {
    let dir = scratch("answer-room");
    let desk = FakeDesk::start(vec![picture_ask("R1")]);
    let (app, cx) = open(&desk, &dir, cx);
    // He writes until his words stand as tall as they may.
    for n in 0..30 {
        cx.simulate_input(&format!("Line {n} of what he thinks"));
        cx.simulate_keystrokes("enter");
    }
    cx.run_until_parked();
    let top = |cx: &mut gpui::VisualTestContext| centre(cx, "grip-answer").y;
    let tall = top(cx);
    // His words scroll within their room: the answer's top stays below
    // the window's middle.
    let window_h = cx.update(|w, _| w.viewport_size().height * w.ui_scale());
    assert!(
        tall > window_h * 0.4,
        "the answer took {tall:?} of {window_h:?}"
    );

    // Dragged down, it stands shorter, and stays so.
    let from = centre(cx, "grip-answer");
    let to = from + point(px(0.), px(120.));
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    let short = top(cx);
    assert!(
        short > tall + px(60.),
        "the answer's top moved from {tall:?} to {short:?}"
    );
    assert!(app.read_with(cx, |a, _| a.config.answer_h.is_some()));
    // And back up, it shows more of them again.
    drag(cx, "grip-answer", point(px(0.), px(-60.)));
    assert!(top(cx) < short - px(30.), "{:?} from {short:?}", top(cx));

    // A double click on its edge puts it back at its share of the window.
    let at = centre(cx, "grip-answer");
    cx.simulate_event(gpui::MouseDownEvent {
        button: MouseButton::Left,
        position: at,
        modifiers: Modifiers::none(),
        click_count: 2,
        first_mouse: false,
    });
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert!(app.read_with(cx, |a, _| a.config.answer_h.is_none()));
    assert!((top(cx) - tall).abs() < px(2.), "back where it stood");
    let _ = std::fs::remove_dir_all(dir);
}

/// Drags the edge `name` by `by`, the pointer over it first.
fn drag(cx: &mut gpui::VisualTestContext, name: &'static str, by: gpui::Point<gpui::Pixels>) {
    cx.run_until_parked();
    let (left, none) = (MouseButton::Left, Modifiers::none());
    let from = centre(cx, name);
    cx.simulate_mouse_move(from, None, none);
    cx.simulate_mouse_down(from, left, none);
    cx.simulate_mouse_move(from + by, left, none);
    cx.simulate_mouse_up(from + by, left, none);
    cx.run_until_parked();
}

/// Sizes the Desk saved before are those it opens with, and a press on an
/// edge in a window too small for them leaves them as he chose
/// (ahjo-s8on4.1).
#[gpui::test]
fn sizes_saved_before_outlive_a_press_in_a_small_window(cx: &mut TestAppContext) {
    let dir = scratch("sizes-before");
    let saved = r#"{"list_w":520.0,"talk_w":700.0,"answer_h":400.0,"stored_h":300.0}"#;
    std::fs::write(dir.join("desk.json"), saved).expect("written");
    let desk = FakeDesk::start(vec![picture_ask("R1")]);
    let (app, cx) = open(&desk, &dir, cx);
    let sizes = |cx: &mut gpui::VisualTestContext| {
        app.read_with(cx, |a, _| {
            [
                a.config.list_w,
                a.config.talk_w,
                a.config.answer_h,
                a.config.stored_h,
            ]
        })
    };
    let chosen = [520., 700., 400., 300.].map(Some);
    assert_eq!(sizes(cx), chosen);
    cx.simulate_resize(gpui::size(px(1900.), px(1100.)));
    let list_w = |cx: &mut gpui::VisualTestContext| {
        cx.run_until_parked();
        f32::from(cx.debug_bounds("list-left").unwrap().size.width)
    };
    assert!((list_w(cx) - 520.).abs() < 2., "{}", list_w(cx));

    let (least, tall) = ahjo_app_desk::tokens::WINDOW_MIN;
    cx.simulate_resize(gpui::size(px(least), px(tall)));
    assert!(list_w(cx) < 400., "{}", list_w(cx));
    for name in ["list-grip", "grip-talk", "grip-answer"] {
        let at = centre(cx, name);
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        assert_eq!(sizes(cx), chosen, "a press on {name}");
    }

    // Nor does a drag of the answer that shows nothing more: with nothing
    // written, and with more than the window has room for.
    let up = point(px(0.), px(-40.));
    drag(cx, "grip-answer", up);
    assert_eq!(sizes(cx), chosen, "empty in a small window");
    cx.simulate_resize(gpui::size(px(1900.), px(1100.)));
    drag(cx, "grip-answer", up);
    assert_eq!(sizes(cx), chosen, "empty in a large one");
    for n in 0..20 {
        cx.simulate_input(&format!("Line {n}"));
        cx.simulate_keystrokes("enter");
    }
    drag(cx, "grip-answer", up);
    assert_eq!(sizes(cx), chosen, "at the most lines it shows");
    cx.simulate_resize(gpui::size(px(1000.), px(520.)));
    drag(cx, "grip-answer", up);
    assert_eq!(sizes(cx), chosen, "at the most of a low window");
    let _ = std::fs::remove_dir_all(dir);
}
