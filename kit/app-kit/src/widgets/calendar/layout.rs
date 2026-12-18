//! Where timed things stand in a run of days: the pure half of the
//! calendar ([`super`]), with no drawing. A thing is a key and a span of
//! time; it is placed in each day it touches, at its wall-clock time of
//! day (as the hour scale reads), and things that overlap in a day share
//! its width side by side.

use jiff::civil::{Date, DateTime, Time};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp, ToSpan, Zoned};

/// Seconds in a day on the hour scale: wall-clock time, so a day that
/// gains or loses an hour (summer time) is drawn as any other.
const DAY: f32 = 86_400.;

/// A run of whole days in a time zone, the calendar's columns.
#[derive(Clone, Debug, PartialEq)]
pub struct Days {
    pub first: Date,
    pub count: usize,
    pub zone: TimeZone,
}

impl Days {
    pub fn new(first: Date, count: usize, zone: TimeZone) -> Days {
        Days { first, count, zone }
    }

    /// The week (Monday first) that holds `at`, in `zone`.
    pub fn week_of(at: Timestamp, zone: TimeZone) -> Days {
        let date = at.to_zoned(zone.clone()).date();
        let back = i64::from(date.weekday().to_monday_zero_offset());
        let first = date.checked_sub(back.days()).unwrap_or(date);
        Days::new(first, 7, zone)
    }

    /// The same number of days, moved by `by` runs of them (a week back is
    /// -1 on a week).
    pub fn shifted(&self, by: i64) -> Days {
        let days = by * self.count as i64;
        Days {
            first: self.first.checked_add(days.days()).unwrap_or(self.first),
            ..self.clone()
        }
    }

    pub fn date(&self, day: usize) -> Date {
        self.first
            .checked_add((day as i64).days())
            .unwrap_or(self.first)
    }

    pub fn dates(&self) -> impl Iterator<Item = Date> + '_ {
        (0..self.count).map(|d| self.date(d))
    }

    /// When day `day` begins (its first instant, which a summer-time change
    /// at midnight may move off 00:00).
    pub fn start_of(&self, day: usize) -> Timestamp {
        self.zone
            .to_ambiguous_zoned(self.date(day).to_datetime(Time::midnight()))
            .compatible()
            .map(|z| z.timestamp())
            .unwrap_or(Timestamp::MIN)
    }

    /// The instant the run begins and the one it ends at.
    pub fn span(&self) -> (Timestamp, Timestamp) {
        (self.start_of(0), self.start_of(self.count))
    }

    /// Which day `at` falls in, if it falls in the run.
    pub fn day_of(&self, at: Timestamp) -> Option<usize> {
        let date = at.to_zoned(self.zone.clone()).date();
        let day = self.first.until(date).ok()?.get_days();
        (0..self.count as i32)
            .contains(&day)
            .then_some(day as usize)
    }

    /// How far into its day `at` is on the hour scale, 0 at midnight and 1
    /// at the next.
    pub fn time_of_day(&self, at: Timestamp) -> f32 {
        let t = at.to_zoned(self.zone.clone()).time();
        (t.hour() as f32 * 3600. + t.minute() as f32 * 60. + t.second() as f32) / DAY
    }

    /// The wall-clock time at `fraction` down day `day`, rounded down to
    /// a whole `step` of minutes, not yet read as an instant: the clock
    /// may skip it or show it twice that day ([`resolve`]).
    pub fn civil(&self, day: usize, fraction: f32, step_minutes: u32) -> Option<DateTime> {
        if day >= self.count {
            return None;
        }
        let step = step_minutes.max(1) as f32;
        let minutes = (fraction.clamp(0., 1.) * DAY / 60. / step).floor() * step;
        let minutes = (minutes as i64).min(24 * 60 - step as i64);
        let time = Time::new((minutes / 60) as i8, (minutes % 60) as i8, 0, 0).ok()?;
        Some(self.date(day).to_datetime(time))
    }

    /// The time at `fraction` down day `day` ([`Days::civil`]): what a
    /// press on an empty slot means. A time that a summer-time change
    /// skips comes out as the first after it.
    pub fn slot(&self, day: usize, fraction: f32, step_minutes: u32) -> Option<Zoned> {
        let at = self.civil(day, fraction, step_minutes)?;
        self.zone.to_ambiguous_zoned(at).compatible().ok()
    }

    /// Where a wall-clock time stands in the run: its day, and how far
    /// down it, as [`Days::time_of_day`] reads.
    pub fn civil_place(&self, at: DateTime) -> Option<(usize, f32)> {
        let day = self.first.until(at.date()).ok()?.get_days();
        let t = at.time();
        (0..self.count as i32).contains(&day).then(|| {
            let seconds = t.hour() as f32 * 3600. + t.minute() as f32 * 60. + t.second() as f32;
            (day as usize, seconds / DAY)
        })
    }
}

/// Why a wall-clock time is no one instant in a zone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unclear {
    /// The clock skips it that day (summer time begins).
    Skipped,
    /// The clock shows it twice that day (summer time ends).
    Twice,
}

/// `at` read in `zone` as the one instant it names, or why it names none
/// or two.
pub fn resolve(at: DateTime, zone: &TimeZone) -> Result<Zoned, Unclear> {
    let ambiguous = zone.to_ambiguous_zoned(at);
    match ambiguous.offset() {
        jiff::tz::AmbiguousOffset::Gap { .. } => Err(Unclear::Skipped),
        jiff::tz::AmbiguousOffset::Fold { .. } => Err(Unclear::Twice),
        jiff::tz::AmbiguousOffset::Unambiguous { .. } => {
            ambiguous.unambiguous().map_err(|_| Unclear::Skipped)
        }
    }
}

/// One thing placed in one day: where it stands down the day and across
/// it, as fractions; it may be one of several parts of a thing that
/// crosses midnight.
#[derive(Clone, Debug, PartialEq)]
pub struct Placed<K> {
    pub key: K,
    pub day: usize,
    /// From the top of the day, and how tall, as fractions of the day.
    pub top: f32,
    pub height: f32,
    /// Its column among the things it overlaps, and how many there are.
    pub column: usize,
    pub columns: usize,
    /// It began on an earlier day, or goes on into a later one.
    pub continued_before: bool,
    pub continued_after: bool,
}

impl<K> Placed<K> {
    /// The same placement under another key, for a page that placed by
    /// index and names its things otherwise.
    pub fn with_key<J>(self, key: J) -> Placed<J> {
        Placed {
            key,
            day: self.day,
            top: self.top,
            height: self.height,
            column: self.column,
            columns: self.columns,
            continued_before: self.continued_before,
            continued_after: self.continued_after,
        }
    }
}

/// Places each `(key, start, end)` in every day of `days` it touches. A
/// thing shorter than `least` is placed as if it lasted that long, so an
/// instant stays visible and does not hide under its neighbour. Things that
/// overlap (by their placed extent) share the day's width: each takes the
/// first free column, and every thing in a cluster of overlaps is told the
/// cluster's number of columns.
pub fn place<K: Clone>(
    days: &Days,
    things: &[(K, Timestamp, Timestamp)],
    least: SignedDuration,
) -> Vec<Placed<K>> {
    let least = least.as_secs_f32().max(0.) / DAY;
    let mut out = vec![];
    for day in 0..days.count {
        let (open, close) = (days.start_of(day), days.start_of(day + 1));
        let mut parts: Vec<Placed<K>> = things
            .iter()
            .filter(|(_, start, end)| *start < close && (*end > open || *start >= open))
            .map(|(key, start, end)| {
                let end = (*end).max(*start);
                let before = *start < open;
                let after = end > close;
                let top = if before { 0. } else { days.time_of_day(*start) };
                // An end at the next midnight is the day's end. Only that
                // one: an end in the start's own second has the same time
                // of day, and is not.
                let bottom = if after || end >= close {
                    1.
                } else {
                    days.time_of_day(end)
                };
                Placed {
                    key: key.clone(),
                    day,
                    top,
                    height: (bottom - top).max(least).min(1. - top).max(0.),
                    column: 0,
                    columns: 1,
                    continued_before: before,
                    continued_after: after,
                }
            })
            .collect();
        side_by_side(&mut parts, least);
        out.extend(parts);
    }
    out
}

/// Gives overlapping parts of one day their columns.
fn side_by_side<K>(parts: &mut [Placed<K>], least: f32) {
    parts.sort_by(|a, b| a.top.total_cmp(&b.top).then(b.height.total_cmp(&a.height)));
    let bottom = |p: &Placed<K>| p.top + p.height.max(least);
    let mut cluster_start = 0;
    let mut cluster_end = f32::NEG_INFINITY;
    // The bottom of the last thing in each column of the cluster.
    let mut columns: Vec<f32> = vec![];
    for i in 0..parts.len() {
        if parts[i].top >= cluster_end {
            let n = columns.len().max(1);
            for p in &mut parts[cluster_start..i] {
                p.columns = n;
            }
            cluster_start = i;
            columns.clear();
        }
        let column = match columns.iter().position(|b| *b <= parts[i].top) {
            Some(free) => free,
            None => {
                columns.push(0.);
                columns.len() - 1
            }
        };
        columns[column] = bottom(&parts[i]);
        parts[i].column = column;
        cluster_end = if i == cluster_start {
            bottom(&parts[i])
        } else {
            cluster_end.max(bottom(&parts[i]))
        };
    }
    let n = columns.len().max(1);
    for p in &mut parts[cluster_start..] {
        p.columns = n;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn helsinki() -> TimeZone {
        TimeZone::get("Europe/Helsinki").unwrap()
    }

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    fn week() -> Days {
        // Monday 30 November 2026.
        Days::week_of(at("2026-12-03T10:00:00Z"), helsinki())
    }

    #[test]
    fn a_week_begins_on_monday_in_its_zone() {
        let days = week();
        assert_eq!(days.first, jiff::civil::date(2026, 11, 30));
        assert_eq!(days.start_of(0), at("2026-11-29T22:00:00Z"));
        assert_eq!(days.shifted(-1).first, jiff::civil::date(2026, 11, 23));
        // Sunday 23:30 in Helsinki is still the week; Monday 00:30 is not.
        assert_eq!(days.day_of(at("2026-12-06T21:30:00Z")), Some(6));
        assert_eq!(days.day_of(at("2026-12-06T22:30:00Z")), None);
    }

    #[test]
    fn overlapping_things_share_the_width_and_others_keep_it() {
        let days = week();
        let things = [
            ("a", at("2026-12-01T07:00:00Z"), at("2026-12-01T09:00:00Z")),
            ("b", at("2026-12-01T08:00:00Z"), at("2026-12-01T08:30:00Z")),
            ("c", at("2026-12-01T08:45:00Z"), at("2026-12-01T10:00:00Z")),
            ("d", at("2026-12-01T12:00:00Z"), at("2026-12-01T13:00:00Z")),
        ];
        let placed = place(&days, &things, SignedDuration::from_mins(15));
        let get = |k| placed.iter().find(|p| p.key == k).unwrap();
        assert_eq!((get("a").column, get("a").columns), (0, 2));
        assert_eq!((get("b").column, get("b").columns), (1, 2));
        assert_eq!(
            (get("c").column, get("c").columns),
            (1, 2),
            "b's column is free again"
        );
        assert_eq!((get("d").column, get("d").columns), (0, 1));
        assert!(placed.iter().all(|p| p.day == 1));
        assert!((get("a").top - 9. / 24.).abs() < 1e-5, "09:00 in Helsinki");
    }

    #[test]
    fn a_thing_across_midnight_is_in_both_days() {
        let days = week();
        let night = [(
            "backup",
            at("2026-12-01T21:30:00Z"),
            at("2026-12-01T23:00:00Z"),
        )];
        let placed = place(&days, &night, SignedDuration::ZERO);
        assert_eq!(placed.len(), 2);
        let (first, second) = (&placed[0], &placed[1]);
        assert_eq!((first.day, second.day), (1, 2));
        assert!(first.continued_after && !first.continued_before);
        assert!(second.continued_before && !second.continued_after);
        assert!((first.top + first.height - 1.).abs() < 1e-5);
        assert!(second.top == 0. && (second.height - 1. / 24.).abs() < 1e-5);
    }

    #[test]
    fn an_instant_gets_the_least_height_and_stays_in_its_day() {
        let days = week();
        let sends = [
            (
                "send",
                at("2026-12-03T01:00:00Z"),
                at("2026-12-03T01:00:00Z"),
            ),
            (
                "late",
                at("2026-12-06T21:59:00Z"),
                at("2026-12-06T21:59:00Z"),
            ),
        ];
        let placed = place(&days, &sends, SignedDuration::from_mins(20));
        assert_eq!(placed.len(), 2);
        assert!((placed[0].height - 20. / 1440.).abs() < 1e-5);
        assert_eq!(placed[1].day, 6);
        assert!(
            placed[1].top + placed[1].height <= 1.0 + 1e-6,
            "clipped at midnight"
        );
    }

    #[test]
    fn an_end_in_the_starts_own_second_is_an_instant_and_one_at_midnight_ends_the_day() {
        let days = week();
        let start = at("2026-12-03T02:35:22.568Z");
        let things = [
            ("quick", start, at("2026-12-03T02:35:22.620Z")),
            ("evening", at("2026-12-03T20:00:00Z"), days.start_of(4)),
        ];
        let placed = place(&days, &things, SignedDuration::from_mins(20));
        let get = |k| placed.iter().find(|p| p.key == k).unwrap();
        assert!(
            (get("quick").height - 20. / 1440.).abs() < 1e-5,
            "the least height, not the rest of the day: {}",
            get("quick").height
        );
        let evening = get("evening");
        assert_eq!(placed.iter().filter(|p| p.key == "evening").count(), 1);
        assert!((evening.top + evening.height - 1.).abs() < 1e-5);
    }

    #[test]
    fn summer_time_days_place_by_the_clock() {
        // 29 March 2026: Helsinki skips 03:00-04:00.
        let days = Days::new(jiff::civil::date(2026, 3, 29), 1, helsinki());
        let send = [("s", at("2026-03-29T02:00:00Z"), at("2026-03-29T02:00:00Z"))];
        let placed = place(&days, &send, SignedDuration::ZERO);
        assert!(
            (placed[0].top - 5. / 24.).abs() < 1e-5,
            "05:00 by the clock"
        );
        // A press in the skipped hour means the first time after it.
        let slot = days.slot(0, 3.5 / 24., 30).unwrap();
        assert_eq!(slot.time(), jiff::civil::time(4, 30, 0, 0));
        // 25 October 2026: 03:00-04:00 comes twice; the day still has 24 rows.
        let fall = Days::new(jiff::civil::date(2026, 10, 25), 1, helsinki());
        let two = [
            (
                "first",
                at("2026-10-25T00:30:00Z"),
                at("2026-10-25T00:30:00Z"),
            ),
            (
                "second",
                at("2026-10-25T01:30:00Z"),
                at("2026-10-25T01:30:00Z"),
            ),
        ];
        let placed = place(&fall, &two, SignedDuration::ZERO);
        assert!(placed.iter().all(|p| (p.top - 3.5 / 24.).abs() < 1e-5));
    }

    #[test]
    fn a_press_on_a_slot_is_its_time_rounded_down() {
        let days = week();
        let slot = days.slot(3, (14. * 60. + 44.) / 1440., 15).unwrap();
        assert_eq!(slot.date(), jiff::civil::date(2026, 12, 3));
        assert_eq!(slot.time(), jiff::civil::time(14, 30, 0, 0));
        assert_eq!(slot.time_zone(), &helsinki());
        assert!(days.slot(7, 0.5, 15).is_none());
        assert_eq!(
            days.slot(0, 1.0, 30).unwrap().time(),
            jiff::civil::time(23, 30, 0, 0)
        );
    }

    /// A wall-clock time the clock skips or shows twice is no one instant,
    /// and says which; any other is its instant.
    #[test]
    fn a_time_the_clock_skips_or_repeats_is_unclear() {
        let helsinki = TimeZone::get("Europe/Helsinki").unwrap();
        let at = |d: &str, t: &str| format!("{d}T{t}").parse::<DateTime>().unwrap();
        assert_eq!(
            resolve(at("2026-03-29", "03:30"), &helsinki),
            Err(Unclear::Skipped)
        );
        assert_eq!(
            resolve(at("2026-10-25", "03:30"), &helsinki),
            Err(Unclear::Twice)
        );
        let ordinary = resolve(at("2026-10-25", "10:00"), &helsinki).unwrap();
        assert_eq!(ordinary.timestamp().to_string(), "2026-10-25T08:00:00Z");
        let days = Days::new(jiff::civil::date(2026, 10, 19), 7, helsinki);
        assert_eq!(
            days.civil(6, 3.5 / 24., 30),
            Some(at("2026-10-25", "03:30"))
        );
        assert_eq!(days.civil_place(at("2026-10-25", "06:00")), Some((6, 0.25)));
        assert_eq!(days.civil_place(at("2026-10-26", "06:00")), None);
    }
}
