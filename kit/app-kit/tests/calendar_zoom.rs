//! The calendar's zoom: Ctrl+wheel over the week makes every hour taller
//! by the same, from the day fitted to the room up to its most, and keeps
//! the time under the pointer there. A press and a drop at a named time
//! still mean that time at any zoom, and zooming changes nothing that is
//! placed. The time scale never bends (areas/scheduled/README.md).

use std::cell::RefCell;
use std::rc::Rc;

use ahjo_app_kit::theme::{Theme, calendar as m};
use ahjo_app_kit::widgets::calendar::{Calendar, Days, Frame, Item, Moving, Placed};
use gpui::{
    Modifiers, MouseButton, Pixels, Point, ScrollDelta, ScrollEvent, TestAppContext,
    VisualTestContext, Window, div, point, prelude::*, px, size,
};
use jiff::Zoned;
use jiff::civil::{Date, date, time};

/// Monday 30 November 2026, a week in Helsinki.
fn first() -> Date {
    date(2026, 11, 30)
}

fn zone() -> jiff::tz::TimeZone {
    jiff::tz::TimeZone::get("Europe/Helsinki").unwrap()
}

/// What the week answered: a press's slot, or a drop's thing and slot.
#[derive(Debug, PartialEq)]
enum Heard {
    Slot(Zoned),
    Moved(&'static str, Zoned),
    SlotMenu(Zoned),
    DayMenu(Zoned),
}

/// A week with one thing on Monday at 07:00 for half an hour, which moves.
struct Week {
    calendar: Calendar,
    heard: Rc<RefCell<Vec<Heard>>>,
}

impl Render for Week {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = ahjo_app_kit::theme::theme(cx);
        let days = Days::new(first(), 7, zone());
        let (slots, moves) = (self.heard.clone(), self.heard.clone());
        let (slot_menus, day_menus) = (self.heard.clone(), self.heard.clone());
        let item = Item {
            placed: Placed {
                key: "standup",
                day: 0,
                top: 7. / 24.,
                height: 0.5 / 24.,
                column: 0,
                columns: 1,
                continued_before: false,
                continued_after: false,
            },
            element: div()
                .debug_selector(|| "standup".into())
                .size_full()
                .into_any_element(),
            moves: Some(Moving {
                key: "standup",
                name: "Standup".into(),
                minutes: 30,
            }),
        };
        let now = days
            .start_of(0)
            .checked_sub(jiff::SignedDuration::from_hours(24));
        div().size_full().child(self.calendar.days(
            t,
            Frame {
                id: "week".into(),
                days,
                now: now.unwrap(),
                items: vec![item],
                bands: vec![],
                on_slot: Some(Rc::new(move |at, _, _, _| {
                    slots.borrow_mut().push(Heard::Slot(at))
                })),
                on_slot_menu: Some(Rc::new(move |at, _, _, _| {
                    slot_menus.borrow_mut().push(Heard::SlotMenu(at.unwrap()))
                })),
                on_day_menu: Some(Rc::new(move |day, _, _, _| {
                    day_menus.borrow_mut().push(Heard::DayMenu(day.unwrap()))
                })),
                on_move: Some(Rc::new(move |key: &&'static str, at, _, _| {
                    moves
                        .borrow_mut()
                        .push(Heard::Moved(key, at.instant().unwrap()))
                })),
                step: 15,
            },
        ))
    }
}

/// Where each hour's rule is drawn, top to bottom.
fn rules(cx: &mut VisualTestContext) -> Vec<f32> {
    // Drawn once more: the room the hours were measured in this frame is
    // the one the next frame sizes them by.
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    (1..24)
        .map(|h| {
            let selector: &'static str = Box::leak(format!("calendar-rule-{h}").into_boxed_str());
            f32::from(cx.debug_bounds(selector).expect("a rule").origin.y)
        })
        .collect()
}

/// The height of an hour, after checking every hour has the same: each
/// rule where an even scale puts it, within the half pixel layout rounds to.
fn even_hour(cx: &mut VisualTestContext) -> f32 {
    let at = rules(cx);
    let hour = (at[22] - at[0]) / 22.;
    for (i, y) in at.iter().enumerate() {
        assert!(
            (y - (at[0] + i as f32 * hour)).abs() <= 0.5,
            "every hour the same height: {at:?}"
        );
    }
    hour
}

/// A point on Monday's column at `h:mm` as the rules now stand.
fn at_time(cx: &mut VisualTestContext, h: usize, min: f32) -> Point<Pixels> {
    let at = rules(cx);
    let hour = at[1] - at[0];
    let top = at[h - 1] + hour * min / 60.;
    let standup = cx.debug_bounds("standup").expect("the thing");
    point(standup.center().x, px(top))
}

fn ctrl_wheel(cx: &mut VisualTestContext, at: Point<Pixels>, notches: f32) {
    cx.simulate_event(ScrollEvent {
        position: at,
        delta: ScrollDelta::Lines(point(0., 3. * notches)),
        modifiers: Modifiers {
            control: true,
            ..Default::default()
        },
        ..Default::default()
    });
    cx.run_until_parked();
}

fn monday(h: i8, min: i8) -> Zoned {
    first()
        .to_datetime(time(h, min, 0, 0))
        .to_zoned(zone())
        .unwrap()
}

#[gpui::test]
fn ctrl_wheel_zooms_the_hours_evenly_about_the_pointer(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(Theme::default()));
    let heard = Rc::new(RefCell::new(vec![]));
    let calendar = Calendar::new();
    let week = Week {
        calendar: calendar.clone(),
        heard: heard.clone(),
    };
    let (_, cx) = cx.add_window_view(move |_, _| week);
    cx.simulate_resize(size(px(900.), px(700.)));
    let fitted = even_hour(cx);
    assert!((fitted - calendar.hour()).abs() < 0.01, "{fitted}");

    // A press at 08:15 is 08:15.
    let pointer = at_time(cx, 8, 20.);
    cx.simulate_click(pointer, Modifiers::none());
    assert_eq!(*heard.borrow(), [Heard::Slot(monday(8, 15))]);

    // Two notches in: every hour grows by the same, and 08:20 is still
    // under the pointer.
    ctrl_wheel(cx, pointer, 2.);
    let zoomed = even_hour(cx);
    assert!(
        (zoomed - fitted * m::ZOOM_STEP.powi(2)).abs() < 0.05,
        "{fitted} to {zoomed}"
    );
    let still = at_time(cx, 8, 20.);
    assert!(
        (f32::from(still.y) - f32::from(pointer.y)).abs() < 1.,
        "the hour under the pointer stays: {pointer:?} {still:?}"
    );
    assert_eq!(heard.borrow().len(), 1, "a zoom places nothing");

    // The press there is the same time, and the thing dropped there lands
    // on it.
    cx.simulate_click(pointer, Modifiers::none());
    let from = cx.debug_bounds("standup").expect("the thing").center();
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        point(from.x, from.y + px(6.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_move(pointer, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    cx.simulate_mouse_up(pointer, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        heard.borrow()[1..],
        [
            Heard::Slot(monday(8, 15)),
            Heard::Moved("standup", monday(8, 15))
        ]
    );

    // In as far as it goes: no taller than the most an hour is drawn.
    ctrl_wheel(cx, pointer, 40.);
    let most = even_hour(cx);
    assert!(most <= m::HOUR_MOST + 0.05 && most > zoomed, "{most}");
    ctrl_wheel(cx, pointer, 1.);
    assert_eq!(even_hour(cx), most, "held at its most");
    // Out as far as it goes: the day fitted to the room again.
    ctrl_wheel(cx, pointer, -60.);
    assert_eq!(even_hour(cx), fitted);
    assert_eq!(heard.borrow().len(), 3, "zooming placed nothing");
}

/// The time to bring into view is there as the week opens, not only once
/// something else draws, when a press would fill another time than the one
/// under it (ahjo-8kp9).
#[gpui::test]
fn the_week_opens_with_the_time_asked_for_in_view(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(Theme::default()));
    let calendar = Calendar::new();
    calendar.reveal(0.9);
    let week = Week {
        calendar: calendar.clone(),
        heard: Rc::default(),
    };
    let (_, cx) = cx.add_window_view(move |_, _| week);
    cx.run_until_parked();
    assert!(calendar.scrolled().offset().y < px(0.));
}

/// A secondary press answers what is under it alone: a thing is the
/// thing's (the page's own menu on it), never the slot under it; an empty
/// slot answers that slot, and a day's head its day.
#[gpui::test]
fn a_secondary_press_answers_only_what_it_is_on(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(Theme::default()));
    let heard = Rc::new(RefCell::new(vec![]));
    let week = Week {
        calendar: Calendar::new(),
        heard: heard.clone(),
    };
    let (_, cx) = cx.add_window_view(move |_, _| week);
    cx.simulate_resize(size(px(900.), px(700.)));
    let right = |cx: &mut VisualTestContext, at: Point<Pixels>| {
        cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
        cx.run_until_parked();
    };
    let standup = cx.debug_bounds("standup").expect("the thing").center();
    right(cx, standup);
    assert!(heard.borrow().is_empty(), "{:?}", heard.borrow());
    let empty = at_time(cx, 10, 20.);
    right(cx, empty);
    let head = cx
        .debug_bounds("calendar-day-2026-12-02")
        .expect("Wednesday's head")
        .center();
    right(cx, head);
    assert_eq!(
        *heard.borrow(),
        [
            Heard::SlotMenu(monday(10, 15)),
            Heard::DayMenu(date(2026, 12, 2).to_zoned(zone()).unwrap())
        ]
    );
}
