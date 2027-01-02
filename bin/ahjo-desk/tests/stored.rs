//! Answers stored on the desk and not sent: nobody hears of one until he sends
//! it or shares it, from their group in the list.

#[path = "support/home.rs"]
mod home;
mod support;

use ahjo_app_desk::app::DeskApp;
use ahjo_app_desk::desk;
use ahjo_desk_contract::{
    AskEnd, Draft, DraftDoc, End, Status, StoredDiscuss, StoredList, StoredRef, StoredSave,
    StoredSend, Verdict,
};
use gpui::{Entity, Modifiers, MouseButton, VisualTestContext, point, px};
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
    press(cx, "ctrl-s");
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

/// The change of the one answer stored on the desk.
fn stored_change(server: &Server) -> i64 {
    let listed = server.call(&StoredList {
        desk: Some("lamps".into()),
        askers: false,
    });
    listed.stored[0].change
}

/// Another device, which has seen the stored answer `seen`, stores `words`
/// for L1.
fn store_elsewhere(server: &Server, words: &str, seen: i64) {
    server.call(&StoredSave {
        desk: Some("lamps".into()),
        id: "L1".into(),
        round: 1,
        stored: seen,
        verdict: Verdict::Marks,
        options: vec![],
        comment: words.into(),
        answers: Default::default(),
        attachments: vec![],
        marks: vec![],
    });
}

/// Back at L1, which the desk refused, the answer stored elsewhere is shown.
fn until_the_others(app: &Entity<DeskApp>, cx: &mut VisualTestContext) {
    until(cx, "the refusal", |cx| {
        let second = std::time::Duration::from_secs(1);
        cx.executor().advance_clock(second);
        app.read_with(cx, |a, _| {
            let mut keys = a.queue().into_iter().chain(a.stored_asks());
            let its = keys.find(|key| key.1 == "L1");
            its.is_some_and(|key| a.refusal(key.0, a.ask(&key).unwrap()).is_some())
        })
    });
    until(cx, "it among the stored", |cx| stored(app, cx) == ["L1"]);
    open_stored(app, cx, "L1");
    until(cx, "the other's", |cx| {
        cx.debug_bounds("use-stored").is_some()
    });
}

fn undo_runs_out(cx: &mut VisualTestContext) {
    let undo = std::time::Duration::from_millis(ahjo_app_desk::tokens::UNDO_MS + 200);
    cx.executor().advance_clock(undo);
    cx.run_until_parked();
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
    press(cx, "ctrl-s");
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

    // Ticked first: the line that says L2 has a new round moves the box, and a
    // click it comes in the middle of misses.
    click(cx, "tick-all");
    server.post("lamps", Some("L2"), by_the_maker("Which wick now?"));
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

/// The app counts a round that comes between its two reads as read, and hears
/// of it no more.
#[tokio::test]
async fn a_round_posted_while_the_desk_is_read_reaches_the_stored_answer() {
    let desk = FakeDesk::start(vec![grill_ask("T1", 2)]);
    let stored = |refused: Option<&str>| {
        serde_json::json!([{ "desk": "test", "id": "T1", "round": 1, "change": 1,
            "refused": refused, "answer": { "by": "Robin", "verdict": "accept",
            "options": [], "comment": "Oak", "at": "2026-12-25T10:00:00Z" } }])
    };
    let why = "T1 has a new round, 2: you answered round 1";
    desk.state.lock().unwrap().stored = vec![stored(None), stored(Some(why))];
    desk::asks(desk.url.clone()).await.unwrap();
    assert_eq!(desk::stored(&desk.url)[0].refused.as_deref(), Some(why));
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
        cx.debug_bounds("discuss-$1").is_some() || cx.debug_bounds("discuss-go").is_some()
    });
    cx.simulate_input("bystander");
    until(cx, "it to be told", |cx| {
        press(cx, "enter");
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

/// He has something half written in the session he picks: nothing goes in
/// until he presses to send it all, or to paste it behind his words
/// (ahjo-n3ck).
#[gpui::test]
fn a_half_written_message_is_sent_past_only_by_his_press(cx: &mut gpui::TestAppContext) {
    let dir = scratch("stored-discuss-half-written");
    let server = asked(&dir, &["Which wood?"]);
    let node = FakeNode::start(&["lamp-maker"], &[]);
    node.state.lock().unwrap().drafted = vec!["lamp-maker".into()];
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    store(&app, cx, "L1", "Oak");
    for (act, sends) in [("status-other", false), ("status-action", true)] {
        let before = node.sent().len();
        click(cx, "tick-L1");
        click(cx, "discuss-with");
        until(cx, "the agent's row", |cx| {
            cx.run_until_parked();
            cx.debug_bounds("discuss-$0").is_some()
        });
        cx.simulate_input("lamp-maker");
        until(cx, "the offer", |cx| {
            if cx.debug_bounds("discuss-go").is_some() {
                press(cx, "enter");
            }
            cx.run_until_parked();
            cx.debug_bounds(act).is_some()
        });
        assert_eq!(node.sent().len(), before, "nothing goes in unasked");
        // A press while the node cannot list the session keeps the offer.
        let live = std::mem::take(&mut node.state.lock().unwrap().live);
        node.state.lock().unwrap().is_partial = true;
        click(cx, act);
        until(cx, "why not, with the offer", |cx| {
            cx.run_until_parked();
            let said = app.read_with(cx, |a, cx| a.frame.read(cx).status_shown().cloned());
            said.is_some_and(|said| said.failure && said.text.contains("cannot say now"))
        });
        node.state.lock().unwrap().is_partial = false;
        node.state.lock().unwrap().live = live;
        click(cx, act);
        until(cx, "it to go in", |_| node.sent().len() == before + 1);
        if sends {
            until(cx, "the Enter", |_| {
                !node.state.lock().unwrap().entered.is_empty()
            });
        }
        let state = node.state.lock().unwrap();
        assert_eq!(state.pasted.len(), before + 1, "it is pasted first");
        assert_eq!(state.entered.len(), usize::from(sends));
        drop(state);
        until(cx, "word that it is there", |cx| {
            cx.run_until_parked();
            cx.debug_bounds("toast").is_some()
        });
        assert!(cx.debug_bounds(act).is_none(), "the offer is taken up");
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// What he discusses goes to an agent alone: a session at its shell is not
/// among those he picks from, and one that a discussion from the browser page
/// names is typed nothing (ahjo-umxu).
#[gpui::test]
fn a_discussion_never_goes_to_a_shell(cx: &mut gpui::TestAppContext) {
    let dir = scratch("stored-discuss-shell");
    let server = asked(&dir, &["Which wood?"]);
    let node = FakeNode::start(&["lamp-maker", "at-a-shell"], &[]);
    node.state.lock().unwrap().shells = vec!["at-a-shell".into()];
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    store(&app, cx, "L1", "Oak");
    click(cx, "tick-L1");
    click(cx, "discuss-with");
    until(cx, "the agent's row", |cx| {
        cx.run_until_parked();
        cx.debug_bounds("discuss-$0").is_some()
    });
    assert!(cx.debug_bounds("discuss-$1").is_none());
    press(cx, "escape");

    let listed = server.call(&StoredList {
        desk: Some("lamps".into()),
        askers: false,
    });
    server.call(&StoredDiscuss {
        asks: vec![StoredRef {
            desk: "lamps".into(),
            id: listed.stored[0].id.clone(),
            change: listed.stored[0].change,
        }],
        session: "at-a-shell".into(),
        note: "Too dim?".into(),
        tells: false,
    });
    app.update(cx, |a, cx| a.refresh_all(cx));
    until(cx, "that it was not told", |cx| {
        app.read_with(cx, |a, cx| {
            let said = a.frame.read(cx).status_shown().map(|it| it.text.clone());
            said.is_some_and(|it| it.contains("at-a-shell was not told what you want to discuss"))
        })
    });
    assert!(node.sent().is_empty(), "{:?}", node.sent());
    assert_eq!(on_the_desk(&server).len(), 1, "it stays stored");
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn words_stored_for_an_ask_since_withdrawn_are_shown_until_dropped(cx: &mut gpui::TestAppContext) {
    let dir = scratch("stored-withdrawn");
    let server = asked(&dir, &["Which wood?", "Which wick?"]);
    let (app, cx) = open(&server, None, &dir, cx);
    store(&app, cx, "L1", "Oak");
    end(&server, "L1", End::Withdraw);
    app.update(cx, |a, cx| a.refresh_all(cx));
    until(cx, "why", |cx| cx.debug_bounds("stored-why").is_some());
    open_stored(&app, cx, "L1");
    assert!(cx.debug_bounds("stored-beside").is_some());
    click(cx, "drop-stored");
    assert!(stored(&app, cx).is_empty(), "it is out of the list");
    click(cx, "undo");
    assert_eq!(stored(&app, cx), ["L1"], "and back in it");
    open_stored(&app, cx, "L1");
    click(cx, "drop-stored");
    undo_runs_out(cx);
    until(cx, "it to be gone", |_| on_the_desk(&server).is_empty());
    assert!(on_the_desk(&server).is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

fn end(server: &Server, id: &str, how: End) {
    server.call(&AskEnd {
        desk: Some("lamps".into()),
        id: id.into(),
        how,
        round: None,
        comment: String::new(),
    });
}

#[gpui::test]
fn a_row_whose_ask_is_over_is_dropped_from_the_row(cx: &mut gpui::TestAppContext) {
    let dir = scratch("stored-drop-row");
    let server = asked(&dir, &["Which wood?", "Which wick?", "Which oil?"]);
    let (app, cx) = open(&server, None, &dir, cx);
    store(&app, cx, "L1", "Oak");
    store(&app, cx, "L2", "Cotton");
    assert!(cx.debug_bounds("drop-L1").is_none(), "its ask is open");
    end(&server, "L1", End::Withdraw);
    end(&server, "L2", End::Close);
    app.update(cx, |a, cx| a.refresh_all(cx));
    until(cx, "a way out of both", |cx| {
        cx.debug_bounds("drop-L1").is_some() && cx.debug_bounds("drop-L2").is_some()
    });
    let in_front = app.read_with(cx, |a, _| a.current.clone());

    click(cx, "drop-L1");
    assert_eq!(stored(&app, cx), ["L2"]);
    let still = app.read_with(cx, |a, _| a.current.clone());
    assert_eq!(still, in_front, "the press did not open it");
    press(cx, "ctrl-z");
    assert_eq!(stored(&app, cx), ["L1", "L2"], "his words are back");
    assert_eq!(on_the_desk(&server).len(), 2);

    click(cx, "drop-L1");
    click(cx, "drop-L2");
    undo_runs_out(cx);
    until(cx, "both to be gone", |_| on_the_desk(&server).is_empty());
    assert!(stored(&app, cx).is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn ticked_answers_are_dropped_together_and_undone_together(cx: &mut gpui::TestAppContext) {
    let dir = scratch("stored-drop-ticked");
    let server = asked(&dir, &["Which wood?", "Which wick?", "Which oil?"]);
    let (app, cx) = open(&server, None, &dir, cx);
    store(&app, cx, "L1", "Oak");
    let first = stored_change(&server);
    store(&app, cx, "L2", "Cotton");
    store(&app, cx, "L3", "Rapeseed");
    click(cx, "drop-ticked");
    assert_eq!(stored(&app, cx).len(), 3, "none is ticked");
    end(&server, "L2", End::Withdraw);
    app.update(cx, |a, cx| a.refresh_all(cx));
    until(cx, "why", |cx| cx.debug_bounds("stored-why").is_some());

    click(cx, "tick-all");
    click(cx, "drop-ticked");
    assert!(stored(&app, cx).is_empty());
    click(cx, "undo");
    assert_eq!(stored(&app, cx), ["L1", "L2", "L3"], "all of them are back");
    undo_runs_out(cx);
    assert_eq!(on_the_desk(&server).len(), 3, "the desk kept them");

    click(cx, "tick-all");
    click(cx, "drop-ticked");
    store_elsewhere(&server, "Ash", first);
    undo_runs_out(cx);
    until(cx, "only the one stored since", |_| {
        on_the_desk(&server) == [("L1".into(), "Ash".into())]
    });
    let _ = std::fs::remove_dir_all(dir);
}

fn tall(cx: &mut VisualTestContext) -> gpui::Pixels {
    cx.run_until_parked();
    cx.debug_bounds("stored-group").unwrap().size.height
}

/// Drags the group's top edge down `by` so much.
fn drag(cx: &mut VisualTestContext, by: f32) {
    let from = centre(cx, "grip-stored");
    let to = from + point(px(0.), px(by));
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

/// The settings are written once he has let them be for a moment.
fn settings_settle(cx: &mut VisualTestContext) {
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
}

#[gpui::test]
fn the_groups_top_edge_drags_it_and_the_height_is_kept(cx: &mut gpui::TestAppContext) {
    let dir = scratch("stored-height");
    let server = asked(
        &dir,
        &["Wood?", "Wick?", "Oil?", "Glass?", "Stand?", "Box?"],
    );
    let (app, cx) = open(&server, None, &dir, cx);
    for id in ["L1", "L2", "L3", "L4", "L5"] {
        store(&app, cx, id, "Yes");
    }
    let first = tall(cx);
    drag(cx, -80.);
    let taller = tall(cx);
    assert!(taller > first + px(40.), "{first:?} became {taller:?}");
    drag(cx, 120.);
    let shorter = tall(cx);
    assert!(shorter < taller - px(60.), "{taller:?} became {shorter:?}");
    let kept = || {
        let text = std::fs::read_to_string(dir.join("desk.json")).unwrap_or_default();
        serde_json::from_str::<ahjo_app_desk::desk::Config>(&text)
            .ok()
            .and_then(|config| config.stored_h)
    };
    let set = app.read_with(cx, |a, _| a.config.stored_h);
    assert!(set.is_some());
    settings_settle(cx);
    until(cx, "it to be kept", |_| kept() == set);

    // However far it is dragged, the asks that wait keep a row.
    drag(cx, -2000.);
    let (group, waits) = (
        cx.debug_bounds("stored-group").unwrap(),
        cx.debug_bounds("list-rows").unwrap(),
    );
    assert!(waits.size.height >= px(ahjo_app_desk::tokens::WAITING_MIN));
    assert!(waits.bottom() <= group.top() + px(1.));

    let at = centre(cx, "grip-stored");
    cx.simulate_event(gpui::MouseDownEvent {
        button: MouseButton::Left,
        position: at,
        modifiers: Modifiers::none(),
        click_count: 2,
        first_mouse: false,
    });
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    assert!((tall(cx) - first).abs() < px(2.), "back where it stood");
    settings_settle(cx);
    until(cx, "it to be forgotten", |_| kept().is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn a_press_or_a_drag_over_few_rows_sets_no_height(cx: &mut gpui::TestAppContext) {
    let dir = scratch("stored-height-few");
    let server = asked(&dir, &["Wood?", "Wick?", "Oil?", "Glass?", "Stand?"]);
    let (app, cx) = open(&server, None, &dir, cx);
    let kept = |app: &Entity<DeskApp>, cx: &mut VisualTestContext| {
        app.read_with(cx, |a, _| a.config.stored_h)
    };
    store(&app, cx, "L1", "Yes");
    let few = tall(cx);
    for by in [0., -60., 60.] {
        drag(cx, by);
        assert_eq!(kept(&app, cx), None, "dragged by {by}");
    }
    for id in ["L2", "L3", "L4"] {
        store(&app, cx, id, "Yes");
    }
    let many = tall(cx);
    assert!(many > few + px(60.), "{few:?} grew to {many:?}");

    // Nor does a press on it, or a drag back to where it began, once it
    // scrolls.
    drag(cx, 0.);
    assert_eq!(kept(&app, cx), None);
    let from = centre(cx, "grip-stored");
    let away = from + point(px(0.), px(40.));
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(away, Some(MouseButton::Left), Modifiers::none());
    assert!(kept(&app, cx).is_some(), "it follows the pointer");
    cx.simulate_mouse_move(from, Some(MouseButton::Left), Modifiers::none());
    cx.simulate_mouse_up(from, MouseButton::Left, Modifiers::none());
    assert_eq!(kept(&app, cx), None);

    // However far down it is dragged, a row stays whole.
    drag(cx, 2000.);
    let (group, buttons) = (
        cx.debug_bounds("stored-group").unwrap(),
        cx.debug_bounds("send-ticked").unwrap(),
    );
    let head = cx.debug_bounds("tick-all").unwrap();
    let row = cx.debug_bounds("stored-row-L1").unwrap();
    assert!(head.bottom() + row.size.height <= buttons.top());
    assert!(group.size.height < many);
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn the_card_counts_only_what_the_desks_dropped(cx: &mut gpui::TestAppContext) {
    let dir = scratch("stored-drop-away");
    let other = dir.join("woods");
    std::fs::create_dir_all(&other).unwrap();
    let server = asked(&dir, &["Which wood?", "Which wick?"]);
    let woods = Server::start(
        &other,
        "[desk]\nuser = \"Robin\"\n[desk.desks.woods]\nname = \"Woods\"\nprefix = \"W\"\n",
    );
    woods.post("woods", None, by_the_maker("Which birch?"));
    woods.post("woods", None, by_the_maker("Which pine?"));
    let places = [&server, &woods].map(|it| ahjo_app_desk::desk::Place::parse(&it.url));
    let (app, cx) = open_at(places.into(), None, &dir, true, cx);
    for id in ["W1", "W2", "L1"] {
        store(&app, cx, id, "Yes");
    }
    click(cx, "tick-all");
    click(cx, "drop-ticked");
    let says = |app: &Entity<DeskApp>, cx: &mut VisualTestContext| {
        app.read_with(cx, |a, _| a.latest_words())
    };
    assert_eq!(
        says(&app, cx).as_deref(),
        Some("Dropped · 3 stored answers")
    );
    drop(woods);
    undo_runs_out(cx);
    until(cx, "the two that stay", |cx| {
        // A row comes back once the list is still.
        let second = std::time::Duration::from_secs(1);
        cx.executor().advance_clock(second);
        stored(&app, cx) == ["W1", "W2"]
    });
    until(cx, "what came of it", |cx| {
        says(&app, cx).as_deref() == Some("Dropped · 1 stored answer")
    });
    assert!(on_the_desk(&server).is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn what_was_stored_elsewhere_since_is_shown_before_it_is_replaced(cx: &mut gpui::TestAppContext) {
    let dir = scratch("stored-since");
    let server = asked(&dir, &["Which wood?", "Which wick?"]);
    let (one, cx) = open(&server, None, &dir, cx);
    until(cx, "the asks", |cx| {
        one.read_with(cx, |a, _| a.queue().len() == 2)
    });
    // This one has not read that when it stores.
    store_elsewhere(&server, "Oak", 0);
    show(&one, cx, "L1");
    cx.simulate_input("Ash");
    press(cx, "ctrl-s");
    until_the_others(&one, cx);
    let oak = [("L1".into(), "Oak".into())];
    assert_eq!(on_the_desk(&server), oak);
    assert_eq!(words(&one, cx), "Ash", "what he typed is kept");

    click(cx, "use-stored");
    assert_eq!(words(&one, cx), "Oak");
    assert!(cx.debug_bounds("use-stored").is_none());
    cx.simulate_input(", or ash");
    press(cx, "ctrl-s");
    until(cx, "his", |_| {
        on_the_desk(&server) == [("L1".into(), "Oak, or ash".into())]
    });

    // Nor when it sends.
    open_stored(&one, cx, "L1");
    cx.simulate_input(", or elm");
    let change = stored_change(&server);
    store_elsewhere(&server, "Beech", change);
    press(cx, "ctrl-enter");
    until_the_others(&one, cx);
    assert_eq!(server.ask("lamps", "L1").now.status, Status::Open);
    assert_eq!(words(&one, cx), "Oak, or ash, or elm");
    let _ = std::fs::remove_dir_all(dir);
}

/// The other's was read before he pressed, and he presses twice: it still
/// takes his choice of his own to put it in the other's place.
#[gpui::test]
fn only_keeping_his_own_puts_it_in_place_of_what_was_stored_elsewhere(
    cx: &mut gpui::TestAppContext,
) {
    let dir = scratch("stored-keep");
    let server = asked(&dir, &["Which wood?", "Which wick?"]);
    let (one, cx) = open(&server, None, &dir, cx);
    store(&one, cx, "L1", "Oak");
    open_stored(&one, cx, "L1");
    cx.simulate_input(", or ash");
    let elsewhere = |cx: &mut VisualTestContext, words: &str| {
        store_elsewhere(&server, words, stored_change(&server));
        let change = stored_change(&server);
        one.update(cx, |a, cx| a.refresh_all(cx));
        until(cx, "the other's to be read", |cx| {
            one.read_with(cx, |a, _| {
                let key = a.stored_asks().into_iter().find(|key| key.1 == "L1");
                key.is_some_and(|key| a.stored(&key).unwrap().change == change)
            })
        });
        assert!(cx.debug_bounds("keep-mine").is_some());
    };
    let refused_twice = |cx: &mut VisualTestContext, key: &'static str, theirs: &str| {
        for _ in 0..2 {
            press(cx, key);
            until_the_others(&one, cx);
            assert_eq!(on_the_desk(&server), [("L1".into(), theirs.into())]);
            assert_eq!(server.ask("lamps", "L1").now.status, Status::Open);
            assert_eq!(words(&one, cx), "Oak, or ash");
        }
    };
    elsewhere(cx, "Elm");
    refused_twice(cx, "ctrl-s", "Elm");
    refused_twice(cx, "ctrl-enter", "Elm");

    click(cx, "keep-mine");
    assert!(cx.debug_bounds("keep-mine").is_none());
    one.read_with(cx, |a, _| {
        let key = a.current.clone().unwrap();
        assert_eq!(a.refusal(key.0, a.ask(&key).unwrap()), None);
    });
    // Yet another was not the one he chose his own over.
    elsewhere(cx, "Beech");
    refused_twice(cx, "ctrl-s", "Beech");
    click(cx, "keep-mine");
    press(cx, "ctrl-s");
    until(cx, "his", |_| {
        on_the_desk(&server) == [("L1".into(), "Oak, or ash".into())]
    });

    until(cx, "it to be stored", |cx| stored(&one, cx) == ["L1"]);
    open_stored(&one, cx, "L1");
    cx.simulate_input(", or elm");
    elsewhere(cx, "Birch");
    click(cx, "keep-mine");
    press(cx, "ctrl-enter");
    undo_runs_out(cx);
    until(cx, "it to go", |_| on_the_desk(&server).is_empty());
    let said = server.ask("lamps", "L1").now.answer.unwrap().comment;
    assert_eq!(said, "Oak, or ash, or elm");
    let _ = std::fs::remove_dir_all(dir);
}

/// A mark on the ask is for its agent to see: one the desk refuses to take
/// with its answer is not there.
#[gpui::test]
fn marks_go_with_their_answer_or_stay_with_him(cx: &mut gpui::TestAppContext) {
    let dir = scratch("stored-marks");
    let server = asked(&dir, &[]);
    let text = "The gate is oak.";
    let paper = Draft {
        kind: Some("look".into()),
        doc: Some(DraftDoc {
            name: Some("gate.md".into()),
            text: Some(text.into()),
            ..DraftDoc::default()
        }),
        ..by_the_maker("Which wood?")
    };
    server.post("lamps", None, paper);
    let (one, cx) = open(&server, None, &dir, cx);
    until(cx, "the ask", |cx| {
        one.read_with(cx, |a, _| a.queue().len() == 1)
    });
    show(&one, cx, "L1");
    one.update(cx, |a, cx| {
        a.press_text(6, cx);
        a.release_text(cx);
    });
    cx.simulate_keystrokes("n");
    cx.run_until_parked();
    cx.simulate_input("Say which oak");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    store_elsewhere(&server, "Elm", 0);
    click(cx, "again");
    until_the_others(&one, cx);
    let now = server.ask("lamps", "L1").now;
    assert_eq!((now.status, now.marks.len()), (Status::Open, 0));
    one.read_with(cx, |a, _| assert_eq!(a.marks().len(), 1, "it is still his"));

    click(cx, "keep-mine");
    click(cx, "again");
    undo_runs_out(cx);
    until(cx, "it to go", |_| on_the_desk(&server).is_empty());
    let now = server.ask("lamps", "L1").now;
    assert_eq!((now.status, now.marks.len()), (Status::Answered, 1));
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn one_sent_whose_reply_was_lost_is_told_once(cx: &mut gpui::TestAppContext) {
    let dir = scratch("stored-lost");
    let server = asked(&dir, &["Which wood?", "Which wick?"]);
    let node = FakeNode::start(&["lamp-maker"], &[]);
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    store(&app, cx, "L1", "Oak");
    click(cx, "tick-L1");
    let send = centre(cx, "send-ticked");
    // The desk took it, and the app never heard so: it hears nothing more
    // before the click.
    server.call(&StoredSend {
        asks: vec![StoredRef {
            desk: "lamps".into(),
            id: "L1".into(),
            change: stored_change(&server),
        }],
        via: None,
        to_tell: true,
    });
    cx.simulate_click(send, gpui::Modifiers::none());
    app.update(cx, |a, cx| a.refresh_all(cx));
    until(cx, "its session to be told", |cx| {
        cx.run_until_parked();
        !node.sent().is_empty()
    });
    for _ in 0..3 {
        app.update(cx, |a, cx| a.refresh_all(cx));
        undo_runs_out(cx);
    }
    assert_eq!(node.sent().len(), 1, "{:?}", node.sent());
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn a_key_held_down_answers_one_ask(cx: &mut gpui::TestAppContext) {
    let dir = scratch("stored-held");
    let server = asked(&dir, &["Which wood?", "Which wick?", "Which shade?"]);
    let node = FakeNode::start(&["lamp-maker"], &[]);
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    until(cx, "the asks", |cx| {
        app.read_with(cx, |a, _| a.queue().len() == 3)
    });
    for (id, words) in [("L2", "Flat"), ("L3", "Green"), ("L1", "Oak")] {
        show(&app, cx, id);
        cx.simulate_input(words);
    }
    for _ in 0..4 {
        cx.simulate_keystrokes("ctrl-s");
    }
    until(cx, "one to be stored", |cx| stored(&app, cx) == ["L1"]);
    for _ in 0..4 {
        cx.simulate_keystrokes("ctrl-s");
    }
    press(cx, "ctrl-s");
    cx.run_until_parked();
    assert_eq!(on_the_desk(&server).len(), 1);
    for _ in 0..4 {
        cx.simulate_keystrokes("ctrl-enter");
    }
    until(cx, "one to be sent", |_| node.sent().len() == 1);
    cx.simulate_keystrokes("ctrl-enter");
    undo_runs_out(cx);
    assert_eq!(node.sent().len(), 1);
    press(cx, "ctrl-enter");
    until(cx, "a second press to send the next", |_| {
        node.sent().len() == 2
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn picking_the_session_puts_the_cursor_in_the_note(cx: &mut gpui::TestAppContext) {
    let dir = scratch("stored-note");
    let server = asked(&dir, &["Which wood?", "Which wick?"]);
    let node = FakeNode::start(&["lamp-maker", "bystander"], &[]);
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    store(&app, cx, "L1", "Oak");
    click(cx, "tick-L1");
    for by_key in [true, false] {
        click(cx, "discuss-with");
        until(cx, "the sessions", |cx| {
            cx.debug_bounds("discuss-$1").is_some()
        });
        if by_key {
            cx.simulate_input("byst");
            press(cx, "enter");
        } else {
            click(cx, "discuss-$1");
        }
        cx.simulate_input("Too dark?");
        let (note, query) = app.read_with(cx, |a, cx| a.discussing(cx).unwrap());
        assert_eq!(note, "Too dark?", "by key: {by_key}");
        assert!(!query.contains("dark"), "{query}");
        press(cx, "escape");
    }
    assert!(node.sent().is_empty());
    let _ = std::fs::remove_dir_all(dir);
}
