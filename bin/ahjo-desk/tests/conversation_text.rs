//! The conversation's words are text he can take: a drag selects them, a
//! double press a word, Ctrl+C and the right-click menu copy them, and a
//! web address in them is a link. None of it chooses the card it is on.

mod support;

use ahjo_app_desk::app::DeskApp;
use ahjo_app_desk::menus::Target;
use ahjo_app_kit::popup::Spot;
use gpui::{
    Entity, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    VisualTestContext,
};
use serde_json::json;
use support::*;

/// Where `words` start and end in the conversation, in the platform's
/// pixels.
fn words_at(
    app: &Entity<DeskApp>,
    cx: &mut VisualTestContext,
    words: &str,
) -> (Point<Pixels>, Point<Pixels>) {
    cx.run_until_parked();
    let ui = cx.update(|window, _| window.ui_scale());
    let (a, b) = app
        .read_with(cx, |a, _| a.prose.borrow().where_is(words))
        .unwrap_or_else(|| panic!("{words:?} is drawn"));
    (a.map(|v| v * ui), b.map(|v| v * ui))
}

fn press(cx: &mut VisualTestContext, at: Point<Pixels>, clicks: usize) {
    cx.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position: at,
        modifiers: Modifiers::none(),
        click_count: clicks,
        first_mouse: false,
    });
}

fn release(cx: &mut VisualTestContext, at: Point<Pixels>, clicks: usize) {
    cx.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position: at,
        modifiers: Modifiers::none(),
        click_count: clicks,
    });
    cx.run_until_parked();
}

/// The left button pressed at `from`, moved to `to` and let go there.
fn drag(cx: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>) {
    press(cx, from, 1);
    let half = gpui::point((from.x + to.x) / 2., (from.y + to.y) / 2.);
    for at in [half, to] {
        cx.simulate_event(MouseMoveEvent {
            position: at,
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::none(),
        });
    }
    release(cx, to, 1);
}

fn picked(app: &Entity<DeskApp>, cx: &mut VisualTestContext) -> Option<usize> {
    app.read_with(cx, |a, _| a.draft().pick)
}

fn copied(app: &Entity<DeskApp>, cx: &mut VisualTestContext) -> Option<String> {
    app.read_with(cx, |a, _| a.prose.borrow().copied())
}

/// Words dragged over on an option's card are selected, not chosen, and
/// Ctrl+C copies them; a plain click on the same words still chooses it,
/// and a double press takes one word without choosing it again.
#[gpui::test]
fn words_selected_on_a_card_do_not_choose_it(cx: &mut gpui::TestAppContext) {
    let desk = FakeDesk::start(vec![picture_ask("AH1")]);
    let dir = scratch("select-card");
    let (app, cx) = open(&desk, &dir, cx);
    let (from, to) = words_at(&app, cx, "Quiet");
    drag(cx, from, to);
    assert_eq!(copied(&app, cx).as_deref(), Some("Quiet"));
    assert_eq!(picked(&app, cx), None, "a drag on the card chose it");
    cx.simulate_keystrokes("ctrl-c");
    cx.run_until_parked();
    assert_eq!(
        cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("Quiet"),
        "Ctrl+C copies the words selected"
    );

    cx.simulate_click(from, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(copied(&app, cx), None, "a click ends the selection");
    assert_eq!(picked(&app, cx), Some(0), "a plain click still chooses");

    // A double press on the other card's name: the first press is a
    // click and chooses it, the second takes the word and chooses nothing.
    let (ember, _) = words_at(&app, cx, "Ember");
    press(cx, ember, 1);
    release(cx, ember, 1);
    assert_eq!(picked(&app, cx), Some(1));
    press(cx, ember, 2);
    release(cx, ember, 2);
    assert_eq!(copied(&app, cx).as_deref(), Some("Ember"));
    assert_eq!(picked(&app, cx), Some(1), "the double press chose again");

    // The selection runs across the question and the cards, in reading
    // order.
    let (which, _) = words_at(&app, cx, "Which way?");
    let (_, warm) = words_at(&app, cx, "Warm");
    drag(cx, which, warm);
    assert_eq!(
        copied(&app, cx).as_deref(),
        Some("Which way?\n\nMoss\nQuiet\nthe agent would take this one.\n\nEmber\nWarm")
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// A web address in the question is a link: a click opens it in the
/// browser, and its right-click menu copies it. On a card a click on a
/// link opens it without choosing the card.
#[gpui::test]
fn a_web_address_in_the_words_is_a_link(cx: &mut gpui::TestAppContext) {
    let mut ask = picture_ask("AH1");
    ask["question"] = "Which way? The notes are at https://example.com/notes.".into();
    ask["options"][1]["why"] = "Warm, as https://example.com/ember shows".into();
    let desk = FakeDesk::start(vec![ask]);
    let dir = scratch("select-link");
    let (app, cx) = open(&desk, &dir, cx);

    let (link, _) = words_at(&app, cx, "example.com/notes");
    cx.simulate_click(link, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://example.com/notes"),
        "a click opens it, the sentence's last stop left out"
    );

    let ui = cx.update(|window, _| window.ui_scale());
    cx.update(|_, cx| {
        app.update(cx, |a, cx| {
            a.context_menu(
                Target::Words(String::new()),
                Spot::point(link.map(|v| v / ui)),
                cx,
            )
        })
    });
    cx.run_until_parked();
    click(cx, "menu-label-Copy link");
    assert_eq!(
        cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("https://example.com/notes")
    );

    let (on_card, _) = words_at(&app, cx, "example.com/ember");
    cx.simulate_click(on_card, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://example.com/ember")
    );
    assert_eq!(picked(&app, cx), None, "the link on the card chose it");
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn a_drag_from_the_card_margin_is_not_a_pick(cx: &mut gpui::TestAppContext) {
    let desk = FakeDesk::start(vec![picture_ask("AH1")]);
    let dir = scratch("card-margin");
    let (app, cx) = open(&desk, &dir, cx);
    let (mut from, to) = words_at(&app, cx, "Quiet");
    from.x -= gpui::px(5.);
    drag(cx, from, to);
    assert_eq!(picked(&app, cx), None);
    assert_eq!(copied(&app, cx).as_deref(), Some("Quiet"));
    // Four pixels of wobble in the margin, never selecting a letter.
    drag(cx, from, from - gpui::point(gpui::px(4.), gpui::px(0.)));
    assert_eq!(picked(&app, cx), Some(0));
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn copy_the_chosen_passage_after_selecting_conversation_words(cx: &mut gpui::TestAppContext) {
    let text = "  First café\nwraps.\n\nSecond.\n- One\n  continued\n- Two  ";
    let expected = "First café\nwraps.\n\nSecond.\n- One\n  continued\n- Two";
    let desk = FakeDesk::start(vec![doc_ask("AH1", text)]);
    let dir = scratch("copy-passage");
    let (app, cx) = open(&desk, &dir, cx);
    let (from, to) = words_at(&app, cx, "Mark what is wrong.");
    drag(cx, from, to);
    app.update(cx, |a, cx| {
        a.press_text(0, cx);
        a.drag_text(text.chars().count() - 1, cx);
        a.release_text(cx);
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-c");
    cx.run_until_parked();
    let clipboard = |cx: &mut VisualTestContext| {
        cx.read_from_clipboard()
            .and_then(|c| c.text())
            .map(|s| s.replace("\r\n", "\n"))
    };
    assert_eq!(clipboard(cx).as_deref(), Some(expected));
    cx.write_to_clipboard(gpui::ClipboardItem::new_string("sentinel".into()));
    app.update(cx, |a, cx| {
        a.context_menu(Target::Paper(4), Spot::point(from), cx)
    });
    cx.run_until_parked();
    click(cx, "menu-label-Copy the passage");
    assert_eq!(clipboard(cx).as_deref(), Some(expected));
    drag(cx, from, to);
    cx.simulate_keystrokes("ctrl-c");
    cx.run_until_parked();
    assert_eq!(clipboard(cx).as_deref(), Some("Mark what is wrong."));
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn a_reply_drag_belongs_to_the_field(cx: &mut gpui::TestAppContext) {
    let desk = FakeDesk::start(vec![grill_ask("AH1", 1)]);
    let dir = scratch("reply-drag");
    let (app, cx) = open(&desk, &dir, cx);
    click(cx, "words-0");
    let caret = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.update(|window, cx| {
            app.read(cx)
                .words
                .read(cx)
                .caret()
                .unwrap()
                .center()
                .map(|v| v * window.ui_scale())
        })
    };
    let start = caret(cx);
    cx.simulate_input("My reply");
    let end = caret(cx);
    drag(cx, start, end);
    assert!(cx.update(|window, cx| app.read(cx).words.read(cx).is_focused(window)));
    assert_eq!(copied(&app, cx), None);
    cx.simulate_keystrokes("ctrl-c");
    cx.run_until_parked();
    assert_eq!(
        cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("My reply")
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn changing_level_takes_back_copy_but_never_from_a_field(cx: &mut gpui::TestAppContext) {
    use ahjo_app_desk::{app::Aim, paper::Level};
    let desk = FakeDesk::start(vec![doc_ask("AH1", "One. Two.")]);
    let dir = scratch("copy-level");
    let (app, cx) = open(&desk, &dir, cx);
    app.update(cx, |a, cx| {
        a.press_text(1, cx);
        a.release_text(cx);
    });
    let (from, to) = words_at(&app, cx, "Mark what is wrong.");
    drag(cx, from, to);
    assert!(copied(&app, cx).is_some());
    app.update(cx, |a, cx| a.set_level(Level::Paragraph, cx));
    assert_eq!(copied(&app, cx), None);
    cx.simulate_keystrokes("ctrl-c");
    cx.run_until_parked();
    assert_eq!(
        cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("One. Two.")
    );
    app.update(cx, |a, cx| a.aim(Aim::Words, cx));
    cx.run_until_parked();
    cx.simulate_input("My reply");
    cx.simulate_keystrokes("ctrl-a ctrl-c");
    cx.run_until_parked();
    assert!(app.read_with(cx, |a, _| a.grading.chosen.is_some()));
    assert_eq!(
        cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("My reply")
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// What stands around the words is his to copy too (desk-c7a): who said it
/// and when, his verdict and marks, what a past round showed, and, outside
/// the conversation, the ask's id over it.
#[gpui::test]
fn the_lines_around_the_words_are_copied_too(cx: &mut gpui::TestAppContext) {
    let mut before = picture_ask("AH1");
    before["status"] = json!("answered");
    before["answer"] = json!({"verdict": "accept", "options": ["Moss"], "comment": "Go on",
        "at": "2026-12-17T20:35:21Z"});
    before["marks"] = json!([{"id": "d1", "media": "m1", "kind": "pin",
        "points": [[0.25, 0.5]], "text": "The hill edge is muddy"}]);
    before["comments"] = json!([{"author": "korpi-art", "text": "Will do",
        "at": "2026-12-17T20:36:21Z"}]);
    let mut ask = picture_ask("AH1");
    ask["round"] = json!(2);
    ask["history"] = json!([before]);
    let desk = FakeDesk::start(vec![ask]);
    let dir = scratch("select-around");
    let (app, cx) = open(&desk, &dir, cx);
    cx.run_until_parked();
    for words in [
        "round 2",
        "Showed: ",
        "You · ",
        "The hill edge is muddy",
        "korpi-art · ",
    ] {
        assert!(
            app.read_with(cx, |a, _| a.prose.borrow().where_is(words).is_some()),
            "{words:?} can be selected"
        );
    }

    // They come in the order they are read.
    let (from, _) = words_at(&app, cx, "Showed: ");
    let (_, to) = words_at(&app, cx, "is muddy");
    drag(cx, from, to);
    let words = copied(&app, cx).expect("the words dragged over");
    let mut rest = words.as_str();
    for next in [
        "Showed: ",
        "Moss\n",
        "\n\nYou · ",
        "\n\nGo on",
        "\n#1 ",
        "is muddy",
    ] {
        rest = rest
            .split_once(next)
            .unwrap_or_else(|| panic!("{next:?} comes next in {words:?}"))
            .1;
    }
    assert_eq!(rest, "", "nothing after the last word taken");

    let bounds = cx.debug_bounds("label-ask-id").expect("the ask's id");
    let at = gpui::point(bounds.left() + gpui::px(4.), bounds.center().y);
    press(cx, at, 3);
    release(cx, at, 3);
    cx.simulate_keystrokes("ctrl-c");
    cx.run_until_parked();
    let copied = cx.read_from_clipboard().and_then(|c| c.text());
    assert!(
        copied.as_deref().is_some_and(|c| c.starts_with("AH1")),
        "Ctrl+C copies the id: {copied:?}"
    );
    let _ = std::fs::remove_dir_all(dir);
}
