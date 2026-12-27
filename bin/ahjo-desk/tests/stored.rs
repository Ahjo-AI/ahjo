//! Answers stored on the desk and not sent: nobody hears of one until he sends
//! it or shares it, from their group in the list.

#[path = "support/home.rs"]
mod home;
mod support;

use ahjo_app_desk::app::DeskApp;
use ahjo_desk_contract::{AskEnd, Draft, End, Status, StoredDiscuss, StoredList, StoredRef};
use gpui::{Entity, VisualTestContext};
use home::{Server, open, show, titled};
use support::*;

const DESKS: &str = "[desk]\nuser = \"Robin\"\n\
    [desk.desks.lamps]\nname = \"Lamps\"\nprefix = \"L\"\n\
    [desk.desks.boats]\nname = \"Boats\"\nprefix = \"B\"\n";

/// A desk with an ask for each title, all of the session `lamp-maker`.
fn asked(dir: &std::path::Path, titles: &[&str]) -> Server {
    let server = Server::start(dir, DESKS);
    for title in titles {
        server.post("lamps", None, by_the_maker(title));
    }
    server
}

fn by_the_maker(title: &str) -> Draft {
    Draft {
        session: Some("lamp-maker".into()),
        ..titled(title)
    }
}

/// Opens `id`, writes `words` and stores them with the key.
fn store(app: &Entity<DeskApp>, cx: &mut VisualTestContext, id: &str, words: &str) {
    until(cx, "its row", |cx| {
        app.read_with(cx, |a, _| a.queue().iter().any(|key| key.1 == id))
    });
    show(app, cx, id);
    cx.simulate_input(words);
    cx.simulate_keystrokes("ctrl-s");
    until(cx, "it to be stored", |cx| {
        stored(app, cx).contains(&id.into())
    });
}

fn stored(app: &Entity<DeskApp>, cx: &mut VisualTestContext) -> Vec<String> {
    app.read_with(cx, |a, _| {
        a.stored_asks().into_iter().map(|key| key.1).collect()
    })
}

fn open_stored(app: &Entity<DeskApp>, cx: &mut VisualTestContext, id: &str) {
    app.update(cx, |a, cx| {
        let key = a.stored_asks().into_iter().find(|key| key.1 == id);
        a.open(Some(key.expect("it is stored")), cx);
    });
    cx.run_until_parked();
}

fn words(app: &Entity<DeskApp>, cx: &mut VisualTestContext) -> String {
    app.read_with(cx, |a, cx| a.words.read(cx).text.clone())
}

fn on_the_desk(server: &Server) -> Vec<(String, String)> {
    let listed = server.call(&StoredList {
        desk: Some("lamps".into()),
        askers: false,
    });
    let its = |it: ahjo_desk_contract::Stored| (it.id, it.answer.comment);
    listed.stored.into_iter().map(its).collect()
}

#[gpui::test]
fn a_stored_answer_is_told_to_nobody_and_opens_on_every_device(cx: &mut gpui::TestAppContext) {
    let (dir, other) = (scratch("stored"), scratch("stored-2"));
    let server = asked(&dir, &["Which wood?", "Which wick?"]);
    let node = FakeNode::start(&["lamp-maker"], &[]);
    let (one, cx) = open(&server, Some(&node), &dir, cx);
    store(&one, cx, "L1", "Oak");
    one.read_with(cx, |a, _| {
        let front = a.current.as_ref().map(|key| key.1.as_str());
        assert_eq!(front, Some("L2"), "the next one is in front");
        assert_eq!(a.waiting(), 1, "it is out of the open pile");
    });
    assert!(cx.debug_bounds("stored-group").is_some());
    let ask = server.ask("lamps", "L1");
    assert_eq!((ask.now.status, ask.now.answer), (Status::Open, None));
    assert!(node.sent().is_empty());

    // On another device, changed there and stored again.
    let (two, cx) = open(&server, Some(&node), &other, cx);
    until(cx, "it on the other", |cx| stored(&two, cx) == ["L1"]);
    open_stored(&two, cx, "L1");
    assert_eq!(words(&two, cx), "Oak");
    cx.simulate_input(", or ash");
    cx.simulate_keystrokes("ctrl-s");
    until(cx, "the new words", |_| {
        on_the_desk(&server) == [("L1".into(), "Oak, or ash".into())]
    });
    two.update(cx, |a, cx| a.refresh_all(cx));
    one.update(cx, |a, cx| a.refresh_all(cx));
    until(cx, "them on the first", |cx| {
        open_stored(&one, cx, "L1");
        words(&one, cx) == "Oak, or ash"
    });
    assert!(node.sent().is_empty());
    for dir in [dir, other] {
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[gpui::test]
fn ticked_answers_go_once_each_and_a_refused_one_stays_with_why(cx: &mut gpui::TestAppContext) {
    let dir = scratch("stored-send");
    let server = asked(&dir, &["Which wood?", "Which wick?", "Which shade?"]);
    let node = FakeNode::start(&["lamp-maker", "bystander"], &[]);
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    for (id, words) in [("L1", "Oak"), ("L2", "Flat"), ("L3", "Green")] {
        store(&app, cx, id, words);
    }
    click(cx, "send-ticked");
    assert_eq!(on_the_desk(&server).len(), 3, "none is ticked yet");

    server.post("lamps", Some("L2"), by_the_maker("Which wick now?"));
    click(cx, "tick-all");
    // Pressed twice, they go once.
    click(cx, "send-ticked");
    click(cx, "send-ticked");
    until(cx, "two to be told", |_| node.sent().len() == 2);
    until(cx, "the third to stay", |cx| stored(&app, cx) == ["L2"]);
    assert!(node.sent().iter().all(|(to, _)| to == "lamp-maker"));
    for (id, words) in [("L1", "Oak"), ("L3", "Green")] {
        let ask = server.ask("lamps", id);
        let said = ask.now.answer.map(|it| it.comment);
        assert_eq!(said.as_deref(), Some(words), "{id}");
    }
    until(cx, "why", |cx| cx.debug_bounds("stored-why").is_some());

    // The words are his answer to the new round, still his to send.
    app.update(cx, |a, cx| a.refresh_all(cx));
    until(cx, "the new round", |cx| {
        open_stored(&app, cx, "L2");
        app.read_with(cx, |a, _| a.current_ask().unwrap().round() == 2)
    });
    assert_eq!(words(&app, cx), "Flat");
    click(cx, "send");
    until(cx, "it to go", |cx| stored(&app, cx).is_empty());
    until(cx, "its session to be told", |_| node.sent().len() == 3);
    assert!(on_the_desk(&server).is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn discussing_tells_one_session_and_leaves_the_answers_stored(cx: &mut gpui::TestAppContext) {
    let dir = scratch("stored-discuss");
    let server = asked(&dir, &["Which wood?", "Which wick?", "Which shade?"]);
    let node = FakeNode::start(&["lamp-maker", "bystander"], &[]);
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    for (id, words) in [("L1", "Oak"), ("L2", "Flat"), ("L3", "Green")] {
        store(&app, cx, id, words);
    }
    click(cx, "tick-L1");
    click(cx, "tick-L3");
    click(cx, "discuss-with");
    until(cx, "the sessions", |_| node.state.lock().unwrap().lists > 0);
    until(cx, "their rows", |cx| {
        cx.run_until_parked();
        cx.debug_bounds("discuss-bystander").is_some() || cx.debug_bounds("discuss-go").is_some()
    });
    cx.simulate_input("bystander");
    until(cx, "it to be told", |cx| {
        cx.simulate_keystrokes("enter");
        !node.sent().is_empty()
    });
    let sent = node.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, "bystander");
    for (words, is_in) in [("Oak", true), ("Which shade?", true), ("Flat", false)] {
        assert_eq!(sent[0].1.contains(words), is_in, "{words}: {}", sent[0].1);
    }
    assert_eq!(on_the_desk(&server).len(), 3);
    assert_eq!(server.ask("lamps", "L1").now.status, Status::Open);

    // Begun on the browser page, which reaches no session itself.
    let listed = server.call(&StoredList {
        desk: Some("lamps".into()),
        askers: false,
    });
    let flat = &listed.stored[1];
    server.call(&StoredDiscuss {
        asks: vec![StoredRef {
            desk: "lamps".into(),
            id: flat.id.clone(),
            change: flat.change,
        }],
        session: "lamp-maker".into(),
        note: "Too dim?".into(),
        tells: false,
    });
    app.update(cx, |a, cx| a.refresh_all(cx));
    until(cx, "the other to be told", |_| node.sent().len() == 2);
    let (to, text) = node.sent().remove(1);
    assert_eq!(to, "lamp-maker");
    assert!(text.contains("Too dim?") && text.contains("Flat"), "{text}");
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn words_stored_for_an_ask_since_withdrawn_are_shown_until_dropped(cx: &mut gpui::TestAppContext) {
    let dir = scratch("stored-withdrawn");
    let server = asked(&dir, &["Which wood?", "Which wick?"]);
    let (app, cx) = open(&server, None, &dir, cx);
    store(&app, cx, "L1", "Oak");
    server.call(&AskEnd {
        desk: Some("lamps".into()),
        id: "L1".into(),
        how: End::Withdraw,
        round: None,
        comment: String::new(),
    });
    app.update(cx, |a, cx| a.refresh_all(cx));
    until(cx, "why", |cx| cx.debug_bounds("stored-why").is_some());
    open_stored(&app, cx, "L1");
    assert!(cx.debug_bounds("stored-on-closed").is_some());
    click(cx, "drop-stored");
    until(cx, "it to be gone", |cx| stored(&app, cx).is_empty());
    assert!(on_the_desk(&server).is_empty());
    let _ = std::fs::remove_dir_all(dir);
}
