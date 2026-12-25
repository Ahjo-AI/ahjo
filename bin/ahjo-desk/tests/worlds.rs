//! Each project is a world (AH51): every desk's open asks stand in one
//! list, the newest first, each row in its project's world; the rail
//! shows one desk's asks alone, and the list can stand by project.

mod support;

use ahjo_app_desk::desk::Order;
use ahjo_app_desk::world::Loop;
use serde_json::Value;
use support::*;

fn at(mut ask: Value, created: &str) -> Value {
    ask["created_at"] = created.into();
    ask
}

fn ids(
    app: &gpui::Entity<ahjo_app_desk::app::DeskApp>,
    cx: &mut gpui::VisualTestContext,
) -> Vec<String> {
    app.read_with(cx, |a, _| a.listed().into_iter().map(|k| k.1).collect())
}

#[gpui::test]
fn every_desk_in_one_list_and_one_desk_alone_on_the_rail(cx: &mut gpui::TestAppContext) {
    let korpi = FakeDesk::in_world(
        "Korpi",
        vec![
            at(picture_ask("KQ1"), "2026-11-23T08:00:00+00:00"),
            at(picture_ask("KQ2"), "2026-11-23T10:00:00+00:00"),
        ],
    );
    let ahjo = FakeDesk::start(vec![at(picture_ask("AH1"), "2026-11-23T09:00:00+00:00")]);
    let dir = scratch("worlds");
    let (app, cx) = open_desks(&[("Korpi", &korpi), ("Ahjo", &ahjo)], &dir, cx);
    until(cx, "both desks", |cx| ids(&app, cx).len() == 3);
    assert_eq!(
        ids(&app, cx),
        ["KQ2", "AH1", "KQ1"],
        "the newest first, across desks"
    );

    // Korpi's world comes with a painting for each place; a desk without
    // one wears the theme, and its type, not installed, leaves the theme's.
    until(cx, "Korpi's paintings", |cx| {
        app.read_with(cx, |a, _| {
            a.world(0).is_some_and(|w| {
                let p = &w.paintings;
                p.tile.is_some()
                    && p.band.is_some()
                    && p.stage.is_some()
                    && p.rows.iter().all(|r| r.is_some())
            })
        })
    });
    app.read_with(cx, |a, _| {
        assert!(a.world(1).is_none());
        assert!(a.world(0).unwrap().display().is_none());
    });
    assert!(
        cx.debug_bounds("world-band").is_some(),
        "KQ2 is in front, in its world"
    );
    // The whole window wears it: its light takes action and focus.
    let (light, own) = app.read_with(cx, |a, _| {
        (a.world(0).unwrap().theme(&a.base).accent, a.base.accent)
    });
    assert_ne!(light, own, "Korpi brings its own light");
    assert_eq!(
        cx.update(|_, cx| ahjo_app_kit::theme::theme(cx).accent),
        light
    );

    click(cx, "rail-desk-1");
    assert_eq!(ids(&app, cx), ["AH1"], "Ahjo's asks alone");
    let front = app.read_with(cx, |a, _| a.current.clone().map(|k| k.1));
    assert_eq!(
        front.as_deref(),
        Some("AH1"),
        "the ask in front was not listed: the first is"
    );
    assert!(
        cx.debug_bounds("world-band").is_none(),
        "Ahjo declares no world"
    );
    assert_ne!(
        cx.update(|_, cx| ahjo_app_kit::theme::theme(cx).accent),
        light,
        "an ask outside a world wears the theme"
    );
    click(cx, "rail-desk-1");
    assert_eq!(ids(&app, cx).len(), 3, "chosen again, every desk's");

    cx.simulate_keystrokes("ctrl-1");
    assert_eq!(ids(&app, cx), ["KQ2", "KQ1"]);
    cx.simulate_keystrokes("ctrl-1");
    assert_eq!(ids(&app, cx).len(), 3, "the same key again, every desk's");
    // Alt and a number is no desk key any more (AH73).
    cx.simulate_keystrokes("alt-1");
    assert_eq!(ids(&app, cx).len(), 3);

    app.update(cx, |a, cx| a.set_order(Order::ByProject, cx));
    cx.run_until_parked();
    assert_eq!(
        ids(&app, cx),
        ["KQ2", "KQ1", "AH1"],
        "each desk's together, the newest first"
    );
    assert!(cx.debug_bounds("group-0").is_some() && cx.debug_bounds("group-1").is_some());
    click(cx, "group-1");
    assert_eq!(
        ids(&app, cx),
        ["AH1"],
        "a project's head shows its asks alone"
    );
}

/// A picture-less ask, as a grill without pictures is.
fn words_ask(id: &str) -> Value {
    let mut ask = picture_ask(id);
    ask["media"] = serde_json::json!([]);
    ask
}

#[gpui::test]
fn the_answer_stays_put_and_a_narrow_window_drops_the_spare_painting(
    cx: &mut gpui::TestAppContext,
) {
    let korpi = FakeDesk::in_world(
        "Korpi",
        vec![
            at(picture_ask("KQ1"), "2026-11-23T10:00:00+00:00"),
            at(words_ask("KQ2"), "2026-11-23T09:00:00+00:00"),
        ],
    );
    let dir = scratch("stays-put");
    let (app, cx) = open_desks(&[("Korpi", &korpi)], &dir, cx);
    cx.simulate_resize(gpui::size(gpui::px(1920.), gpui::px(1080.)));
    until(cx, "Korpi's stage painting", |cx| {
        app.read_with(cx, |a, _| {
            a.world(0).is_some_and(|w| w.paintings.stage.is_some())
        })
    });
    let column = |cx: &mut gpui::VisualTestContext| {
        cx.run_until_parked();
        cx.debug_bounds("answer-column")
            .expect("the answer's column")
    };
    let with_pictures = column(cx);
    let send = cx.debug_bounds("send").expect("Send");
    assert!(cx.debug_bounds("stage-rest").is_none(), "KQ1 has a picture");
    cx.simulate_keystrokes("ctrl-pagedown");
    let front = app.read_with(cx, |a, _| a.current.clone().map(|k| k.1));
    assert_eq!(front.as_deref(), Some("KQ2"));
    assert_eq!(
        column(cx),
        with_pictures,
        "the answer does not move between asks"
    );
    assert_eq!(
        cx.debug_bounds("send").expect("Send"),
        send,
        "nor does the reply"
    );
    assert!(
        cx.debug_bounds("stage-rest").is_some(),
        "nothing to look at: the world's painting where the pictures go"
    );

    // A laptop-narrow window keeps the answer's width and drops the
    // painting first.
    cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(700.)));
    let narrow = column(cx);
    assert!(
        cx.debug_bounds("stage-rest").is_none(),
        "the spare painting goes first"
    );
    cx.simulate_keystrokes("ctrl-pageup");
    assert_eq!(column(cx), narrow, "and still does not move");
}

/// The surface the window wears now, and the one `world` gives.
fn worn(
    app: &gpui::Entity<ahjo_app_desk::app::DeskApp>,
    cx: &mut gpui::VisualTestContext,
) -> (gpui::Hsla, gpui::Hsla, Option<gpui::Hsla>) {
    cx.run_until_parked();
    let now = cx.update(|_, cx| ahjo_app_kit::theme::theme(cx).surface);
    app.read_with(cx, |a, _| {
        let world = a.world(0).map(|w| w.theme(&a.base).surface);
        (now, a.base.surface, world)
    })
}

#[gpui::test]
fn an_empty_window_on_desks_of_one_world_wears_it(cx: &mut gpui::TestAppContext) {
    let korpi = FakeDesk::in_world("Korpi", vec![]);
    let side = FakeDesk::in_world("Korpi", vec![]);
    let dir = scratch("empty-world");
    let (app, cx) = open_quiet(&[("Korpi", &korpi), ("Korpi too", &side)], &dir, cx);
    cx.simulate_resize(gpui::size(gpui::px(1920.), gpui::px(1080.)));
    until(cx, "both worlds and the stage painting", |cx| {
        app.read_with(cx, |a, _| {
            a.world(1).is_some() && a.world(0).is_some_and(|w| w.paintings.stage.is_some())
        })
    });
    let (now, _, world) = worn(&app, cx);
    assert_eq!(
        Some(now),
        world,
        "nothing waiting, and still the world's colours"
    );
    assert!(
        cx.debug_bounds("world-band").is_some(),
        "its name at the head"
    );
    assert!(
        cx.debug_bounds("stage-rest").is_some(),
        "its painting at rest"
    );
}

#[gpui::test]
fn an_empty_window_on_desks_of_several_worlds_wears_the_theme(cx: &mut gpui::TestAppContext) {
    let korpi = FakeDesk::in_world("Korpi", vec![]);
    let ahjo = FakeDesk::start(vec![]);
    let dir = scratch("empty-worlds");
    let (app, cx) = open_quiet(&[("Korpi", &korpi), ("Ahjo", &ahjo)], &dir, cx);
    until(cx, "Korpi's stage painting", |cx| {
        app.read_with(cx, |a, _| {
            a.world(0).is_some_and(|w| w.paintings.stage.is_some())
        })
    });
    let (now, base, _) = worn(&app, cx);
    assert_eq!(now, base, "no one world: the theme chosen");
    assert!(cx.debug_bounds("world-band").is_none());
    assert!(cx.debug_bounds("stage-rest").is_none());
}

/// Lets the clock of a moving stage run until `ok`, as its frames come.
fn moves_until(
    cx: &mut gpui::VisualTestContext,
    what: &str,
    mut ok: impl FnMut(&mut gpui::VisualTestContext) -> bool,
) {
    until(cx, what, |cx| {
        let turn = std::time::Duration::from_millis(50);
        cx.executor().advance_clock(turn);
        cx.run_until_parked();
        ok(cx)
    });
}

/// The stage at rest moves by the clip made for its room while someone is
/// there, and stands still otherwise (ahjo-3ye4).
#[gpui::test]
fn a_worlds_stage_moves_while_someone_is_there(cx: &mut gpui::TestAppContext) {
    let korpi = FakeDesk::in_world("Korpi", vec![words_ask("KQ1")]);
    let korpi = korpi.moves(&["loop", "loop-narrow"]);
    let dir = scratch("moving-stage");
    let (app, cx) = open_desks(&[("Korpi", &korpi)], &dir, cx);
    cx.simulate_resize(gpui::size(gpui::px(1920.), gpui::px(1080.)));
    until(cx, "Korpi's stage painting", |cx| {
        app.read_with(cx, |a, _| {
            a.world(0).is_some_and(|w| w.paintings.stage.is_some())
        }) && cx.debug_bounds("stage-rest").is_some()
    });
    let at = |cx: &mut gpui::VisualTestContext| app.read_with(cx, |a, _| a.stage_at_rest());
    let come = |cx: &mut gpui::VisualTestContext| {
        let stage = centre(cx, "stage-rest");
        cx.simulate_mouse_move(stage, None, gpui::Modifiers::none());
    };
    let is_moving = |cx: &mut gpui::VisualTestContext, which: Loop| {
        at(cx).is_some_and(|(it, frame, moves)| it == which && frame > 2 && moves)
    };
    // Under reduced motion the clip is not even fetched.
    cx.update(|_, cx| cx.set_reduce_motion(true));
    come(cx);
    cx.run_until_parked();
    assert!(!app.read_with(cx, |a, _| a.stage_is_fetched()));
    cx.update(|_, cx| cx.set_reduce_motion(false));

    come(cx);
    moves_until(cx, "the wide clip", |cx| is_moving(cx, Loop::Wide));
    let stands = |cx: &mut gpui::VisualTestContext| at(cx).is_some_and(|(.., moves)| !moves);
    cx.update(|_, cx| cx.set_reduce_motion(true));
    moves_until(cx, "the still under reduced motion", stands);
    cx.update(|_, cx| cx.set_reduce_motion(false));
    come(cx);
    moves_until(cx, "it going on", |cx| is_moving(cx, Loop::Wide));
    // Behind another window it stops at the frame it had.
    cx.deactivate_window();
    moves_until(cx, "it standing still", stands);
    let stood = at(cx);
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    cx.run_until_parked();
    assert_eq!(at(cx), stood);

    cx.update(|window, _| window.activate_window());
    cx.simulate_resize(gpui::size(gpui::px(1600.), gpui::px(1080.)));
    cx.run_until_parked();
    come(cx);
    moves_until(cx, "the narrow clip", |cx| is_moving(cx, Loop::Narrow));
}

/// A clip that did not come is asked for again after a while, not at once
/// (ahjo-3ye4).
#[gpui::test]
fn a_stages_clip_that_did_not_come_is_tried_again_later(cx: &mut gpui::TestAppContext) {
    let korpi = FakeDesk::in_world("Korpi", vec![words_ask("KQ1")]).moves(&["loop"]);
    let broken = ("loop".to_owned(), b"no clip".to_vec());
    korpi.state.lock().unwrap().files.extend([broken]);
    let dir = scratch("stage-again");
    let (app, cx) = open_desks(&[("Korpi", &korpi)], &dir, cx);
    cx.simulate_resize(gpui::size(gpui::px(1920.), gpui::px(1080.)));
    until(cx, "Korpi's stage painting", |cx| {
        app.read_with(cx, |a, _| {
            a.world(0).is_some_and(|w| w.paintings.stage.is_some())
        }) && cx.debug_bounds("stage-rest").is_some()
    });
    let come = |cx: &mut gpui::VisualTestContext| {
        let stage = centre(cx, "stage-rest");
        cx.simulate_mouse_move(stage, None, gpui::Modifiers::none());
        cx.run_until_parked();
    };
    let is_said = |cx: &mut gpui::VisualTestContext| {
        app.read_with(cx, |a, cx| {
            (a.frame.read(cx).status_shown()).is_some_and(|said| said.failure)
        })
    };
    come(cx);
    until(cx, "that it does not play", is_said);
    korpi.state.lock().unwrap().files.clear();
    come(cx);
    assert!(app.read_with(cx, |a, _| a.stage_at_rest().is_none()));
    let again = std::time::Duration::from_secs(ahjo_app_desk::tokens::REST_AGAIN_S);
    cx.executor().advance_clock(again);
    come(cx);
    moves_until(cx, "it moving after all", |cx| {
        app.read_with(cx, |a, _| {
            a.stage_at_rest()
                .is_some_and(|(_, frame, moves)| frame > 2 && moves)
        })
    });
    let _ = std::fs::remove_dir_all(dir);
}

/// A desk without a world shares the list with one that has: its rows and
/// its head read on the ground the window wears, whichever desk's ask is in
/// front and whichever theme is chosen (ahjo-1om0.2).
#[gpui::test]
fn a_desk_without_a_world_reads_beside_one_that_has(cx: &mut gpui::TestAppContext) {
    use ahjo_app_kit::theme::{Direction, contrast, theme};
    let korpi = FakeDesk::in_world("Korpi", vec![picture_ask("KQ1")]);
    let plain = FakeDesk::start(vec![words_ask("AH1")]);
    let dir = scratch("plain-beside-world");
    let (app, cx) = open_desks(&[("Korpi", &korpi), ("Ahjo", &plain)], &dir, cx);
    until(cx, "Korpi's world and both asks", |cx| {
        app.read_with(cx, |a, _| a.world(0).is_some() && a.queue().len() == 2)
    });
    for chosen in Direction::ALL {
        app.update(cx, |a, cx| a.set_theme(Some(chosen), cx));
        for (d, id) in [(0, "KQ1"), (1, "AH1")] {
            app.update(cx, |a, cx| a.open(Some((d, id.into())), cx));
            cx.run_until_parked();
            let worn = cx.update(|_, cx| theme(cx).clone());
            app.read_with(cx, |a, _| {
                let own = a.world(0).unwrap().theme(&a.base).surface;
                assert_eq!(worn.surface == own, d == 0, "{id} in front");
                let rows = a.theme_of(1, &worn);
                for ink in [rows.text, rows.text2] {
                    for ground in [worn.surface, worn.raised] {
                        let reads = contrast(ink, ground);
                        assert!(reads >= 4.5, "{chosen:?}, {id} in front: {reads}");
                    }
                }
                assert_eq!(rows.ty.display, a.base.ty.display, "in its own face");
            });
        }
    }
}
