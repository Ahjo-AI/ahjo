//! A grilling ask on a later round, against a desk of the test's own: where
//! the conversation starts, and that it follows what he writes.

mod support;

use ahjo_app_desk::app::DeskApp;
use support::*;

/// Turns the wheel over the conversation until it is at its end.
fn to_the_end(app: &gpui::Entity<DeskApp>, cx: &mut gpui::VisualTestContext) -> gpui::ScrollHandle {
    let turns = app.read_with(cx, |a, _| a.turns.clone());
    let at = centre(cx, "turns");
    wheel(cx, at, 400.);
    assert_eq!(
        turns.offset().y,
        -turns.max_offset().y,
        "the conversation is at its end"
    );
    turns
}

/// Some of his words, less than a line of the column.
const WORDS: &str = "the box must stay where he can see what he writes ";

/// Pastes `words` where he is writing.
fn paste(cx: &mut gpui::VisualTestContext, words: &str) {
    cx.write_to_clipboard(gpui::ClipboardItem::new_string(words.into()));
    cx.simulate_keystrokes("ctrl-v");
}

/// An ask on its fourth round opens at that round, not at the first: the
/// earlier rounds stand above it, out of sight.
#[gpui::test]
fn a_later_round_opens_at_its_own_top(cx: &mut gpui::TestAppContext) {
    let desk = FakeDesk::start(vec![grill_ask("AH1", 4)]);
    let dir = scratch("later-round");
    let (app, cx) = open(&desk, &dir, cx);
    cx.run_until_parked();
    let turns = app.read_with(cx, |a, _| a.turns.clone());
    let round = turns.bounds_for_item(3).expect("the fourth round is drawn");
    assert!(
        round.top() > turns.bounds().bottom(),
        "three rounds fill more than the column: {round:?}"
    );
    // As far as the column scrolls: a round shorter than the column leaves
    // the end of the round before it in sight above.
    let to_top = (round.top() - turns.bounds().top()).min(turns.max_offset().y);
    assert_eq!(
        -turns.offset().y,
        to_top,
        "the round in front stands at the column's top"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// His words on the last question grow line by line at the column's foot:
/// the column follows, so the line he is writing stays in it.
#[gpui::test]
fn the_column_follows_his_words_on_the_last_question(cx: &mut gpui::TestAppContext) {
    let desk = FakeDesk::start(vec![grill_ask("AH1", 4)]);
    let dir = scratch("follow-words");
    let (app, cx) = open(&desk, &dir, cx);
    let turns = to_the_end(&app, cx);
    click(cx, "words-2");
    let tall = |cx: &mut gpui::VisualTestContext| {
        cx.run_until_parked();
        app.read_with(cx, |a, cx| a.words.read(cx).bounds())
            .expect("his words are drawn")
            .size
            .height
    };
    let in_the_column = |cx: &mut gpui::VisualTestContext| {
        let last = app
            .read_with(cx, |a, cx| a.words.read(cx).caret())
            .expect("a caret");
        assert!(
            last.top() >= turns.bounds().top() && last.bottom() <= turns.bounds().bottom(),
            "the line he is writing is in the column: {last:?} in {:?}",
            turns.bounds()
        );
    };
    let one_line = tall(cx);
    // Every letter draws the whole Desk: most of his words are pasted, and
    // enough of them typed to run onto lines of their own.
    paste(cx, &WORDS.repeat(9));
    let pasted = tall(cx);
    in_the_column(cx);
    for _ in 0..3 {
        cx.simulate_input(WORDS);
        in_the_column(cx);
    }
    assert!(
        tall(cx) >= pasted + one_line,
        "what he typed ran onto a line more"
    );
    assert!(tall(cx) > one_line * 3., "his words ran onto more lines");
    let _ = std::fs::remove_dir_all(dir);
}

/// His words run past the column's foot and he scrolls up to read the
/// question: moving the caret with the arrow keys brings the column back
/// to it, as typing does, without his writing anything.
#[gpui::test]
fn the_column_follows_the_caret_moved_by_the_keys(cx: &mut gpui::TestAppContext) {
    let desk = FakeDesk::start(vec![grill_ask("AH1", 4)]);
    let dir = scratch("follow-keys");
    let (app, cx) = open(&desk, &dir, cx);
    let turns = to_the_end(&app, cx);
    let at = centre(cx, "turns");
    click(cx, "words-2");
    paste(cx, &WORDS.repeat(12));
    cx.run_until_parked();
    // Up the column until the line he is on is below its foot.
    let caret = |cx: &mut gpui::VisualTestContext| {
        cx.run_until_parked();
        app.read_with(cx, |a, cx| a.words.read(cx).caret())
            .expect("a caret")
    };
    for _ in 0..400 {
        if caret(cx).top() > turns.bounds().bottom() {
            break;
        }
        wheel(cx, at, -1.);
    }
    assert!(
        caret(cx).top() > turns.bounds().bottom(),
        "the caret is out of sight below"
    );
    cx.simulate_keystrokes("up");
    let now = caret(cx);
    assert!(
        now.top() >= turns.bounds().top() && now.bottom() <= turns.bounds().bottom(),
        "the line the caret moved to is in the column: {now:?} in {:?}",
        turns.bounds()
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// However many pins he sets, his marks in the answer scroll in their own
/// place and every way to answer stays on the window, at a desktop's size
/// and a phone's (ahjo-ised: 39 pins on AH100 left only "Answered
/// elsewhere" in reach).
#[gpui::test]
fn many_pins_leave_every_way_to_answer_in_reach(cx: &mut gpui::TestAppContext) {
    let mut ask = grill_ask("AH1", 1);
    ask["media"] = serde_json::json!([{"id": "m1", "path": "slate.png", "caption": ""}]);
    ask["marks"] = (1..=39)
        .map(|n| {
            serde_json::json!({"id": format!("d{n}"), "kind": "pin", "media": "m1",
                "points": [[0.5, 0.5]], "text": format!("Name {n}, who they are to her")})
        })
        .collect();
    let desk = FakeDesk::start(vec![ask]);
    let dir = scratch("many-pins");
    let (_app, cx) = open(&desk, &dir, cx);
    for (wide, tall) in [(1440., 900.), (390., 844.)] {
        cx.simulate_resize(gpui::size(gpui::px(wide), gpui::px(tall)));
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("answer-mark-d1").is_some(),
            "the marks are listed in the answer at {wide}×{tall}"
        );
        for button in ["send", "rest"] {
            let b = cx
                .debug_bounds(button)
                .unwrap_or_else(|| panic!("{button} is drawn at {wide}×{tall}"));
            assert!(
                b.top() >= gpui::px(0.) && b.bottom() <= gpui::px(tall),
                "{button} is on the window at {wide}×{tall}: {b:?}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// A letter that fits on its line asks for the Desk to be drawn once: at the
/// column's end, where there is no more room to follow into, the column asked
/// a second time after every letter, to stand where it stood (ahjo-i8y1).
#[gpui::test]
fn a_letter_at_the_columns_end_asks_for_one_drawing(cx: &mut gpui::TestAppContext) {
    let desk = FakeDesk::start(vec![grill_ask("AH1", 4)]);
    let dir = scratch("drawn-once");
    let (app, cx) = open(&desk, &dir, cx);
    let turns = to_the_end(&app, cx);
    click(cx, "words-2");
    cx.simulate_input("the ");
    assert_eq!(turns.offset().y, -turns.max_offset().y, "at its end");
    let asked = std::rc::Rc::new(std::cell::Cell::new(0));
    let count = asked.clone();
    cx.update(|_, cx| {
        cx.observe(&app, move |_, _| count.set(count.get() + 1))
            .detach()
    });
    cx.simulate_input("box must stay");
    // Not exactly 13: what the opening still reads from the desk may answer
    // now, and asks for a drawing of its own.
    assert!(
        asked.get() < 2 * 13,
        "13 letters asked for {} drawings",
        asked.get()
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// AH100 as it stood when the Desk fell over opening it (ahjo-ised), its
/// words made up: round 3 asks two questions with options and fourteen
/// with a picture to pin and a recommendation but no options; round 2,
/// in its history, asked twenty questions over 24 pictures and holds 39
/// pins.
fn ah100() -> serde_json::Value {
    use serde_json::json;
    let picture = |n: usize| json!({"id": format!("m{n}"), "path": "slate.png", "caption": format!("Photo {n}")});
    let choice = |q: usize| {
        json!({"id": format!("q{q}"), "title": format!("Choice {q}?"), "question": "How should the names read?",
               "recommend": "Name and relationship: it helps her place a face.",
               "media": [], "options": [
                   {"name": "Name and relationship", "why": "It reminds her who they are.", "media": []},
                   {"name": "Name only", "why": "Shorter.", "media": []}]})
    };
    let to_pin = |q: usize, recommend: &str| {
        json!({"id": format!("q{q}"), "title": format!("Photo {q}: who is here?"),
               "question": "Pin each face you know and write the name on the pin.",
               "recommend": recommend, "media": [picture(q)], "options": []})
    };
    let mut ask = grill_ask("AH100", 3);
    ask["questions"] = (1..=16)
        .map(|q| {
            if q <= 2 {
                choice(q)
            } else {
                to_pin(
                    q,
                    "Pin every face you can name and leave the others unpinned.",
                )
            }
        })
        .collect();
    let mut two = ask["history"][1].clone();
    two["questions"] = (1..=20)
        .map(|q| if q == 1 { choice(q) } else { to_pin(q, "") })
        .collect();
    two["media"] = (1..=24).map(picture).collect();
    two["marks"] = (1..=39)
        .map(|n| {
            json!({"id": format!("d{n}"), "kind": "pin", "media": format!("m{}", n % 24 + 1),
                        "points": [[0.2, 0.4]], "text": format!("Name {n}, who they are to her")})
        })
        .collect();
    two["answer"] = json!({"verdict": "elsewhere", "options": [], "comment": "", "at": "2026-12-10T12:30:00+00:00"});
    ask["history"][1] = two;
    ask
}

/// AH100's round 3 opens, the pointer moves over the whole conversation
/// and down it, and the Desk stays up: a question with a picture to pin
/// shows the agent's recommendation, which it once built and dropped
/// undrawn, and the next mouse move panicked reading where it was.
#[gpui::test]
fn ah100s_shape_opens_and_takes_the_pointer(cx: &mut gpui::TestAppContext) {
    use gpui::{Modifiers, point, px};
    let desk = FakeDesk::start(vec![ah100()]);
    let dir = scratch("ah100");
    let (app, cx) = open(&desk, &dir, cx);
    cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    cx.run_until_parked();
    let turns = app.read_with(cx, |a, _| a.turns.clone());
    let column = turns.bounds();
    for step in 0..40 {
        for y in (0..9).map(|k| column.top() + column.size.height * (k as f32 / 9.)) {
            let at = point(column.left() + column.size.width / 2., y);
            cx.simulate_mouse_move(at, None, Modifiers::none());
        }
        if step % 4 == 3 {
            wheel(cx, column.center(), 6.);
        }
    }
    cx.run_until_parked();
    let shown = app.read_with(cx, |a, _| {
        a.prose
            .borrow()
            .where_is("Pin every face you can name")
            .is_some()
    });
    assert!(shown, "a picture question's recommendation is drawn");
    let _ = std::fs::remove_dir_all(dir);
}

/// A picture, by its file's name.
fn picture(id: &str) -> serde_json::Value {
    serde_json::json!({"id": id, "path": format!("{id}.png"), "caption": ""})
}

/// The media in front, and all there are to look at, by their ids.
fn looked_at(app: &gpui::Entity<DeskApp>, cx: &gpui::VisualTestContext) -> (String, Vec<String>) {
    app.read_with(cx, |a, _| {
        (
            a.shown_item().expect("something in front").media.id,
            a.items().into_iter().map(|item| item.media.id).collect(),
        )
    })
}

/// What a grilling ask shows for all its questions is in front of him, with
/// its thumbnails, whichever question he is on (ahjo-lz4b: AH144's page and
/// clips never came up), and stays in front as he goes from one to the next.
#[gpui::test]
fn what_a_grill_shows_for_all_its_questions_stays_in_sight(cx: &mut gpui::TestAppContext) {
    let mut ask = grill_ask("AH1", 2);
    ask["media"] = serde_json::json!([picture("m1"), picture("m2")]);
    let desk = FakeDesk::start(vec![ask]);
    let dir = scratch("shared-media");
    let (app, cx) = open(&desk, &dir, cx);
    cx.run_until_parked();
    let all = vec!["m1".to_string(), "m2".to_string()];
    assert_eq!(looked_at(&app, cx), ("m1".to_string(), all.clone()));
    let strip = app.read_with(cx, |a, _| a.film_scroll.clone());
    assert!(
        strip.bounds_for_item(1).is_some(),
        "both thumbnails are drawn"
    );
    assert!(cx.debug_bounds("stage").is_some());
    app.update(cx, |a, cx| a.show_item(1, cx));
    for question in 0..3 {
        app.update(cx, |a, cx| a.goto_question(Some(question), cx));
        cx.run_until_parked();
        assert_eq!(
            looked_at(&app, cx),
            ("m2".to_string(), all.clone()),
            "on question {question}"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// A question with pictures of its own brings them to the front when he goes
/// to it; what the whole ask shows stands before them.
#[gpui::test]
fn a_question_brings_its_own_pictures_to_the_front(cx: &mut gpui::TestAppContext) {
    let mut ask = grill_ask("AH1", 1);
    ask["media"] = serde_json::json!([picture("m1")]);
    ask["questions"][1]["media"] = serde_json::json!([picture("q2m")]);
    ask["questions"][1]["options"][0]["media"] = serde_json::json!([picture("few")]);
    let desk = FakeDesk::start(vec![ask]);
    let dir = scratch("question-media");
    let (app, cx) = open(&desk, &dir, cx);
    cx.run_until_parked();
    app.update(cx, |a, cx| a.goto_question(Some(1), cx));
    cx.run_until_parked();
    let its_own = ["m1", "q2m", "few"].map(String::from).to_vec();
    assert_eq!(looked_at(&app, cx), ("q2m".to_string(), its_own));
    // The next has none: what the whole ask shows is in front again.
    app.update(cx, |a, cx| a.goto_question(Some(2), cx));
    cx.run_until_parked();
    assert_eq!(
        looked_at(&app, cx),
        ("m1".to_string(), vec!["m1".to_string()])
    );
    let _ = std::fs::remove_dir_all(dir);
}
