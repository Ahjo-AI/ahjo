//! Which desks the Desk shows (ahjo-iwt3): a desk whose project is paused
//! or retired in the register is off until he turns it on, and one that is
//! off is never asked anything; a desk whose proxy answers 502 is not
//! running, said in those words, not an error.

mod support;

use ahjo_app_desk::app::Reach;
use gpui::TestAppContext;
use support::*;

#[gpui::test]
fn a_paused_projects_desk_is_off_until_turned_on_and_a_proxied_one_is_not_running(
    cx: &mut TestAppContext,
) {
    let dir = scratch("which-desks");
    let main = FakeDesk::start(vec![picture_ask("A1")]);
    let paused = FakeDesk::start(vec![picture_ask("Q1")]);
    let retired = FakeDesk::start(vec![]);
    let down = FakeDesk::start(vec![]);
    down.state.lock().unwrap().down = true;
    main.state.lock().unwrap().desks = vec![
        paused.listed("Quest", "/p/quest"),
        retired.listed("Archive", "/p/archive"),
        down.listed("Down", "/p/down"),
    ];
    let node = FakeNode::start(&[], &[]);
    node.state.lock().unwrap().statuses = vec![
        ("/p/quest/".into(), "paused".into()),
        ("/p/archive".into(), "retired".into()),
    ];
    let (app, cx) = open_told(&main, &node, &dir, cx);
    let desk = |cx: &mut gpui::VisualTestContext, name: &str| {
        app.read_with(cx, |a, _| {
            a.desks.iter().position(|d| d.place.name == name).unwrap()
        })
    };
    until(cx, "the listed desks settled", |cx| {
        app.read_with(cx, |a, _| {
            a.desks.len() == 4 && a.desks.iter().any(|d| matches!(d.reach, Reach::Away(_)))
        })
    });
    // Paused and retired are off and never read; the proxied one is on and
    // says it is not running.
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
    assert_eq!(
        (paused.read(), retired.read()),
        (0, 0),
        "an off desk is not asked"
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
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(5));
    until(cx, "the choices kept", |_| {
        std::fs::read_to_string(dir.join("desk.json")).is_ok_and(|kept| {
            kept.contains(&format!("\"{}\": true", paused.url))
                && kept.contains(&format!("\"{}\": false", down.url))
        })
    });
    std::fs::remove_dir_all(&dir).unwrap();
}
