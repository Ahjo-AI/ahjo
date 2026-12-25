//! Journeys along the timeline, against a brain of the test's own whose
//! history was made up.

use super::*;
use crate::app::journey::{gone, open, shown};
use crate::brain::made::Made;
use crate::history::iso;
use ahjo_testkit::app::{bounds, click, until};
use gpui::{Modifiers, TestAppContext, VisualTestContext};

/// The day `ago` days before today.
fn day(ago: Day) -> Day {
    history::day(today()) - ago
}

fn on(ago: Day) -> String {
    iso(day(ago))
}

const DESK: &str = "---\nkind: note\norigin: desk\n---\n# Which rope\n\nHemp.\n";

/// A brain begun forty days ago. On the last seven Tides was changed twice,
/// Kelp made, Knots deleted, and Desk wrote a record.
fn worked_on() -> Made {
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
fn with<R>(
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

fn list(app: &Entity<BrainApp>, cx: &mut VisualTestContext) -> Rc<List> {
    with(app, cx, |s| s.list.clone())
}

fn titles(rows: &[Row]) -> Vec<&str> {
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
fn counted(app: &Entity<BrainApp>, cx: &mut VisualTestContext) {
    until(cx, "the changes counted", |cx| {
        rest(cx);
        with(app, cx, |s| s.told.is_some())
    });
}

fn rest(cx: &mut VisualTestContext) {
    let wait = std::time::Duration::from_millis(motion::SEARCH_WAIT);
    cx.executor().advance_clock(wait);
}

fn open_days(app: &Entity<BrainApp>, cx: &mut VisualTestContext) {
    click(cx, "days");
    shown(cx, "timeline-strip");
    until(cx, "the days", |cx| {
        app.read_with(cx, |a, _| a.slider().is_some())
    });
}

/// Where the middle of the day `ago` days before today is on the strip.
fn at(app: &Entity<BrainApp>, ago: Day, cx: &mut VisualTestContext) -> gpui::Point<Pixels> {
    let strip = with(app, cx, |s| s.history.strip());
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
        let strip = with(&app, cx, |s| s.history.strip());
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
            "Changed by Alder once. Who made the other change was not recorded."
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
    // Of forty days, those five, four, three and two days ago.
    assert_eq!(seen, [35, 36, 37, 38]);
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
