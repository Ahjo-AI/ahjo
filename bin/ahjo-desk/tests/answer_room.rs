//! The answer's room (ahjo-vqv7): his words and marks grow only to a share
//! of the window, and its top edge drags them shorter, so the question
//! above keeps the room he needs to read it; a double click puts it back.

mod support;

use ahjo_app_desk::app::DeskApp;
use ahjo_app_desk::model::{Mark, Stamp};
use gpui::{Entity, VisualTestContext};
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
    let taller = [520., 700., 440., 300.].map(Some);
    assert_eq!(sizes(cx), taller, "with more to show");
    cx.simulate_resize(gpui::size(px(1000.), px(520.)));
    drag(cx, "grip-answer", up);
    assert_eq!(sizes(cx), taller, "at the most of a low window");
    let _ = std::fs::remove_dir_all(dir);
}

/// Puts `count` marks in the answer.
fn mark(app: &Entity<DeskApp>, cx: &mut VisualTestContext, count: usize) {
    let one = |n: usize| Mark {
        id: format!("k{n}"),
        kind: "stamp".into(),
        media: Some("m1".into()),
        points: vec![[0.5, 0.25]],
        stamp: Some(Stamp::Keep),
        text: format!("Mark {n}"),
        ..Default::default()
    };
    app.update(cx, |a, cx| {
        a.edit_marks(|marks| *marks = (0..count).map(one).collect());
        cx.notify();
    });
    cx.run_until_parked();
}

/// How tall his marks, his words and both with what is around them stand.
fn shown(app: &Entity<DeskApp>, cx: &mut VisualTestContext) -> [f32; 3] {
    cx.run_until_parked();
    let marks = cx.debug_bounds("answer-marks");
    let words = app.read_with(cx, |a, cx| a.words.read(cx).bounds().expect("drawn"));
    let whole = app.read_with(cx, |a, _| a.answer_seen.get());
    [
        marks.map_or(0., |at| at.size.height.into()),
        words.size.height.into(),
        whole,
    ]
}

/// Whatever the answer holds, its edge goes with the pointer: up until all of
/// it is in sight, never showing less of either, and down to its least
/// (ahjo-2orhi).
#[gpui::test]
fn the_answers_edge_follows_the_pointer_whatever_it_holds(cx: &mut TestAppContext) {
    let dir = scratch("answer-edge");
    let desk = FakeDesk::start(vec![picture_ask("R1")]);
    let (app, cx) = open(&desk, &dir, cx);
    cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    for (marks, lines) in [(8, 0), (30, 0), (0, 30), (30, 30), (2, 30), (30, 2)] {
        let has = format!("{marks} marks, {lines} lines");
        let words = vec!["A line of his"; lines].join("\n");
        app.update(cx, |a, cx| {
            a.config.answer_h = None;
            a.words.update(cx, |f, cx| f.set(&words, true, cx));
        });
        mark(&app, cx, marks);
        // From its first size too.
        let first = shown(&app, cx);
        drag(cx, "grip-answer", point(px(0.), px(-60.)));
        let after = shown(&app, cx);
        let is_less = (0..3).any(|i| after[i] < first[i] - 0.5);
        assert!(!is_less, "{has}: {after:?} from {first:?}");
        app.update(cx, |a, cx| {
            a.config.answer_h = Some(180.);
            cx.notify();
        });
        let mut before = shown(&app, cx);
        assert!((before[2] - 180.).abs() < 1., "{has}: {before:?}");
        for _ in 0..4 {
            drag(cx, "grip-answer", point(px(0.), px(-25.)));
            let after = shown(&app, cx);
            let whole = after[2] - before[2];
            let is_all = app.read_with(cx, |a, _| a.config.answer_h) == Some(after[2]);
            assert!(is_all, "{has}: kept as drawn");
            // Eight are soon all in sight, and the edge stops there.
            let is_at_end = marks == 8 && (0. ..25.).contains(&whole);
            assert!((whole - 25.).abs() < 1. || is_at_end, "{has}: {whole}");
            let is_less = (0..2).any(|i| after[i] < before[i] - 0.5);
            assert!(!is_less, "{has}: {after:?} from {before:?}");
            before = after;
        }
        drag(cx, "grip-answer", point(px(0.), px(60.)));
        let after = shown(&app, cx);
        assert!((before[2] - after[2] - 60.).abs() < 1., "{has}: {after:?}");
        drag(cx, "grip-answer", point(px(0.), px(600.)));
        let least = shown(&app, cx);
        assert!(
            least[0] >= if marks > 2 { 71. } else { 0. },
            "{has}: {least:?}"
        );
        assert!(
            least[1] >= if lines > 2 { 62. } else { 20. },
            "{has}: {least:?}"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// The part that needs little leaves its room to the other, as soon as a mark
/// or a line comes.
#[gpui::test]
fn marks_and_words_take_what_the_other_leaves(cx: &mut TestAppContext) {
    let dir = scratch("answer-shares");
    let desk = FakeDesk::start(vec![picture_ask("R1")]);
    let (app, cx) = open(&desk, &dir, cx);
    cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    app.update(cx, |a, _| a.config.answer_h = Some(300.));
    mark(&app, cx, 30);
    let [marks, one, whole] = shown(&app, cx);
    assert!(
        (whole - 300.).abs() < 1. && marks > 250.,
        "{marks} of {whole}"
    );
    for _ in 0..30 {
        cx.simulate_keystrokes("shift-enter");
    }
    let [marks, words, whole] = shown(&app, cx);
    assert!((whole - 300.).abs() < 1., "{whole}");
    assert!(words > one * 5. && marks > 100., "{marks} and {words}");
    mark(&app, cx, 1);
    let [marks, words, whole] = shown(&app, cx);
    assert!((whole - 300.).abs() < 1., "{whole}");
    assert!(marks < 60. && words > 220., "{marks} and {words}");
    let _ = std::fs::remove_dir_all(dir);
}

/// On a question, what opens the round's own words is whole under his marks.
#[gpui::test]
fn many_marks_leave_the_rounds_words_whole(cx: &mut TestAppContext) {
    let dir = scratch("answer-round");
    let desk = FakeDesk::start(vec![grill_ask("R1", 1)]);
    let (app, cx) = open(&desk, &dir, cx);
    app.update(cx, |a, cx| a.goto_question(Some(0), cx));
    cx.run_until_parked();
    let tall = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.debug_bounds("round-words").unwrap().size.height
    };
    let whole = tall(cx);
    mark(&app, cx, 30);
    assert_eq!(tall(cx), whole);
    drag(cx, "grip-answer", point(px(0.), px(600.)));
    assert_eq!(tall(cx), whole);
    let _ = std::fs::remove_dir_all(dir);
}

/// An edge that can go neither way still keeps a press from the keyboard.
#[gpui::test]
fn a_press_on_an_empty_answers_edge_leaves_him_writing(cx: &mut TestAppContext) {
    let dir = scratch("answer-empty");
    let desk = FakeDesk::start(vec![picture_ask("R1")]);
    let (app, cx) = open(&desk, &dir, cx);
    cx.run_until_parked();
    drag(cx, "grip-answer", point(px(0.), px(-60.)));
    cx.simulate_input("Oak");
    app.read_with(cx, |a, cx| {
        assert_eq!(a.words.read(cx).text, "Oak");
        assert_eq!(a.config.answer_h, None);
    });
    let _ = std::fs::remove_dir_all(dir);
}

/// Until he drags it, the answer shows twelve lines of his words at most.
#[gpui::test]
fn his_words_grow_to_twelve_lines_until_he_drags(cx: &mut TestAppContext) {
    let dir = scratch("answer-twelve");
    let desk = FakeDesk::start(vec![picture_ask("R1")]);
    let (app, cx) = open(&desk, &dir, cx);
    cx.simulate_resize(gpui::size(px(1900.), px(1400.)));
    let one = shown(&app, cx)[1];
    for _ in 0..30 {
        cx.simulate_keystrokes("shift-enter");
    }
    let [_, words, whole] = shown(&app, cx);
    assert!((words - one * 12.).abs() < 1., "{words} of {one}");
    drag(cx, "grip-answer", point(px(0.), px(-80.)));
    let after = shown(&app, cx)[2];
    assert!((after - whole - 80.).abs() < 1., "{after} from {whole}");

    // With more marks than fit as well, neither loses by a drag up.
    app.update(cx, |a, _| a.config.answer_h = None);
    mark(&app, cx, 60);
    let before = shown(&app, cx);
    drag(cx, "grip-answer", point(px(0.), px(-20.)));
    let after = shown(&app, cx);
    assert!(
        (after[2] - before[2] - 20.).abs() < 1.,
        "{after:?} from {before:?}"
    );
    assert!(
        (0..2).all(|i| after[i] >= before[i] - 0.5),
        "{after:?} from {before:?}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// However tall he drags the answer, and in the smallest window, the ask above
/// it can be read.
#[gpui::test]
fn the_tallest_answer_leaves_room_for_the_ask(cx: &mut TestAppContext) {
    let dir = scratch("answer-ask");
    let desk = FakeDesk::start(vec![picture_ask("R1")]);
    let (app, cx) = open(&desk, &dir, cx);
    let (wide, tall) = ahjo_app_desk::tokens::WINDOW_MIN;
    cx.simulate_resize(gpui::size(px(wide), px(tall)));
    app.update(cx, |a, cx| {
        a.config.answer_h = Some(900.);
        let words = vec!["A line of his"; 30].join("\n");
        a.words.update(cx, |f, cx| f.set(&words, true, cx));
    });
    mark(&app, cx, 30);
    let ask = |cx: &mut VisualTestContext| {
        shown(&app, cx);
        let (top, edge) = (cx.debug_bounds("turns"), cx.debug_bounds("grip-answer"));
        f32::from(edge.expect("drawn").top() - top.expect("drawn").top())
    };
    let least = ahjo_app_desk::tokens::ASK_MIN_H;
    assert!(ask(cx) >= least, "{}", ask(cx));
    drag(cx, "grip-answer", point(px(0.), px(60.)));
    drag(cx, "grip-answer", point(px(0.), px(-300.)));
    assert!(ask(cx) >= least, "{}", ask(cx));
    let _ = std::fs::remove_dir_all(dir);
}

/// On a question the round's own words show three lines at most, however they
/// are broken, and the ways to answer stand under them.
#[gpui::test]
fn the_rounds_words_show_three_lines_on_a_question(cx: &mut TestAppContext) {
    let dir = scratch("answer-round-lines");
    let desk = FakeDesk::start(vec![grill_ask("R1", 1)]);
    let (app, cx) = open(&desk, &dir, cx);
    let long = "He thinks at length of it all ".repeat(40);
    for words in [vec!["A line"; 40].join("\n"), long] {
        app.update(cx, |a, cx| a.goto_question(None, cx));
        cx.run_until_parked();
        app.update(cx, |a, cx| {
            a.words.update(cx, |f, cx| f.set(&words, true, cx));
            a.draft_mut().unwrap().words = words.clone();
            a.goto_question(Some(0), cx);
        });
        cx.run_until_parked();
        let round = cx.debug_bounds("round-words").unwrap();
        let send = cx.debug_bounds("send").unwrap();
        assert!(round.size.height < px(80.), "{round:?}");
        assert!(round.bottom() <= send.top(), "{round:?} over {send:?}");
        app.update(cx, |a, _| a.draft_mut().unwrap().words.clear());
    }
    let _ = std::fs::remove_dir_all(dir);
}
