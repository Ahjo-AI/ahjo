//! A range of days chosen on a strip of days: the one gesture for it, and
//! how the chosen days are marked. The strip draws what it likes for each
//! day (Issues: what opened and closed); this owns where a day lies, what a
//! press, a drag and an arrow key mean, and the wash and edges over the
//! days chosen.
//!
//! - A drag across the strip chooses the days it covers, and is told as it
//!   moves. It may start on either side and go on beyond the strip.
//! - A drag of either edge of the chosen days moves that edge, past the
//!   other one too.
//! - A click takes one day; a click on the one day chosen lets it go.
//!
//! Movement tells a click from a drag, not the place alone, so one chosen
//! day can be let go with a click and widened by its edge.
//!
//! The owner keeps the range and draws it. [`hitbox`], called before
//! painting, is where the strip takes presses; [`follow`], called while
//! painting, reads them and says what they chose.

use super::drag::Held;
use crate::theme::{Theme, alpha};
use gpui::{
    App, Bounds, DispatchPhase, Hitbox, HitboxBehavior, MouseButton, MouseDownEvent, Pixels,
    Window, fill, point, px, size,
};
use std::rc::Rc;

/// A calendar day, counted from the Unix epoch.
pub type Day = i64;

/// How far to each side of an edge a press takes it.
const GRAB: f32 = 5.;
/// The least the pointer goes before a press is a drag.
const SLOP: f32 = 3.;
/// The wash over the chosen days; their edges' width and ink; the grip in
/// the middle of each edge.
const WASH: f32 = 0.12;
const EDGE: f32 = 1.5;
const EDGE_INK: f32 = 0.85;
const GRIP_W: f32 = 5.;
const GRIP_H: f32 = 14.;

/// Days `from` to `to`, both included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    pub from: Day,
    pub to: Day,
}

/// An end of a range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    From,
    To,
}

impl Range {
    /// The range between two days, in either order.
    pub fn between(a: Day, b: Day) -> Range {
        Range {
            from: a.min(b),
            to: a.max(b),
        }
    }
    pub fn holds(self, day: Day) -> bool {
        (self.from..=self.to).contains(&day)
    }
    pub fn days(self) -> i64 {
        self.to - self.from + 1
    }
    /// The range with one end moved `by` days: never past the other end,
    /// and never further out than `strip`'s days.
    pub fn nudged(self, end: End, by: i64, strip: Strip) -> Range {
        match end {
            End::From => Range {
                from: (self.from + by)
                    .max(strip.first.min(self.from))
                    .min(self.to),
                ..self
            },
            End::To => Range {
                to: (self.to + by).min(strip.last().max(self.to)).max(self.from),
                ..self
            },
        }
    }
}

/// The days a strip shows, each as wide as the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Strip {
    pub first: Day,
    pub count: usize,
}

impl Strip {
    pub fn last(self) -> Day {
        self.first + self.count as i64 - 1
    }
    pub fn day_width(self, plot: Bounds<Pixels>) -> Pixels {
        plot.size.width / self.count.max(1) as f32
    }
    /// Where `day` starts.
    pub fn x_of(self, plot: Bounds<Pixels>, day: Day) -> Pixels {
        plot.origin.x + self.day_width(plot) * (day - self.first) as f32
    }
    /// The day under `x`, held to the strip's days.
    pub fn day_at(self, plot: Bounds<Pixels>, x: Pixels) -> Day {
        let n = self.count.max(1) as f32;
        let share = ((x - plot.origin.x) / plot.size.width).clamp(0., 0.9999);
        self.first + (share * n) as i64
    }
    /// The left and right edges of the part of `range` the strip shows.
    fn edges(self, plot: Bounds<Pixels>, range: Range) -> Option<(Pixels, Pixels)> {
        let (from, to) = (range.from.max(self.first), range.to.min(self.last()));
        (from <= to).then(|| (self.x_of(plot, from), self.x_of(plot, to + 1)))
    }
    /// The edge of `range` a press at `x` takes: the nearer one within
    /// reach. An edge that lies outside the strip is not there to take.
    fn edge_at(self, plot: Bounds<Pixels>, range: Range, x: Pixels) -> Option<End> {
        let (left, right) = self.edges(plot, range)?;
        let off = |edge: Pixels| f32::from(x - edge).abs();
        let left = (range.from >= self.first).then(|| (off(left), End::From));
        let right = (range.to <= self.last()).then(|| (off(right), End::To));
        [left, right]
            .into_iter()
            .flatten()
            .filter(|(off, _)| *off <= GRAB)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, end)| end)
    }
    /// The day at the other end from `anchor` when the edge being moved
    /// stands at `x`: it goes to the nearest line between two days, and
    /// `anchor` stays chosen on whichever side of it that is.
    fn day_to_edge(self, plot: Bounds<Pixels>, anchor: Day, x: Pixels) -> Day {
        let lines = (x - plot.origin.x) / self.day_width(plot);
        let line = self.first + lines.round().clamp(0., self.count as f32) as i64;
        if line > anchor { line - 1 } else { line }
    }
}

/// A press on the strip, until it is let go.
#[derive(Clone, Debug)]
pub struct Press {
    /// The day that stays while the other end follows the pointer.
    anchor: Day,
    /// The day pressed, which a click takes.
    day: Day,
    at: Pixels,
    /// How far right of the edge it took the press landed, so the edge
    /// moves with the pointer and does not jump to it.
    off: Option<Pixels>,
    /// What was chosen before the press.
    was: Option<Range>,
    moved: bool,
    /// The press waits for a move or the release before it chooses: it is
    /// on an edge, or on the one day chosen.
    waits: bool,
}

impl Press {
    /// A press at `x`, and what it chooses at once, if anything.
    fn new(
        strip: Strip,
        plot: Bounds<Pixels>,
        was: Option<Range>,
        x: Pixels,
    ) -> (Press, Option<Range>) {
        let day = strip.day_at(plot, x);
        let one = Range::between(day, day);
        let edge = was.and_then(|r| Some((r, strip.edge_at(plot, r, x)?)));
        let press = Press {
            anchor: match edge {
                Some((r, End::From)) => r.to,
                Some((r, End::To)) => r.from,
                None => day,
            },
            day,
            at: x,
            off: edge.and_then(|(r, end)| {
                let (left, right) = strip.edges(plot, r)?;
                Some(match end {
                    End::From => x - left,
                    End::To => x - right,
                })
            }),
            was,
            moved: false,
            waits: edge.is_some() || was == Some(one),
        };
        let now = (!press.waits).then_some(one);
        (press, now)
    }

    /// The pointer moved to `x`: the days chosen now, once it is a drag.
    fn moved(&mut self, strip: Strip, plot: Bounds<Pixels>, x: Pixels) -> Option<Range> {
        self.moved |= f32::from(x - self.at).abs() >= SLOP;
        let day = match self.off {
            Some(off) => strip.day_to_edge(plot, self.anchor, x - off),
            None => strip.day_at(plot, x),
        };
        self.moved.then(|| Range::between(self.anchor, day))
    }

    /// Let go: what a click that waited chooses, `Some(None)` when it lets
    /// the days go.
    fn ended(self) -> Option<Option<Range>> {
        let one = Range::between(self.day, self.day);
        (self.waits && !self.moved).then(|| (self.was != Some(one)).then_some(one))
    }
}

/// Where a strip takes presses: `over`, and as far to each side as a press
/// reaches an edge that stands at the strip's end.
pub fn hitbox(over: Bounds<Pixels>, window: &mut Window) -> Hitbox {
    window.insert_hitbox(
        Bounds::new(
            point(over.origin.x - px(GRAB), over.origin.y),
            size(over.size.width + px(GRAB * 2.), over.size.height),
        ),
        HitboxBehavior::Normal,
    )
}

/// Reads presses on `hit` ([`hitbox`]) as choices of days, while painting:
/// `chose` hears each new choice, `None` when the days are let go. Call it
/// every frame with a `held` its owner keeps; `range` reads the days chosen
/// as they stand when the press comes.
pub fn follow(
    held: &Held<Press>,
    strip: Strip,
    plot: Bounds<Pixels>,
    hit: &Hitbox,
    range: impl Fn(&App) -> Option<Range> + 'static,
    window: &mut Window,
    chose: impl Fn(Option<Range>, &mut Window, &mut App) + 'static,
) {
    if strip.count == 0 {
        return;
    }
    let chose = Rc::new(chose);
    let (start, down, hit) = (held.clone(), chose.clone(), hit.clone());
    window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble
            || e.button != MouseButton::Left
            || !hit.is_hovered(window)
        {
            return;
        }
        let (was, x) = (range(cx), e.position.x);
        // Beside the days there is only an edge to take.
        let beside = x < plot.left() || x >= plot.right();
        if beside && was.and_then(|r| strip.edge_at(plot, r, x)).is_none() {
            return;
        }
        let (press, now) = Press::new(strip, plot, was, x);
        start.start(press, e.position, window, cx);
        if now.is_some() {
            down(now, window, cx);
        }
    });
    let ended = chose.clone();
    held.follow(
        window,
        move |press, at, window, cx| {
            if let Some(range) = press.moved(strip, plot, at.x) {
                chose(Some(range), window, cx);
            }
        },
        move |press, _, window, cx| {
            if let Some(range) = press.ended() {
                ended(range, window, cx);
            }
        },
    );
}

/// The chosen days on the strip: a wash over them from `rise` above the
/// plot, painted before the days' own bars so it lies under them.
pub fn paint_wash(
    t: &Theme,
    strip: Strip,
    plot: Bounds<Pixels>,
    rise: Pixels,
    range: Range,
    window: &mut Window,
) {
    if let Some((left, right)) = strip.edges(plot, range) {
        window.paint_quad(fill(
            Bounds::new(
                point(left, plot.origin.y - rise),
                size(right - left, plot.size.height + rise),
            ),
            alpha(t.accent, WASH),
        ));
    }
}

/// The chosen days' two edges, each with a grip that shows it can be
/// dragged. Painted after the bars. An edge outside the strip is not drawn.
pub fn paint_edges(
    t: &Theme,
    strip: Strip,
    plot: Bounds<Pixels>,
    rise: Pixels,
    range: Range,
    window: &mut Window,
) {
    let Some((left, right)) = strip.edges(plot, range) else {
        return;
    };
    let top = plot.origin.y - rise;
    let high = plot.size.height + rise;
    for (x, is_shown) in [
        (left, range.from >= strip.first),
        (right - px(EDGE), range.to <= strip.last()),
    ] {
        if !is_shown {
            continue;
        }
        window.paint_quad(fill(
            Bounds::new(point(x, top), size(px(EDGE), high)),
            alpha(t.accent, EDGE_INK),
        ));
        window.paint_quad(
            fill(
                Bounds::new(
                    point(x + px((EDGE - GRIP_W) / 2.), top + (high - px(GRIP_H)) / 2.),
                    size(px(GRIP_W), px(GRIP_H)),
                ),
                t.accent,
            )
            .corner_radii(px(GRIP_W / 2.)),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ten days from day 100, each 20 px wide, starting at x = 50.
    const STRIP: Strip = Strip {
        first: 100,
        count: 10,
    };

    fn plot() -> Bounds<Pixels> {
        Bounds::new(point(px(50.), px(0.)), size(px(200.), px(40.)))
    }

    /// The middle of a day.
    fn mid(day: Day) -> f32 {
        50. + 20. * (day - 100) as f32 + 10.
    }

    /// The days chosen after a press at the first place, the pointer moved
    /// through the others, and let go at the last.
    fn after(was: Option<Range>, xs: &[f32]) -> Option<Range> {
        let mut range = was;
        let (mut press, now) = Press::new(STRIP, plot(), was, px(xs[0]));
        range = now.or(range);
        for x in &xs[1..] {
            range = press.moved(STRIP, plot(), px(*x)).or(range);
        }
        press.ended().unwrap_or(range)
    }

    fn days(from: Day, to: Day) -> Option<Range> {
        Some(Range { from, to })
    }

    #[test]
    fn a_drag_either_way_chooses_the_days_it_covers() {
        assert_eq!(after(None, &[mid(102), mid(105)]), days(102, 105));
        assert_eq!(after(None, &[mid(105), mid(102)]), days(102, 105));
        // Beyond the strip it is held to the strip's days.
        assert_eq!(after(None, &[mid(105), 900.]), days(105, 109));
        // Inside chosen days, away from their edges, it starts anew.
        assert_eq!(after(days(101, 107), &[mid(104), mid(105)]), days(104, 105));
    }

    #[test]
    fn a_click_takes_a_day_and_lets_the_one_day_go() {
        assert_eq!(after(None, &[mid(103)]), days(103, 103));
        assert_eq!(after(days(101, 107), &[mid(103)]), days(103, 103));
        assert_eq!(after(days(103, 103), &[mid(103)]), None);
        // A hand that shakes a little still clicks.
        assert_eq!(after(days(103, 103), &[mid(103), mid(103) + 2.]), None);
        // A click on an edge takes the day under it.
        assert_eq!(after(days(103, 105), &[112.]), days(103, 103));
    }

    #[test]
    fn an_edge_moves_alone_and_past_the_other() {
        // Days 103 to 105 have their edges at 110 and 170. Each edge
        // is drawn to a line between two days.
        assert_eq!(after(days(103, 105), &[108., 68.]), days(101, 105));
        assert_eq!(after(days(103, 105), &[172., 232.]), days(103, 108));
        assert_eq!(after(days(103, 105), &[108., 208.]), days(105, 107));
        // One day is widened by either edge.
        assert_eq!(after(days(103, 103), &[111., 71.]), days(101, 103));
        assert_eq!(after(days(103, 103), &[129., 189.]), days(103, 106));
    }

    #[test]
    fn an_edge_moves_with_the_pointer_and_does_not_jump_to_it() {
        // Taken 4 px outside the edge at 170 and drawn 3 px inward.
        assert_eq!(after(days(103, 105), &[174., 171.]), days(103, 105));
        assert_eq!(after(days(103, 105), &[106., 109.]), days(103, 105));
        // It goes to the next line once it is past the middle of a day.
        assert_eq!(after(days(103, 105), &[174., 183.]), days(103, 105));
        assert_eq!(after(days(103, 105), &[174., 185.]), days(103, 106));
        // The strip's last edge, taken from beside the strip.
        assert_eq!(after(days(103, 109), &[253., 233.]), days(103, 108));
    }

    #[test]
    fn an_edge_outside_the_strip_is_not_taken() {
        // Its left edge is before the strip: a drag there chooses anew.
        assert_eq!(after(days(90, 105), &[51., mid(102)]), days(100, 102));
    }

    #[test]
    fn a_key_moves_an_end_no_further_than_the_other_or_the_strip() {
        let r = Range { from: 103, to: 104 };
        assert_eq!(Some(r.nudged(End::To, 1, STRIP)), days(103, 105));
        assert_eq!(Some(r.nudged(End::From, -1, STRIP)), days(102, 104));
        assert_eq!(Some(r.nudged(End::From, 5, STRIP)), days(104, 104));
        assert_eq!(Some(r.nudged(End::To, 50, STRIP)), days(103, 109));
        assert_eq!(Some(r.nudged(End::From, -50, STRIP)), days(100, 104));
    }
}
