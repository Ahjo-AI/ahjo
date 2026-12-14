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
