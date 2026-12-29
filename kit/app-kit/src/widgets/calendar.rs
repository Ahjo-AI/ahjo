//! The calendar: a run of days, each a column of its hours, for any page
//! that shows things in time. The page gives the days, what to place and
//! how each looks; the calendar owns the rest: the heads, the hour scale
//! fitted to the room (the whole day when it fits, scrolling when not),
//! the part gone by stepping back, the line at now, things side by side
//! where they overlap ([`layout::place`]), and what a press on an empty
//! slot means (its time, and where it is on screen for a popup). A thing
//! the page lets move is dragged to another time: while it moves, the slot
//! it would land on is outlined, and the drop answers that slot. Ctrl+wheel
//! over the calendar zooms its hours, every hour by the same, keeping the
//! time under the pointer where it is; the time scale never bends.
//!
//! The page keeps one [`Calendar`] between frames and draws with
//! [`Calendar::days`] each frame.

pub mod layout;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Div, DragMoveEvent, ElementId, FontWeight, IntoElement, MouseButton,
    Pixels, Point, ScrollHandle, SharedString, Window, canvas, div, point, prelude::*, px,
    relative, size as sz,
};
use jiff::civil::{Date, DateTime};
use jiff::tz::TimeZone;
use jiff::{Timestamp, Zoned};

pub use layout::{Days, Placed, Unclear, place, resolve};

use crate::popup::OpensPopup;
use crate::theme::{Theme, alpha, calendar as m, size};
use crate::widgets::pane;
use crate::zoom::{self, Wheel};

/// What a press on an empty slot answers: the slot's time, and the slot's
/// bounds in the window (`popup::Spot` beside it).
pub type OnSlot = Rc<dyn Fn(Zoned, Bounds<Pixels>, &mut Window, &mut App)>;

/// What a secondary press answers, on an empty slot or a day's head: the
/// slot's time, or the start of the day in the calendar's zone (or why
/// that day has none there, for the page to say), and where the press
/// was against what was pressed.
pub type OnMenu = Rc<dyn Fn(Result<Zoned, String>, crate::popup::Spot, &mut Window, &mut App)>;

/// What a drop of a moved thing on the hours answers: the thing's key,
/// and the slot it lands on.
pub type OnMove<K> = Rc<dyn Fn(&K, Dropped, &mut Window, &mut App)>;

/// The slot a moved thing was dropped on: its start as the hours read it
/// (the wall-clock time at the step under the pointer, in `zone`), not
/// yet an instant, and its bounds in the window, for a popup beside it.
#[derive(Clone, Debug)]
pub struct Dropped {
    pub at: DateTime,
    pub zone: TimeZone,
    pub bounds: Bounds<Pixels>,
}

impl Dropped {
    /// The one instant the slot names, or why it names none or two, in
    /// words for the page to say.
    pub fn instant(&self) -> Result<Zoned, String> {
        resolve(self.at, &self.zone).map_err(|why| {
            let at = self.at.strftime("%H:%M on %a %-d %b");
            match why {
                Unclear::Skipped => format!("the clock skips {at}"),
                Unclear::Twice => format!("the clock shows {at} twice"),
            }
        })
    }
}

/// A thing to draw: where it was placed, and the element the page made
/// for it. The calendar sizes and places the element; the element fills
/// that room.
pub struct Item<K> {
    pub placed: Placed<K>,
    pub element: AnyElement,
    /// Given, the thing is dragged to another time.
    pub moves: Option<Moving<K>>,
}

/// A thing being dragged to another time: the page's key for it, its name
/// shown under the pointer, and its length, outlined where it would land.
#[derive(Clone)]
pub struct Moving<K> {
    pub key: K,
    pub name: SharedString,
    pub minutes: u32,
}

/// What follows the pointer while a thing moves: its name.
struct MovingName(SharedString);

impl Render for MovingName {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let t = crate::theme::theme(cx);
        crate::widgets::kit::panel(t)
            .px(px(size::ROW_PAD))
            .py(px(m::GAP * 2.))
            .text_size(px(size::SMALL))
            .text_color(t.text)
            .child(self.0.clone())
    }
}

/// What the calendar draws this frame.
pub struct Frame<K> {
    pub id: ElementId,
    pub days: Days,
    pub now: Timestamp,
    pub items: Vec<Item<K>>,
    /// Per day, things too frequent to place (a band each), drawn in a row
    /// under the heads; empty draws no row.
    pub bands: Vec<Vec<AnyElement>>,
    /// A press on an empty slot, rounded down to `step` minutes.
    pub on_slot: Option<OnSlot>,
    /// A secondary press on an empty slot, at the same step. A secondary
    /// press on a thing is the thing's alone: it never reaches the slot
    /// under it.
    pub on_slot_menu: Option<OnMenu>,
    /// A secondary press on a day's head.
    pub on_day_menu: Option<OnMenu>,
    /// A moved thing dropped on the hours, at the same step.
    pub on_move: Option<OnMove<K>>,
    pub step: u32,
}

/// What a page keeps of its calendar between frames.
#[derive(Clone, Default)]
pub struct Calendar {
    scroll: ScrollHandle,
    /// The height the hours had to show in, as last drawn.
    room: Rc<Cell<f32>>,
    /// Where the hours' area stood in the window, as last drawn.
    hours: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// A time of day (a fraction) to bring into view once the room is known.
    reveal: Rc<RefCell<Option<f32>>>,
    /// Where a thing being moved would land, and its length in minutes.
    landing: Rc<RefCell<Option<(DateTime, u32)>>>,
    /// The notches the hours are zoomed in by; none fits the day to the room.
    zoom: Rc<Cell<i32>>,
    /// A time of day (a fraction) to keep at a height in the hours' view
    /// once they are drawn at a new zoom: where the pointer was.
    anchor: Rc<Cell<Option<(f32, f32)>>>,
    wheel: Rc<Cell<Wheel>>,
}

impl Calendar {
    pub fn new() -> Calendar {
        Calendar::default()
    }

    /// An hour's height: the day fills the room, but never smaller than
    /// [`m::HOUR_LEAST`]; zoomed in, taller by [`m::ZOOM_STEP`] a notch,
    /// up to [`m::HOUR_MOST`]. Every hour has it.
    pub fn hour(&self) -> f32 {
        let fit = self.fit();
        (fit * m::ZOOM_STEP.powi(self.zoom.get())).min(m::HOUR_MOST.max(fit))
    }

    /// An hour's height with the day fitted to the room.
    fn fit(&self) -> f32 {
        (self.room.get() / 24.).max(m::HOUR_LEAST)
    }

    /// Zooms the hours `notches` in (out when negative), between the day
    /// fitted to the room and [`m::HOUR_MOST`] an hour. The time of day at
    /// the window point `at` stays where it is in view (at the view's edge
    /// when `at` is above or below the hours). False when nothing changed.
    pub fn zoom(&self, notches: i32, at: Point<Pixels>) -> bool {
        let most = (m::HOUR_MOST / self.fit()).max(1.).ln() / m::ZOOM_STEP.ln();
        let to = (self.zoom.get().saturating_add(notches)).clamp(0, most.floor() as i32);
        if to == self.zoom.get() {
            return false;
        }
        if let Some(hours) = self.hours.get() {
            let view = self.scroll.bounds();
            let y = (at.y - view.origin.y).clamp(px(0.), view.size.height.max(px(0.)));
            let fraction = (view.origin.y + y - hours.origin.y) / hours.size.height;
            self.anchor
                .set(Some((fraction.clamp(0., 1.), f32::from(y))));
        }
        self.zoom.set(to);
        true
    }

    /// What the hours scroll in, for [`pane::follow_focus`].
    pub fn scrolled(&self) -> &ScrollHandle {
        &self.scroll
    }

    /// Brings a time of day into view, a third of the way down, the next
    /// time the days are drawn (as the page opens on now or moves weeks).
    pub fn reveal(&self, fraction: f32) {
        *self.reveal.borrow_mut() = Some(fraction.clamp(0., 1.));
    }

    /// The slot under a window point, if the point is over the hours: its
    /// time and its bounds. A time the clock skips comes out as the first
    /// after it.
    pub fn slot_at(
        &self,
        days: &Days,
        at: Point<Pixels>,
        step: u32,
    ) -> Option<(Zoned, Bounds<Pixels>)> {
        let (civil, bounds) = self.civil_at(days, at, step)?;
        let slot = days.zone.to_ambiguous_zoned(civil).compatible().ok()?;
        Some((slot, bounds))
    }

    /// The slot under a window point as the hours read it, a wall-clock
    /// time not yet an instant, and its bounds.
    fn civil_at(
        &self,
        days: &Days,
        at: Point<Pixels>,
        step: u32,
    ) -> Option<(DateTime, Bounds<Pixels>)> {
        let b = self.hours.get()?;
        // The hours scroll under the heads: only what shows of them is a
        // slot, so a drag over the heads lands nowhere and leaves no outline.
        let shown = self.scroll.bounds();
        let visible = shown.size.height <= px(0.) || shown.contains(&at);
        if !b.contains(&at) || !visible || days.count == 0 {
            return None;
        }
        let column = f32::from(b.size.width) / days.count as f32;
        let day = ((f32::from(at.x - b.origin.x)) / column).floor() as usize;
        let height = f32::from(b.size.height);
        let civil = days.civil(day, f32::from(at.y - b.origin.y) / height, step)?;
        let (_, top) = days.civil_place(civil)?;
        let bounds = Bounds::new(
            point(
                b.origin.x + px(day as f32 * column),
                b.origin.y + px(top * height),
            ),
            sz(px(column), px(height * step as f32 / 1440.)),
        );
        Some((civil, bounds))
    }

    /// The days, drawn: heads, bands, the hours with their things.
    pub fn days<K: 'static>(&self, t: &Theme, frame: Frame<K>) -> AnyElement {
        let hour = self.hour();
        let day_h = hour * 24.;
        if self.room.get() > 0.
            && let Some(fraction) = self.reveal.borrow_mut().take()
        {
            let y = (fraction * day_h - self.room.get() / 3.).max(0.);
            self.scroll.set_offset(point(px(0.), px(-y)));
        }
        if let Some((fraction, y)) = self.anchor.take() {
            let most = (day_h - self.room.get()).max(0.);
            let top = (fraction * day_h - y).clamp(0., most);
            self.scroll.set_offset(point(px(0.), px(-top)));
        }
        let today = frame.now.to_zoned(frame.days.zone.clone()).date();
        let heads = div()
            .flex()
            .flex_none()
            .h(px(m::HEAD))
            .border_b_1()
            .border_color(t.divider)
            .child(div().w(px(m::GUTTER)).flex_none())
            .children(frame.days.dates().map(|date| {
                let menu = frame.on_day_menu.clone();
                let zone = frame.days.zone.clone();
                head(t, date, date == today, date < today).when_some(menu, |d, menu| {
                    d.on_popup(MouseButton::Right, move |spot, window, cx| {
                        let start = date
                            .to_zoned(zone.clone())
                            .map_err(|e| format!("{date} has no start in {zone:?}: {e}"));
                        menu(start, spot, window, cx)
                    })
                })
            }));
        let bands = (!frame.bands.iter().all(Vec::is_empty)).then(|| {
            div()
                .flex()
                .flex_none()
                .border_b_1()
                .border_color(t.divider)
                .child(div().w(px(m::GUTTER)).flex_none())
                .children(frame.bands.into_iter().map(|band| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(m::GAP))
                        .p(px(m::GAP))
                        .border_l_1()
                        .border_color(t.rule())
                        .children(band.into_iter().map(|b| div().h(px(m::BAND)).child(b)))
                }))
        });

        let hours = self.hours.clone();
        let measure_hours = canvas(move |b, _, _| hours.set(Some(b)), |_, _, _, _| {})
            .absolute()
            .size_full();
        let mut columns: Vec<Vec<AnyElement>> = (0..frame.days.count).map(|_| vec![]).collect();
        for (i, item) in frame.items.into_iter().enumerate() {
            let p = &item.placed;
            if let Some(column) = columns.get_mut(p.day) {
                column.push(place_item(i, p, item.element, item.moves, day_h));
            }
        }
        // The slot a thing being moved would land on, outlined. A slot a
        // popup was opened from is outlined by the popup itself.
        let landing = *self.landing.borrow();
        for (start, minutes) in landing.iter() {
            if let Some((day, top)) = frame.days.civil_place(*start) {
                let top = top * day_h;
                columns[day].push(
                    div()
                        .absolute()
                        .left(px(m::GAP))
                        .right(px(m::GAP))
                        .top(px(top))
                        .h(px(day_h * *minutes as f32 / 1440.))
                        .rounded(px(size::RADIUS))
                        .border_1()
                        .border_color(t.accent)
                        .bg(t.accent_soft())
                        .into_any_element(),
                );
            }
        }
        let (start, _) = frame.days.span();
        let now_day = frame.days.day_of(frame.now);
        let now_y = frame.days.time_of_day(frame.now) * day_h;
        let veil = alpha(t.bg, m::PAST_VEIL);
        let day_columns = columns.into_iter().enumerate().map(|(day, things)| {
            let date = frame.days.date(day);
            let gone = match now_day {
                _ if frame.now < start => 0.,
                Some(d) if d == day => now_y,
                _ if date < today => day_h,
                _ => 0.,
            };
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .h(px(day_h))
                .border_l_1()
                .border_color(t.rule())
                .when(date == today, |d| d.bg(alpha(t.raised, m::TODAY)))
                .children(things)
                // Over what has happened, so it steps back; a press goes
                // through it to what is under.
                .when(gone > 0., |d| {
                    d.child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .h(px(gone))
                            .bg(veil),
                    )
                })
                .when(now_day == Some(day), |d| d.child(now_line(t, now_y)))
        });
        let rules = (1..24).map(|h| {
            div()
                .debug_selector(move || format!("calendar-rule-{h}"))
                .absolute()
                .left_0()
                .right_0()
                .top(px(h as f32 * hour))
                .h(px(1.))
                .bg(t.rule())
        });
        let gutter = div()
            .relative()
            .w(px(m::GUTTER))
            .flex_none()
            .h(px(day_h))
            .children((1..24).map(|h| {
                div()
                    .absolute()
                    .right(px(size::ROW_PAD))
                    .top(px(h as f32 * hour - size::SMALL * 0.7))
                    .text_size(px(size::SMALL))
                    .text_color(t.dim)
                    .child(SharedString::from(format!("{h:02}:00")))
            }));
        let days = frame.days.clone();
        let step = frame.step;
        let me = self.clone();
        let on_slot = frame.on_slot.clone();
        let (menu_at, menu_days) = (self.clone(), days.clone());
        let (moving, dropped) = (self.clone(), self.clone());
        let (move_days, drop_days) = (days.clone(), days.clone());
        let grid = div()
            .relative()
            .flex_1()
            .flex()
            .h(px(day_h))
            .children(rules)
            .child(measure_hours)
            .children(day_columns)
            .when_some(on_slot, move |d, on_slot| {
                d.cursor_pointer()
                    .on_mouse_down(MouseButton::Left, move |e, window, cx| {
                        if let Some((at, bounds)) = me.slot_at(&days, e.position, step) {
                            on_slot(at, bounds, window, cx);
                        }
                    })
            })
            .when_some(frame.on_slot_menu, move |d, menu| {
                d.on_mouse_down(MouseButton::Right, move |e, window, cx| {
                    if let Some((at, bounds)) = menu_at.slot_at(&menu_days, e.position, step) {
                        menu(
                            Ok(at),
                            crate::popup::Spot::on(bounds, e.position),
                            window,
                            cx,
                        );
                    }
                })
            })
            .when_some(frame.on_move, move |d, on_move| {
                d.on_drag_move(move |e: &DragMoveEvent<Moving<K>>, window, cx| {
                    let minutes = e.drag(cx).minutes;
                    let landing = moving
                        .civil_at(&move_days, e.event.position, step)
                        .map(|(at, _)| (at, minutes));
                    if *moving.landing.borrow() != landing {
                        *moving.landing.borrow_mut() = landing;
                        window.refresh();
                    }
                })
                .on_drop(move |m: &Moving<K>, window, cx| {
                    dropped.landing.borrow_mut().take();
                    let at = window.mouse_position();
                    if let Some((at, bounds)) = dropped.civil_at(&drop_days, at, step) {
                        let zone = drop_days.zone.clone();
                        on_move(&m.key, Dropped { at, zone, bounds }, window, cx);
                    }
                    window.refresh();
                })
            });
        let room = self.room.clone();
        let measure_room = canvas(
            move |b, window, cx| {
                let h = f32::from(b.size.height);
                if (room.replace(h) - h).abs() > 0.5 {
                    // A refresh asked for while drawing is dropped, and the
                    // hours would move only as something else draws: under a
                    // press, say (ahjo-8kp9).
                    window.defer(cx, |window, _| window.refresh());
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        // Ctrl+wheel anywhere over the calendar zooms its hours, not the app.
        let zooming = self.clone();
        let zoom = zoom::catch(self.wheel.clone(), move |notches, window, _| {
            if zooming.zoom(notches, window.mouse_position()) {
                window.refresh();
            }
        });
        div()
            .id(frame.id)
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(heads)
            .children(bands)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(measure_room)
                    .child(
                        pane::scroll("calendar-hours")
                            .track_scroll(&self.scroll)
                            .size_full()
                            .child(div().flex().child(gutter).child(grid)),
                    ),
            )
            .child(zoom)
            .into_any_element()
    }
}

/// A day's head: its weekday over its date, today in full ink and set
/// apart by its ground, days gone by stepping back.
fn head(t: &Theme, date: Date, today: bool, gone: bool) -> Div {
    let ink = if gone { t.dim } else { t.text2 };
    div()
        .debug_selector(move || format!("calendar-day-{date}"))
        .flex_1()
        .min_w_0()
        .flex()
        .items_end()
        .gap(px(size::HEAD_GAP))
        .px(px(size::ROW_PAD))
        .pb(px(size::HEAD_GAP))
        .border_l_1()
        .border_color(t.rule())
        .when(today, |d| d.bg(alpha(t.raised, m::TODAY)))
        .child(
            div()
                .text_size(px(crate::theme::ty::TITLE * 1.6))
                .font_family(t.ty.display)
                .font_weight(if today {
                    FontWeight::BOLD
                } else {
                    t.ty.display_weight
                })
                .text_color(if today { t.text } else { ink })
                .child(SharedString::from(date.day().to_string())),
        )
        .child(
            div()
                .pb(px(size::LABEL_BOTTOM))
                .text_size(px(size::SMALL))
                .text_color(if today { t.text } else { ink })
                .child(SharedString::from(t.label_case(weekday(date)))),
        )
}

fn weekday(date: Date) -> &'static str {
    use jiff::civil::Weekday::*;
    match date.weekday() {
        Monday => "Mon",
        Tuesday => "Tue",
        Wednesday => "Wed",
        Thursday => "Thu",
        Friday => "Fri",
        Saturday => "Sat",
        Sunday => "Sun",
    }
}

/// A placed thing in its day's column: its share of the width where it
/// overlaps others, its time down the day. A press on it is its own, not
/// the slot's under it; one that moves is dragged from there.
fn place_item<K: 'static>(
    i: usize,
    p: &Placed<K>,
    element: AnyElement,
    moves: Option<Moving<K>>,
    day_h: f32,
) -> AnyElement {
    let share = 1. / p.columns.max(1) as f32;
    div()
        .id(("calendar-item", i))
        .absolute()
        .left(relative(p.column as f32 * share))
        .w(relative(share))
        .top(px(p.top * day_h))
        .h(px(p.height * day_h))
        .px(px(m::GAP / 2.))
        .pb(px(m::GAP / 2.))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .when_some(moves, |d, moves| {
            let name = moves.name.clone();
            d.on_drag(moves, move |_, _, _, cx| {
                cx.new(|_| MovingName(name.clone()))
            })
        })
        .child(element)
        .into_any_element()
}

/// Now: a line across today, begun by a dot at the day's edge.
fn now_line(t: &Theme, y: f32) -> impl IntoElement {
    div()
        .absolute()
        .left_0()
        .right_0()
        .top(px(y - m::NOW_LINE / 2.))
        .h(px(m::NOW_LINE))
        .bg(t.text)
        .child(
            div()
                .absolute()
                .left(px(-m::NOW_DOT / 2.))
                .top(px((m::NOW_LINE - m::NOW_DOT) / 2.))
                .size(px(m::NOW_DOT))
                .rounded(px(m::NOW_DOT))
                .bg(t.text),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size as sz;

    /// A press on the hours means the slot under it in its day, and its
    /// bounds are that slot's room on screen.
    #[test]
    fn a_press_on_the_hours_is_its_slot() {
        let zone = jiff::tz::TimeZone::get("Europe/Helsinki").unwrap();
        let days = Days::new(jiff::civil::date(2026, 11, 30), 7, zone);
        let calendar = Calendar::new();
        // Seven columns of 100 px over a day of 960 px (40 px an hour).
        calendar.hours.set(Some(Bounds::new(
            point(px(56.), px(100.)),
            sz(px(700.), px(960.)),
        )));
        let (slot, bounds) = calendar
            .slot_at(
                &days,
                point(px(56. + 3. * 100. + 10.), px(100. + 14.6 * 40.)),
                30,
            )
            .unwrap();
        assert_eq!(slot.date(), jiff::civil::date(2026, 12, 3));
        assert_eq!(slot.time(), jiff::civil::time(14, 30, 0, 0));
        assert_eq!(bounds.origin, point(px(356.), px(100. + 14.5 * 40.)));
        assert_eq!(bounds.size, sz(px(100.), px(20.)));
        assert!(
            calendar
                .slot_at(&days, point(px(10.), px(200.)), 30)
                .is_none(),
            "the gutter"
        );
    }
}
