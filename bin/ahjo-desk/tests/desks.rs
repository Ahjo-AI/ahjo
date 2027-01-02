//! Which desks the Desk shows (ahjo-iwt3): a desk whose project is paused
//! or retired in the register is off until he turns it on, and one that is
//! off is never asked anything; a desk whose proxy answers 502 is not
//! running, said in those words, not an error.

mod support;

use ahjo_app_desk::app::{DeskApp, Reach};
use ahjo_app_desk::desk::Place;
use gpui::{Entity, TestAppContext, VisualTestContext};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use support::*;

#[gpui::test]
fn a_paused_projects_desk_is_off_until_turned_on_and_a_proxied_one_is_not_running(
    cx: &mut TestAppContext,
) {
    let dir = scratch("which-desks");
    let main = FakeDesk::start(vec![picture_ask("A1")]);
    let paused = main.beside("Quest", "/p/quest", vec![picture_ask("Q1")]);
    let retired = main.beside("Archive", "/p/archive", vec![]);
    let down = FakeDesk::start(vec![]);
    down.goes_down();
    let node = FakeNode::start(&[]);
    node.state.lock().unwrap().statuses = vec![
        ("/p/quest/".into(), "paused".into()),
        ("/p/archive".into(), "retired".into()),
    ];
    let (app, cx) = open_with(
        &[("Test", &main), ("Down", &down)],
        Some(&node),
        &dir,
        true,
        cx,
    );
    let desk = |cx: &mut gpui::VisualTestContext, name: &str| {
        app.read_with(cx, |a, _| {
            a.desks.iter().position(|d| d.place.name == name).unwrap()
        })
    };
    until(cx, "the listed desks settled", |cx| {
        app.read_with(cx, |a, _| {
            a.desks.len() == 4
                && a.desks.iter().any(|d| matches!(d.reach, Reach::Away(_)))
                && a.desks.iter().filter(|d| d.status.is_some()).count() == 2
        })
    });
    // Paused and retired are off; the proxied one is on and says it is not
    // running.
    let (quest, archive, gone) = (desk(cx, "Quest"), desk(cx, "Archive"), desk(cx, "Down"));
    app.read_with(cx, |a, _| {
        assert!(!a.desks[quest].shown && !a.desks[archive].shown);
        assert_eq!(a.desks[quest].status.as_deref(), Some("paused"));
        assert_eq!(a.desks[archive].status.as_deref(), Some("retired"));
        assert!(a.desks[gone].shown);
        match &a.desks[gone].reach {
            Reach::Away(e) => assert!(e.message.contains("not running"), "{e:?}"),
            _ => panic!("the proxied desk is not away"),
        }
        let on: Vec<String> = a.on().map(|(_, d)| d.name()).collect();
        assert_eq!(on, ["Test", "Down"]);
        assert!(!a.queue().iter().any(|k| k.0 == quest));
    });
    let read = (paused.read(), retired.read());
    let others = main.read();
    app.update(cx, |a, cx| a.refresh_all(cx));
    until(cx, "the others read again", |_| main.read() > others);
    assert_eq!(
        (paused.read(), retired.read()),
        read,
        "off, it is not asked"
    );

    // Turned on, the paused one is read and its asks listed; the choice is
    // kept. Turned off, the proxied one leaves the rail.
    app.update(cx, |a, cx| a.toggle_desk(quest, cx));
    until(cx, "the paused desk read", |cx| {
        app.read_with(cx, |a, _| a.queue().iter().any(|k| k.0 == quest))
    });
    app.update(cx, |a, cx| a.toggle_desk(gone, cx));
    app.read_with(cx, |a, _| {
        let on: Vec<String> = a.on().map(|(_, d)| d.name()).collect();
        assert_eq!(on, ["Test", "Quest"]);
    });
    // The settings are written a moment after the last change.
    cx.executor().advance_clock(Duration::from_secs(5));
    until(cx, "the choices kept", |_| {
        std::fs::read_to_string(dir.join("desk.json")).is_ok_and(|kept| {
            kept.contains(&format!("\"{}\": true", paused.url))
                && kept.contains(&format!("\"{}\": false", down.url))
        })
    });
    std::fs::remove_dir_all(&dir).unwrap();
}

/// An ask of `day`, so that a later one is listed over it.
fn asked_on(day: u32, id: &str) -> Value {
    let mut ask = picture_ask(id);
    ask["created_at"] = json!(format!("2026-11-{day}T09:00:00+00:00"));
    ask
}

fn in_front(app: &Entity<DeskApp>, cx: &VisualTestContext) -> (String, String) {
    app.read_with(cx, |a, cx| {
        let id = a.current.as_ref().map(|key| key.1.clone());
        (id.unwrap_or_default(), a.words.read(cx).text.clone())
    })
}

fn is_on(app: &Entity<DeskApp>, cx: &VisualTestContext, name: &str) -> bool {
    app.read_with(cx, |a, _| {
        let desk = a.desks.iter().find(|d| d.name() == name);
        desk.expect("listed").shown
    })
}

/// The node can take its 10 s over the projects, as on a machine under load.
/// Nothing waits for it: the asks are there and take an answer, a desk it said
/// was paused stays off, and what it says at last neither takes the ask he
/// reads from him nor the words he writes (ahjo-a1koh).
#[gpui::test]
fn the_asks_do_not_wait_for_the_node(cx: &mut TestAppContext) {
    let dir = scratch("slow-node");
    let first = FakeDesk::start(vec![]);
    let lamps = first.beside("Lamps", "/p/lamps", vec![asked_on(10, "L1")]);
    let boats = first.beside("Boats", "/p/boats", vec![asked_on(20, "B1")]);
    let server = first.url.rsplit_once('/').unwrap().0;
    let node = FakeNode::start(&[]);
    let says = |paused: &str| {
        let mut node = node.state.lock().unwrap();
        node.statuses = vec![(paused.into(), "paused".into())];
        node.holds_projects = false;
    };
    let holds = || node.state.lock().unwrap().holds_projects = true;

    // Never heard from, it leaves every desk on.
    holds();
    {
        let opened = Instant::now();
        let (app, cx) = open_at(vec![Place::parse(server)], Some(&node), &dir, true, cx);
        until(cx, "both asks", |cx| {
            app.read_with(cx, |a, _| a.queue().len() == 2)
        });
        // Well before the Desk gives the node up.
        let took = opened.elapsed();
        assert!(took < Duration::from_secs(5), "{took:?}");
        assert_eq!(in_front(&app, cx).0, "B1", "the newest");
        app.update(cx, |a, cx| a.open(Some(a.queue()[1].clone()), cx));
        cx.run_until_parked();
        cx.simulate_input("Moss");
        press(cx, "ctrl-enter");
        let undo = Duration::from_millis(ahjo_app_desk::tokens::UNDO_MS);
        cx.executor().advance_clock(undo);
        until(cx, "the answer", |_| lamps.took("ask_answer"));
        says("/p/boats");
        app.update(cx, |a, cx| a.open(None, cx));
        until(cx, "the paused desk off", |cx| !is_on(&app, cx, "Boats"));
    }

    // Started again, the paused desk is off from the first.
    holds();
    lamps.state.lock().unwrap().asks = vec![asked_on(10, "L2")];
    let read = boats.read();
    let (app, cx) = open_at(vec![Place::parse(server)], Some(&node), &dir, true, cx);
    until(cx, "the lamps' new ask", |cx| in_front(&app, cx).0 == "L2");
    assert!(!is_on(&app, cx, "Boats"));
    assert_eq!(boats.read(), read);

    // He reads the one in front as the node says the other project goes on,
    // and this one is paused.
    says("/p/lamps");
    until(cx, "the boats' ask", |cx| {
        app.read_with(cx, |a, _| a.queue().len() == 2)
    });
    // It was there as kept on disk; what its desk says comes after.
    until(cx, "the boats read", |_| boats.read() > read);
    settled(cx);
    assert_eq!(in_front(&app, cx).0, "L2");
    assert!(is_on(&app, cx, "Lamps"), "he reads an ask of it");
    cx.run_until_parked();
    cx.simulate_input("Moss, as");
    assert_eq!(in_front(&app, cx), ("L2".into(), "Moss, as".into()));
    let _ = std::fs::remove_dir_all(dir);
}

/// Words begun in the ask that opened by itself stay under his hands when a
/// newer one comes.
#[gpui::test]
fn a_newer_ask_leaves_the_one_he_writes_in_front(cx: &mut TestAppContext) {
    let dir = scratch("newer-ask");
    let desk = FakeDesk::start(vec![asked_on(10, "A1")]);
    let (app, cx) = open(&desk, &dir, cx);
    cx.run_until_parked();
    cx.simulate_input("Em");
    desk.state.lock().unwrap().asks.push(asked_on(20, "A2"));
    app.update(cx, |a, cx| a.refresh_all(cx));
    until(cx, "the newer", |cx| {
        app.read_with(cx, |a, _| a.queue().len() == 2)
    });
    cx.run_until_parked();
    cx.simulate_input("ber");
    assert_eq!(in_front(&app, cx), ("A1".into(), "Ember".into()));
    let _ = std::fs::remove_dir_all(dir);
}

/// Time for what was asked to come back.
fn settled(cx: &mut VisualTestContext) {
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(10));
        cx.run_until_parked();
    }
}

/// A node that does not say which projects are paused hides none of them, not
/// even one that was paused before: it is asked again until it says.
#[gpui::test]
fn a_node_that_does_not_say_hides_nothing_and_is_asked_again(cx: &mut TestAppContext) {
    let dir = scratch("node-again");
    let paused = r#"{"/p/boats":"paused"}"#;
    std::fs::write(dir.join("desk-statuses.json"), paused).unwrap();
    let first = FakeDesk::start(vec![]);
    first.beside("Lamps", "/p/lamps", vec![asked_on(10, "L1")]);
    first.beside("Boats", "/p/boats", vec![asked_on(20, "B1")]);
    let server = first.url.rsplit_once('/').unwrap().0;
    let node = FakeNode::start(&[]);
    node.state.lock().unwrap().fails_projects = true;
    let (app, cx) = open_at(vec![Place::parse(server)], Some(&node), &dir, true, cx);
    until(cx, "both asks", |cx| {
        app.read_with(cx, |a, _| a.queue().len() == 2)
    });

    {
        let mut node = node.state.lock().unwrap();
        node.fails_projects = false;
        node.statuses = vec![("/p/boats".into(), "paused".into())];
    }
    app.update(cx, |a, cx| {
        let lamps = a.queue().into_iter().find(|key| key.1 == "L1");
        a.open(lamps, cx);
    });
    let again = Duration::from_millis(ahjo_app_desk::tokens::NODE_AGAIN_MS);
    cx.executor().advance_clock(again);
    until(cx, "the paused desk off", |cx| !is_on(&app, cx, "Boats"));
    let _ = std::fs::remove_dir_all(dir);
}

/// He writes in the boats' ask as the node says their project is paused.
fn writing_as_it_is_paused<'a>(
    dir: &std::path::Path,
    lamps: &FakeDesk,
    boats: &FakeDesk,
    cx: &'a mut TestAppContext,
) -> (Entity<DeskApp>, &'a mut VisualTestContext) {
    let node = FakeNode::start(&[]);
    {
        let mut node = node.state.lock().unwrap();
        node.statuses = vec![("/p/boats".into(), "paused".into())];
        node.holds_projects = true;
    }
    let server = lamps.url.rsplit_once('/').unwrap().0;
    let (app, cx) = open_at(vec![Place::parse(server)], Some(&node), dir, true, cx);
    until(cx, "the asks", |cx| {
        app.read_with(cx, |a, _| a.queue().len() == 2)
    });
    assert_eq!(in_front(&app, cx).0, "B1");
    cx.run_until_parked();
    cx.simulate_input("Ember");
    node.state.lock().unwrap().holds_projects = false;
    until(cx, "what the node says", |cx| {
        app.read_with(cx, |a, _| a.desks.iter().any(|d| d.status.is_some()))
    });
    assert!(is_on(&app, cx, "Boats") && boats.read() > 0);
    (app, cx)
}

/// A desk found paused as he writes in an ask of it stays on: the ask he
/// dropped and took back keeps the front and his words.
#[gpui::test]
fn a_drop_taken_back_on_a_desk_found_paused_keeps_his_words(cx: &mut TestAppContext) {
    let dir = scratch("paused-undo");
    let first = FakeDesk::start(vec![]);
    let lamps = first.beside("Lamps", "/p/lamps", vec![asked_on(10, "L1")]);
    let boats = first.beside("Boats", "/p/boats", vec![asked_on(20, "B1")]);
    let (app, cx) = writing_as_it_is_paused(&dir, &lamps, &boats, cx);
    app.update(cx, |a, cx| a.drop_ask(cx));
    cx.run_until_parked();
    assert_eq!(in_front(&app, cx).0, "L1");
    app.update(cx, |a, cx| a.undo_answer(cx));
    cx.run_until_parked();
    cx.simulate_input(" and");
    lamps.state.lock().unwrap().asks.push(asked_on(25, "L2"));
    app.update(cx, |a, cx| a.refresh_all(cx));
    until(cx, "the newer ask", |cx| {
        app.read_with(cx, |a, _| a.queue().iter().any(|key| key.1 == "L2"))
    });
    settled(cx);
    cx.simulate_input(" moss");
    assert_eq!(in_front(&app, cx), ("B1".into(), "Ember and moss".into()));
    let _ = std::fs::remove_dir_all(dir);
}

/// An answer the desk refused stays in the list and says why, on a desk found
/// paused meanwhile too.
#[gpui::test]
fn a_refused_answer_on_a_desk_found_paused_stays_listed(cx: &mut TestAppContext) {
    let dir = scratch("paused-refused");
    let first = FakeDesk::start(vec![]);
    let lamps = first.beside("Lamps", "/p/lamps", vec![asked_on(10, "L1")]);
    let boats = first.beside("Boats", "/p/boats", vec![asked_on(20, "B1")]);
    let (app, cx) = writing_as_it_is_paused(&dir, &lamps, &boats, cx);
    boats.state.lock().unwrap().refuse = true;
    press(cx, "ctrl-enter");
    assert_eq!(in_front(&app, cx).0, "L1");
    let undo = Duration::from_millis(ahjo_app_desk::tokens::UNDO_MS);
    cx.executor().advance_clock(undo);
    until(cx, "why it was refused", |cx| {
        cx.run_until_parked();
        cx.debug_bounds("refused").is_some()
    });
    app.read_with(cx, |a, _| {
        assert!(a.queue().iter().any(|key| key.1 == "B1"));
    });
    let _ = std::fs::remove_dir_all(dir);
}
