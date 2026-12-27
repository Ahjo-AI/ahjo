//! Journeys along the timeline, against a brain of the test's own whose
//! history was made up.

use super::*;
use crate::app::journey::{gone, open, shown};
use crate::brain::made::Made;
use crate::history::iso;
use ahjo_testkit::app::{bounds, click, until};
use gpui::{Modifiers, TestAppContext, VisualTestContext};

/// The day `ago` days before today.
pub(in crate::app::slider) fn day(ago: Day) -> Day {
    clock().1 - ago
}

pub(in crate::app::slider) fn on(ago: Day) -> String {
    iso(day(ago))
}

const DESK: &str = "---\nkind: note\norigin: desk\n---\n# Which rope\n\nHemp.\n";

/// A brain begun forty days ago. On the last seven Tides was changed twice,
/// Kelp made, Knots deleted, and Desk wrote a record.
pub(in crate::app::slider) fn worked_on() -> Made {
    let made = Made::of_day(
        &on(40),
        &[
            ("sea/tides.md", "# Tides\n\nTwice a day.\n"),
            ("sea/knots.md", "# Knots\n\nBowline.\n"),
            ("wood/birch.md", "# Birch\n\nBends.\n"),
        ],
    );
    let put = |ago, path: &str, text: &str, message: &str| {
        made.put_on(&on(ago), path, text, message);
    };
    put(20, "wood/birch.md", "# Birch\n\nBends well.\n", "Birch");
    put(5, "sea/tides.md", "# Tides\n\nThrice a day.\n", "Tides");
    put(
        4,
        "sea/tides.md",
        "# Tides\n\nFour times a day.\n",
        "Tides\n\nCo-Authored-By: Alder <alder@example.invalid>",
    );
    put(3, "sea/kelp.md", "# Kelp\n\nGrows fast.\n", "Kelp");
    put(3, "evidence/rope.md", DESK, "Record");
    made.take_on(&on(2), "sea/knots.md");
    made
}

/// What the timeline has, once there is one.
pub(in crate::app::slider) fn with<R>(
    app: &Entity<BrainApp>,
    cx: &mut VisualTestContext,
    read: impl FnOnce(&Slider) -> R,
) -> R {
    app.read_with(cx, |a, _| read(a.slider().expect("the timeline is open")))
}

fn range(app: &Entity<BrainApp>, cx: &mut VisualTestContext) -> (Day, Day) {
    let today = day(0);
    with(app, cx, |s| (today - s.range.from, today - s.range.to))
}

pub(in crate::app::slider) fn list(app: &Entity<BrainApp>, cx: &mut VisualTestContext) -> Rc<List> {
    with(app, cx, |s| s.list.clone())
}

pub(in crate::app::slider) fn titles(rows: &[Row]) -> Vec<&str> {
    rows.iter().map(|row| row.title.as_str()).collect()
}

/// The pages lit in the sky.
fn lit(app: &Entity<BrainApp>, cx: &mut VisualTestContext) -> Vec<String> {
    app.read_with(cx, |a, _| {
        let data = a.data.as_ref().unwrap();
        let warmth = a.slider().unwrap().lit(data).warmth;
        let pages = data.corpus.pages.iter().zip(warmth);
        let lit = pages.filter(|(_, warmth)| *warmth > 0.5);
        let mut lit: Vec<_> = lit.map(|(page, _)| page.title.clone()).collect();
        lit.sort();
        lit
    })
}

/// The changes of the days chosen have been counted; the wait before they
/// are asked for is on the test's clock.
pub(in crate::app::slider) fn counted(app: &Entity<BrainApp>, cx: &mut VisualTestContext) {
    until(cx, "the changes counted", |cx| {
        rest(cx);
        with(app, cx, |s| s.told.is_some())
    });
}

pub(in crate::app::slider) fn rest(cx: &mut VisualTestContext) {
    let wait = std::time::Duration::from_millis(motion::SEARCH_WAIT);
    cx.executor().advance_clock(wait);
}

pub(in crate::app::slider) fn open_days(app: &Entity<BrainApp>, cx: &mut VisualTestContext) {
    click(cx, "days");
    shown(cx, "timeline-strip");
    until(cx, "the days", |cx| {
        app.read_with(cx, |a, _| a.slider().is_some())
    });
}

/// Where the middle of the day `ago` days before today is on the strip.
fn at(app: &Entity<BrainApp>, ago: Day, cx: &mut VisualTestContext) -> gpui::Point<Pixels> {
    let strip = with(app, cx, |s| s.strip());
    let plot = bounds(cx, "timeline-strip").unwrap();
    let x = strip.x_of(plot, day(ago)) + strip.day_width(plot) / 2.;
    point(x, plot.center().y)
}

/// The sky comes first and alone. The days chosen then light it and are
/// listed as the hand moves an end, before the brain is asked, and what it
/// says of days since left does not count.
#[gpui::test]
fn the_sky_and_the_list_follow_the_hand(cx: &mut TestAppContext) {
    let made = worked_on();
    let server = made.serve();
    let (app, cx) = open((&made, &server.url), 1600., None, cx);
    for part in ["timeline", "changed", "play"] {
        assert!(bounds(cx, part).is_none(), "{part} before it is asked for");
    }
    open_days(&app, cx);
    assert_eq!(range(&app, cx), (6, 0), "it opens on the last week");
    counted(&app, cx);
    let told = list(&app, cx);
    assert_eq!(titles(&told.pages), ["Tides", "Kelp", "Knots"]);
    assert_eq!(titles(&told.desk), ["Which rope"], "counted apart");
    let changes: Vec<_> = told.pages.iter().map(|row| row.changes).collect();
    assert_eq!(changes, [Some(2), Some(1), Some(1)]);
    assert!(told.pages[2].is_deleted && told.pages[2].page.is_none());
    assert_eq!(lit(&app, cx), ["Kelp", "Tides", "Which rope"]);

    // The first end, dragged from the edge of its day to three weeks back.
    let none = Modifiers::none();
    let half = {
        let strip = with(&app, cx, |s| s.strip());
        strip.day_width(bounds(cx, "timeline-strip").unwrap()) / 2.
    };
    let (from, to) = (at(&app, 6, cx), at(&app, 21, cx));
    let edge = |p: gpui::Point<Pixels>| point(p.x - half, p.y);
    cx.simulate_mouse_move(edge(from), None, none);
    cx.simulate_mouse_down(edge(from), MouseButton::Left, none);
    cx.simulate_mouse_move(edge(to), MouseButton::Left, none);
    assert_eq!(range(&app, cx), (21, 0));
    assert!(with(&app, cx, |s| s.told.is_none()), "not asked yet");
    let now = list(&app, cx);
    assert_eq!(titles(&now.pages), ["Tides", "Birch", "Kelp", "knots"]);
    assert_eq!(titles(&now.desk), ["Which rope"]);
    assert!(lit(&app, cx).contains(&"Birch".to_string()));

    // Asked of these days, and then other days are chosen.
    rest(cx);
    let to = at(&app, 3, cx);
    cx.simulate_mouse_move(edge(to), MouseButton::Left, none);
    cx.simulate_mouse_up(edge(to), MouseButton::Left, none);
    assert_eq!(range(&app, cx), (3, 0));
    counted(&app, cx);
    let told = list(&app, cx);
    assert_eq!(titles(&told.pages), ["Kelp", "Knots"]);
    let span = with(&app, cx, |s| {
        s.told.as_ref().unwrap().as_ref().unwrap().span.clone()
    });
    assert_eq!(span.from, Some(on(3)));
}

/// An answer that comes once other days are chosen is not shown as theirs.
#[gpui::test]
fn an_answer_for_days_left_is_not_shown(cx: &mut TestAppContext) {
    let made = worked_on();
    let server = made.serve();
    let (app, cx) = open((&made, &server.url), 1600., None, cx);
    open_days(&app, cx);
    counted(&app, cx);
    let (asked, told) = with(&app, cx, |s| {
        (s.asked, s.told.clone().unwrap().expect("counted"))
    });
    cx.simulate_keystrokes("shift-right shift-right shift-right shift-right");
    let now = list(&app, cx);
    app.update(cx, |a, cx| a.span_came(asked, Ok(Told::Days(told)), cx));
    assert!(with(&app, cx, |s| s.told.is_none()));
    assert_eq!(list(&app, cx), now);
}

/// The arrows move the days' ends as in Issues, Escape lets go of one thing
/// at a time, and the days nothing was done say so.
#[gpui::test]
fn the_keys_move_the_ends_and_escape_steps_back(cx: &mut TestAppContext) {
    let made = worked_on();
    let server = made.serve();
    let (app, cx) = open((&made, &server.url), 1600., None, cx);
    cx.simulate_keystrokes("ctrl-r");
    shown(cx, "timeline-strip");
    until(cx, "the list", |cx| bounds(cx, "changed").is_some());
    cx.simulate_keystrokes("left left shift-left");
    assert_eq!(range(&app, cx), (7, 2));
    counted(&app, cx);
    // Rows are walked and opened with the keys too.
    cx.simulate_keystrokes("down enter");
    until(cx, "what changed", |cx| {
        rest(cx);
        bounds(cx, "old-and-new").is_some()
    });
    cx.simulate_keystrokes("escape");
    gone(cx, "what-became");
    shown(cx, "changed");

    // Ten days ago nothing was done.
    app.update(cx, |a, cx| {
        a.choose_days(Some(Range::between(day(12), day(10))), cx)
    });
    counted(&app, cx);
    assert_eq!(*list(&app, cx), List::default());
    assert!(lit(&app, cx).is_empty());

    cx.simulate_keystrokes("escape");
    gone(cx, "timeline");
    gone(cx, "changed");
}

/// A page opens on its old and new words and who changed it, and from there
/// as it is; closing that comes back to the days.
#[gpui::test]
fn a_page_opens_on_what_changed_in_it(cx: &mut TestAppContext) {
    let made = worked_on();
    let server = made.serve();
    let (app, cx) = open((&made, &server.url), 1600., None, cx);
    open_days(&app, cx);
    counted(&app, cx);
    let open_row = |cx: &mut VisualTestContext, row: &str| {
        click(cx, row);
        until(cx, "what changed", |cx| {
            rest(cx);
            with(&app, cx, |s| {
                s.opened.as_ref().is_some_and(|it| it.change.is_some())
            })
        });
        with(&app, cx, |s| {
            let change = s.opened.as_ref().unwrap().change.clone();
            change.unwrap().expect("it was read")
        })
    };
    let lines = |change: &Change| {
        let rows = change
            .words
            .as_ref()
            .map(|it| it.rows())
            .unwrap_or_default();
        let text = rows.iter().map(|row| (row.sign, row.text.clone()));
        text.filter(|(_, text)| !text.is_empty())
            .collect::<Vec<_>>()
    };
    use ahjo_app_kit::widgets::merge::Sign::{Came, Gone, Plain};
    let tides = open_row(cx, "changed-0");
    assert_eq!(
        tides.says,
        [
            "Changed 2 times.",
            "Changed by Alder once, as the change itself says. Who made the other change was not recorded."
        ]
    );
    let heading = (Plain, "# Tides".to_owned());
    assert_eq!(
        lines(&tides),
        [
            heading,
            (Gone, "Twice a day.".into()),
            (Came, "Four times a day.".into())
        ]
    );

    click(cx, "read-page");
    until(cx, "the page", |cx| {
        app.read_with(cx, |a, _| a.reading.is_some())
    });
    cx.simulate_keystrokes("escape");
    until(cx, "the days again", |cx| {
        app.read_with(cx, |a, _| a.reading.is_none())
    });
    shown(cx, "old-and-new");
    click(cx, "back-to-days");

    let kelp = open_row(cx, "changed-1");
    let made_on = history::day_words(day(3), day(0));
    assert_eq!(kelp.says[0], format!("Made on {made_on}."));
    assert_eq!(kelp.says[1], "Who changed it was not recorded.");
    assert!(lines(&kelp).iter().all(|(sign, _)| *sign == Came));
    click(cx, "back-to-days");

    let knots = open_row(cx, "changed-2");
    let gone_on = history::day_words(day(2), day(0));
    assert_eq!(knots.says[0], format!("Deleted on {gone_on}."));
    assert!(lines(&knots).iter().all(|(sign, _)| *sign == Gone));
    assert!(bounds(cx, "read-page").is_none(), "there is none to read");
}

/// Play lights the chosen days one after another, the days nothing was done
/// left out, and gives the days chosen back at the end.
#[gpui::test]
fn play_plays_the_days(cx: &mut TestAppContext) {
    let made = worked_on();
    let server = made.serve();
    let (app, cx) = open((&made, &server.url), 1600., None, cx);
    open_days(&app, cx);
    counted(&app, cx);
    click(cx, "play");
    let playing = |app: &Entity<BrainApp>, cx: &mut VisualTestContext| {
        with(app, cx, |s| s.playing.as_ref().map(|it| it.day()))
    };
    let mut seen = vec![];
    until(cx, "the days played", |cx| {
        match playing(&app, cx) {
            Some(Some(day)) if seen.last() != Some(&day) => seen.push(day),
            _ => {}
        }
        playing(&app, cx).is_none()
    });
    assert_eq!(seen, [day(5), day(4), day(3), day(2)]);
    assert_eq!(range(&app, cx), (6, 0));

    cx.simulate_keystrokes("space");
    assert!(playing(&app, cx).is_some());
    cx.simulate_keystrokes("space");
    assert!(with(&app, cx, |s| s
        .playing
        .as_ref()
        .unwrap()
        .since
        .is_none()));
    cx.simulate_keystrokes("left");
    assert!(playing(&app, cx).is_none(), "other days are chosen");
}

/// A brain of one day has that day; letting go of it keeps it.
#[gpui::test]
fn a_brain_of_one_day_has_one(cx: &mut TestAppContext) {
    let made = Made::of_day(&on(0), &[("sea/tides.md", "# Tides\n")]);
    let server = made.serve();
    let (app, cx) = open((&made, &server.url), 1600., None, cx);
    open_days(&app, cx);
    assert_eq!(range(&app, cx), (0, 0));
    counted(&app, cx);
    assert_eq!(titles(&list(&app, cx).pages), ["Tides"]);
    assert!(bounds(cx, "play").is_none());
    cx.simulate_keystrokes("left shift-right");
    click(cx, "timeline-strip");
    assert_eq!(range(&app, cx), (0, 0));
}

/// A brain read through Swarm's node has its days and what was worked on;
/// that its changes are not told is said, and a page opens as it is.
#[gpui::test]
fn a_server_from_before_spans_still_has_days(cx: &mut TestAppContext) {
    let made = worked_on();
    let served = made.serve_as_before();
    let (app, cx) = open((&made, &served.url), 1600., None, cx);
    open_days(&app, cx);
    counted(&app, cx);
    shown(cx, "changes-older");
    let list = list(&app, cx);
    assert_eq!(titles(&list.pages), ["Tides", "Kelp"]);
    assert_eq!(titles(&list.desk), ["Which rope"]);
    assert_eq!(list.pages[0].changes, None);
    click(cx, "changed-0");
    until(cx, "the page", |cx| {
        app.read_with(cx, |a, _| a.reading.is_some())
    });
}

/// A brain that stops answering is said to have; the days stay and answer,
/// and it can be asked again.
#[gpui::test]
fn changes_that_do_not_come_can_be_asked_for_again(cx: &mut TestAppContext) {
    let made = worked_on();
    let server = made.serve();
    let (app, cx) = open((&made, &server.url), 1600., None, cx);
    open_days(&app, cx);
    counted(&app, cx);
    drop(server);
    cx.simulate_keystrokes("shift-left");
    counted(&app, cx);
    shown(cx, "changes-failed");
    assert_eq!(titles(&list(&app, cx).pages).len(), 3);
    let _server = made.serve();
    until(cx, "the changes", |cx| {
        // It answers again a moment after it is started.
        if bounds(cx, "changes-again").is_some() {
            click(cx, "changes-again");
        }
        rest(cx);
        with(&app, cx, |s| matches!(s.told, Some(Ok(_))))
    });
    assert_eq!(list(&app, cx).pages[0].changes, Some(2));
}

/// How long ago the strip's first day and last day are.
fn in_sight(app: &Entity<BrainApp>, cx: &mut VisualTestContext) -> (Day, Day) {
    let strip = with(app, cx, |s| s.strip());
    (day(0) - strip.first, day(0) - strip.last())
}

/// The strip shows eight weeks. Turned, it leaves the days chosen as they
/// are; a key that moves an end of them brings it along; let go, the days
/// are those it shows.
#[gpui::test]
fn the_strip_shows_eight_weeks_and_turns(cx: &mut TestAppContext) {
    let made = Made::of_day(&on(100), &[("sea/tides.md", "# Tides\n")]);
    made.put_on(&on(70), "sea/kelp.md", "# Kelp\n", "Kelp");
    made.put_on(&on(1), "sea/tides.md", "# Tides\n\nTwice.\n", "Tides");
    let server = made.serve();
    let (app, cx) = open((&made, &server.url), 1600., None, cx);
    open_days(&app, cx);
    assert_eq!(in_sight(&app, cx), (55, 0));
    assert!(bounds(cx, "later").is_none(), "nothing is later than today");
    click(cx, "earlier");
    assert_eq!(in_sight(&app, cx), (83, 28));
    shown(cx, "later");
    click(cx, "earlier");
    assert_eq!(in_sight(&app, cx), (100, 45), "no further than there is");
    gone(cx, "earlier");
    assert_eq!(range(&app, cx), (6, 0), "the days chosen are the same");

    // Both ends are out of sight: the one moved comes back.
    cx.simulate_keystrokes("left");
    assert_eq!((range(&app, cx), in_sight(&app, cx)), ((6, 1), (56, 1)));
    let far = Range::between(day(80), day(1));
    app.update(cx, |a, cx| a.choose_days(Some(far), cx));
    cx.simulate_keystrokes("shift-left");
    assert_eq!((range(&app, cx), in_sight(&app, cx)), ((81, 1), (81, 26)));

    // A click on the one day chosen lets it go.
    let one = at(&app, 40, cx);
    for _ in 0..2 {
        cx.simulate_click(one, Modifiers::none());
    }
    assert_eq!(range(&app, cx), (81, 26));

    // Play goes to a day that is out of sight.
    app.update(cx, |a, cx| a.choose_days(Some(far), cx));
    app.update(cx, |a, cx| a.turn_strip(100, cx));
    assert_eq!(in_sight(&app, cx), (55, 0));
    click(cx, "play");
    assert_eq!(in_sight(&app, cx), (70, 15));
    until(cx, "the second day played", |cx| {
        in_sight(&app, cx) == (56, 1)
    });
}

/// A day of one change is seen beside one of a thousand, and is not as one
/// of none.
#[test]
fn a_day_of_one_change_is_no_empty_day() {
    let high = drawn::heights(&[0, 1, 30, 957]);
    assert!(high[1] >= high[0] * 2., "{high:?}");
    assert!(high[2] > high[1] * 2. && high[3] == d::BARS, "{high:?}");
    assert_eq!(drawn::heights(&[0, 0]), [d::EMPTY; 2]);
}

/// Birch, changed three times on one day, comes after Tides, changed on two
/// days, until the changes are counted.
fn counted_otherwise() -> Made {
    let made = worked_on();
    for i in 0..3 {
        let text = format!("# Birch\n\nBends {i}.\n");
        made.put_on(&on(1), "wood/birch.md", &text, "Birch");
    }
    made
}

/// Once the hand is in the list no row moves, and a click opens the page it
/// was pressed on. Before that, the counts put the most changed first.
#[gpui::test]
fn rows_do_not_move_under_the_hand(cx: &mut TestAppContext) {
    let made = counted_otherwise();
    let server = made.serve();
    let (app, cx) = open((&made, &server.url), 1600., None, cx);
    open_days(&app, cx);
    counted(&app, cx);
    let first = |cx: &mut VisualTestContext| list(&app, cx).pages[0].clone();
    assert_eq!(first(cx).title, "Birch");

    cx.simulate_keystrokes("shift-left");
    assert_eq!(first(cx).title, "Tides", "not counted yet");
    let row = shown(cx, "changed-0").center();
    cx.simulate_mouse_move(row, None, Modifiers::none());
    cx.simulate_mouse_down(row, MouseButton::Left, Modifiers::none());
    counted(&app, cx);
    let tides = first(cx);
    assert_eq!((tides.title.as_str(), tides.changes), ("Tides", Some(2)));
    cx.simulate_mouse_up(row, MouseButton::Left, Modifiers::none());
    let opened = |cx: &mut VisualTestContext| {
        with(&app, cx, |s| s.opened.as_ref().map(|it| it.title.clone()))
    };
    assert_eq!(opened(cx).as_deref(), Some("Tides"));

    // Should rows move all the same, no other page than the one pressed
    // opens.
    cx.simulate_keystrokes("escape");
    shown(cx, "changed-0");
    cx.simulate_mouse_down(row, MouseButton::Left, Modifiers::none());
    app.update(cx, |a, cx| {
        let slider = a.slider_mut().unwrap();
        let mut list = (*slider.list).clone();
        list.pages.reverse();
        slider.list = Rc::new(list);
        cx.notify();
    });
    cx.run_until_parked();
    cx.simulate_mouse_up(row, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert!(opened(cx).is_none_or(|title| title == "Tides"));
}

/// Pointed at before the changes are counted, the list keeps its order until
/// the pointer has left it, to elsewhere or out of the window.
#[gpui::test]
fn the_list_takes_its_order_once_the_pointer_has_left(cx: &mut TestAppContext) {
    let made = counted_otherwise();
    let server = made.serve();
    let (app, cx) = open((&made, &server.url), 1600., None, cx);
    open_days(&app, cx);
    counted(&app, cx);
    for (key, is_out) in [("shift-left", false), ("shift-right", true)] {
        cx.simulate_keystrokes(key);
        let first = |cx: &mut VisualTestContext| list(&app, cx).pages[0].title.clone();
        let rows = [
            shown(cx, "changed-0").center(),
            shown(cx, "changed-1").center(),
        ];
        cx.simulate_mouse_move(rows[0], None, Modifiers::none());
        counted(&app, cx);
        cx.simulate_mouse_move(rows[1], None, Modifiers::none());
        assert_eq!(first(cx), "Tides", "under the hand");
        let sky = point(px(400.), px(300.));
        match is_out {
            true => cx.simulate_event(gpui::MouseExitEvent {
                position: rows[1],
                pressed_button: None,
                modifiers: Modifiers::none(),
            }),
            false => cx.simulate_mouse_move(sky, None, Modifiers::none()),
        }
        assert_eq!(first(cx), "Birch", "out of the window: {is_out}");
    }
}

/// [`worked_on`], with Tides deleted since and Birch moved to its path.
pub(in crate::app::slider) fn birch_in_place_of_tides() -> Made {
    let made = worked_on();
    made.take_on(&on(2), "sea/tides.md");
    let pages = made.pages();
    std::fs::rename(pages.join("wood/birch.md"), pages.join("sea/tides.md")).unwrap();
    let birch = "# Birch\n\nBends well.\n";
    made.put_on(&on(1), "sea/tides.md", birch, "Move birch");
    made
}

/// A page deleted and another moved to its path since are two rows, each
/// with its own changes, and each opens on them.
#[gpui::test]
fn a_page_moved_to_a_deleted_ones_path_is_another(cx: &mut TestAppContext) {
    let made = birch_in_place_of_tides();
    let server = made.serve();
    let (app, cx) = open((&made, &server.url), 1600., None, cx);
    open_days(&app, cx);
    counted(&app, cx);
    for (title, changes, says) in [("Tides", 3, "Deleted on"), ("Birch", 1, "Moved here from")] {
        let rows = list(&app, cx).pages.clone();
        let at = rows.iter().position(|row| row.title == title).expect(title);
        assert_eq!(rows[at].changes, Some(changes), "{title}");
        assert_eq!(rows[at].page.is_some(), title == "Birch");
        click(cx, ["changed-0", "changed-1", "changed-2", "changed-3"][at]);
        until(cx, title, |cx| {
            rest(cx);
            with(&app, cx, |s| {
                s.opened.as_ref().is_some_and(|it| it.change.is_some())
            })
        });
        with(&app, cx, |s| {
            let opened = s.opened.as_ref().unwrap();
            let change = opened.change.as_ref().unwrap().as_ref().unwrap();
            assert_eq!(opened.title, title);
            assert!(change.says[0].starts_with(says), "{:?}", change.says);
        });
        click(cx, "back-to-days");
    }
}

/// Someone changes another page, and the app has read of it.
fn another_page(made: &Made, app: &Entity<BrainApp>, cx: &mut VisualTestContext) {
    made.put_on(&on(0), "wood/ash.md", "# Ash\n", "Ash");
    app.update(cx, |a, cx| a.look_again(cx));
    until(cx, "the brain read again", |cx| {
        if app.read_with(cx, |a, _| a.news.partial.is_some()) {
            cx.executor().advance_clock(STILL_READING);
        }
        with(app, cx, |s| {
            let today = s.history.days.last().unwrap();
            today.pages.contains(&"wood/ash.md".to_owned()) && !s.pages.last().unwrap().is_empty()
        })
    });
}

/// A change elsewhere in the brain leaves the page opened as it was read,
/// and where it was read to.
#[gpui::test]
fn a_refresh_keeps_the_page_and_the_place(cx: &mut TestAppContext) {
    let made = worked_on();
    let lines = |word: &str| -> String {
        (0..150)
            .map(|i| format!("{word} line {i} of it.\n\n"))
            .collect()
    };
    let text = format!("# Tides\n\n{}", lines("New"));
    made.put_on(&on(1), "sea/tides.md", &text, "Tides");
    let server = made.serve();
    let (app, cx) = open((&made, &server.url), 1600., None, cx);
    open_days(&app, cx);
    counted(&app, cx);
    click(cx, "changed-0");
    let change = |cx: &mut VisualTestContext| {
        with(&app, cx, |s| match &s.opened.as_ref().unwrap().change {
            Some(Ok(change)) => Some(change.clone()),
            _ => None,
        })
    };
    until(cx, "what changed", |cx| {
        rest(cx);
        change(cx).is_some()
    });
    cx.simulate_keystrokes("pagedown pagedown");
    cx.run_until_parked();
    let place = |cx: &mut VisualTestContext| {
        with(&app, cx, |s| s.opened.as_ref().unwrap().scroll.offset().y)
    };
    let (read, stood) = (change(cx).unwrap(), place(cx));
    assert!(stood < px(-500.), "{stood:?}");
    let stands = |cx: &mut VisualTestContext| {
        let is_same = change(cx).is_some_and(|it| Rc::ptr_eq(&it, &read));
        assert!(is_same, "the words were taken away");
        assert_eq!(place(cx), stood);
        assert!(with(&app, cx, |s| s.told.is_some()), "so were the counts");
    };
    another_page(&made, &app, cx);
    stands(cx);
    // The new answers come: the same words, and one more page.
    until(cx, "the changes counted again", |cx| {
        rest(cx);
        stands(cx);
        list(&app, cx)
            .pages
            .iter()
            .any(|it| it.changes == Some(1) && it.title == "Ash")
    });
    for _ in 0..20 {
        rest(cx);
        std::thread::sleep(std::time::Duration::from_millis(10));
        stands(cx);
    }

    // Its own words changed: those are shown.
    made.put_on(&on(0), "sea/tides.md", "# Tides\n\nOnce.\n", "Tides");
    app.update(cx, |a, cx| a.look_again(cx));
    until(cx, "the new words", |cx| {
        if app.read_with(cx, |a, _| a.news.partial.is_some()) {
            cx.executor().advance_clock(STILL_READING);
        }
        rest(cx);
        change(cx).is_some_and(|it| *it != *read)
    });
}

/// Play goes on, or stays where it was held, when the brain is read again.
#[gpui::test]
fn a_refresh_lets_play_go_on(cx: &mut TestAppContext) {
    let made = worked_on();
    let server = made.serve();
    let (app, cx) = open((&made, &server.url), 1600., None, cx);
    open_days(&app, cx);
    counted(&app, cx);
    click(cx, "play");
    until(cx, "the third day", |cx| {
        with(&app, cx, |s| {
            s.playing.as_ref().unwrap().day() == Some(day(3))
        })
    });
    cx.simulate_keystrokes("space");
    let lights = lit(&app, cx);
    assert_eq!(lights, ["Kelp", "Tides", "Which rope"]);
    another_page(&made, &app, cx);
    let playing = with(&app, cx, |s| s.playing.as_ref().and_then(Playing::day));
    assert_eq!(playing, Some(day(3)));
    assert_eq!(lit(&app, cx), lights, "found in the sky read again");
}

/// Of many records only those in sight are drawn; the keys go to the last.
#[gpui::test]
fn many_records_are_a_long_list(cx: &mut TestAppContext) {
    let paths: Vec<String> = (0..300)
        .map(|n| format!("evidence/desk/{n:03}.md"))
        .collect();
    let pages: Vec<(&str, &str)> = paths.iter().map(|path| (path.as_str(), DESK)).collect();
    let made = Made::of_day(&on(1), &pages);
    let server = made.serve();
    let (app, cx) = open((&made, &server.url), 1600., None, cx);
    open_days(&app, cx);
    counted(&app, cx);
    click(cx, "desk-records");
    shown(cx, "record-0");
    assert!(bounds(cx, "record-299").is_none(), "drawn out of sight");
    cx.simulate_keystrokes("end");
    shown(cx, "record-299");
    assert!(bounds(cx, "record-0").is_none());
}

/// A record of the desk that was deleted is the desk's, before the changes
/// are counted and after; also one made on the same days.
#[gpui::test]
fn a_deleted_record_is_the_desks(cx: &mut TestAppContext) {
    let made = worked_on();
    let put = |ago, path: &str| made.put_on(&on(ago), path, DESK, "Record");
    put(30, "evidence/desk/kept.md");
    put(30, "evidence/desk/old.md");
    put(3, "evidence/desk/brief.md");
    made.take_on(&on(1), "evidence/desk/old.md");
    made.take_on(&on(1), "evidence/desk/brief.md");
    let server = made.serve();
    let (app, cx) = open((&made, &server.url), 1600., None, cx);
    open_days(&app, cx);
    for when in ["before", "after"] {
        let list = list(&app, cx);
        assert_eq!(
            (list.pages.len(), list.desk.len()),
            (3, 3),
            "{when}: {list:?}"
        );
        counted(&app, cx);
    }
}

/// The days are read again once it is another day, when the timeline is
/// next used; and the changes are counted by the same time zone's days.
#[gpui::test]
fn after_midnight_the_days_are_read_again(cx: &mut TestAppContext) {
    let made = Made::of_day(&on(100), &[("sea/tides.md", "# Tides\n")]);
    made.put_on(&on(2), "sea/tides.md", "# Tides\n\nTwice.\n", "Tides");
    let server = made.serve();
    let (app, cx) = open((&made, &server.url), 1600., None, cx);
    open_days(&app, cx);
    counted(&app, cx);
    // As they were read before midnight.
    app.update(cx, |a, _| {
        let (zone, today) = clock();
        a.days_as_of = Some((zone, today - 1));
        let slider = a.slider_mut().unwrap();
        slider.history.days.pop();
        (slider.today, slider.last) = (today - 1, today - 1);
        slider.range = Range::between(today - 3, today - 1);
    });
    cx.simulate_keystrokes("shift-left");
    until(cx, "the new day", |cx| {
        with(&app, cx, |s| {
            (s.today, s.strip().last()) == (day(0), day(0))
        })
    });
    assert_eq!(range(&app, cx), (4, 1), "the days chosen are the same");

    app.update(cx, |a, cx| {
        let slider = a.slider_mut().unwrap();
        (slider.zone, slider.told) = ("Pacific/Kiritimati".into(), None);
        a.ask_of_days(cx);
    });
    counted(&app, cx);
    let zone = with(&app, cx, |s| match &s.told {
        Some(Ok(told)) => told.span.zone.clone(),
        other => panic!("{other:?}"),
    });
    assert_eq!(zone, "Pacific/Kiritimati");
}
