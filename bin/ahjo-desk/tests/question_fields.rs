//! The fields under a round's questions: each shows all his words, whether
//! he is in it or not (desk-ow4), and is as tall as he drags one (desk-6ml).

mod support;

use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px};
use support::*;

fn tall(cx: &mut VisualTestContext, field: &'static str) -> gpui::Pixels {
    cx.run_until_parked();
    cx.debug_bounds(field).unwrap().size.height
}

#[gpui::test]
fn a_field_he_leaves_stays_as_tall_as_it_was(cx: &mut TestAppContext) {
    let dir = scratch("question-fields");
    let desk = FakeDesk::start(vec![grill_ask("R1", 1)]);
    let (app, cx) = open(&desk, &dir, cx);
    app.update(cx, |a, cx| a.goto_question(Some(0), cx));
    cx.run_until_parked();
    let one = tall(cx, "words-0");
    for n in 0..30 {
        cx.simulate_input(&format!("Line {n} of what he thinks"));
        cx.simulate_keystrokes("shift-enter");
    }
    let written = tall(cx, "words-0");
    assert!(written > one * 15., "{written:?} shows them all");
    app.update(cx, |a, cx| a.goto_question(Some(1), cx));
    assert_eq!(tall(cx, "words-0"), written);
    let _ = std::fs::remove_dir_all(dir);
}

fn drag(cx: &mut VisualTestContext, grip: &'static str, down: f32) {
    let from = centre(cx, grip);
    let to = from + point(px(0.), px(down));
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
}

#[gpui::test]
fn the_foot_of_a_field_drags_it_taller_and_no_other(cx: &mut TestAppContext) {
    let dir = scratch("question-grip");
    let desk = FakeDesk::start(vec![grill_ask("R1", 1)]);
    let (app, cx) = open(&desk, &dir, cx);
    app.update(cx, |a, cx| a.goto_question(Some(0), cx));
    let before = tall(cx, "words-0");
    let other = tall(cx, "words-1");
    drag(cx, "grip-words-0", 80.);
    assert_eq!(tall(cx, "words-0"), before + px(80.));
    assert_eq!(tall(cx, "words-1"), other);
    let at = centre(cx, "grip-words-0");
    cx.simulate_event(gpui::MouseDownEvent {
        button: MouseButton::Left,
        position: at,
        modifiers: Modifiers::none(),
        click_count: 2,
        first_mouse: false,
    });
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    assert_eq!(tall(cx, "words-0"), before);
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn the_last_field_is_dragged_too(cx: &mut TestAppContext) {
    let dir = scratch("question-last");
    let desk = FakeDesk::start(vec![grill_ask("R1", 1)]);
    let (app, cx) = open(&desk, &dir, cx);
    app.update(cx, |a, cx| a.goto_question(Some(2), cx));
    let before = tall(cx, "words-2");
    let position = centre(cx, "words-2");
    cx.simulate_event(gpui::ScrollEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-5000.))),
        ..Default::default()
    });
    cx.run_until_parked();
    drag(cx, "grip-words-2", 40.);
    assert_eq!(tall(cx, "words-2"), before + px(40.));
    let _ = std::fs::remove_dir_all(dir);
}

/// A press under his words puts the caret after them, and what he typed
/// can still be undone.
#[gpui::test]
fn the_room_under_his_words_is_the_fields(cx: &mut TestAppContext) {
    let dir = scratch("question-room");
    let desk = FakeDesk::start(vec![grill_ask("R1", 1)]);
    let (app, cx) = open(&desk, &dir, cx);
    app.update(cx, |a, cx| a.goto_question(Some(0), cx));
    cx.run_until_parked();
    cx.simulate_input("Slowly");
    drag(cx, "grip-words-0", 80.);
    cx.run_until_parked();
    cx.simulate_keystrokes("home");
    let under = cx.debug_bounds("words-0").unwrap();
    let under = point(under.center().x, under.bottom() - px(12.));
    cx.simulate_click(under, Modifiers::none());
    cx.run_until_parked();
    cx.simulate_input("!");
    let words = |cx: &VisualTestContext| app.read_with(cx, |a, cx| a.words.read(cx).text.clone());
    assert_eq!(words(cx), "Slowly!");
    cx.simulate_keystrokes("ctrl-z ctrl-z");
    assert_eq!(words(cx), "");
    let _ = std::fs::remove_dir_all(dir);
}

/// A field's foot under the answer card, where its questions scroll out of
/// sight, catches nothing there.
#[gpui::test]
fn a_foot_out_of_sight_is_not_caught(cx: &mut TestAppContext) {
    let dir = scratch("question-hidden");
    let desk = FakeDesk::start(vec![grill_ask("R1", 1)]);
    let (app, cx) = open(&desk, &dir, cx);
    app.update(cx, |a, cx| a.goto_question(Some(0), cx));
    cx.run_until_parked();
    // His words push the next field's foot down past the reply's top edge.
    let edge = |cx: &mut VisualTestContext| centre(cx, "grip-answer").y;
    let foot = |cx: &mut VisualTestContext| centre(cx, "grip-words-1").y;
    for _ in 0..80 {
        if foot(cx) > edge(cx) + px(20.) {
            break;
        }
        cx.simulate_keystrokes("shift-enter");
        cx.run_until_parked();
    }
    assert!(foot(cx) > edge(cx) + px(20.), "it is under the reply");
    let before = tall(cx, "words-1");
    drag(cx, "grip-words-1", 60.);
    assert_eq!(tall(cx, "words-1"), before);
    let _ = std::fs::remove_dir_all(dir);
}
