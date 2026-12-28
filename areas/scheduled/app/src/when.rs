//! A time as it is typed: `130`, `2h`, `fri 9`, `3.1. 9:00`, read once
//! into the day and time it means, and how that is written back in the
//! field. What cannot be read is refused in words, never
//! guessed.

use jiff::civil::{Date, DateTime, Time, Weekday};
use jiff::{SignedDuration, ToSpan, Zoned};

use crate::quick::{MORNING, TONIGHT};

const UNREAD: &str = "Type a time, like 130, 2h or fri 9.";
const NO_SUCH_TIME: &str = "There is no such time.";
const NO_SUCH_DAY: &str = "There is no such day.";
const NEEDS_TIME: &str = "Add a time after the day, like 9:00.";
const TIME_ALONE: &str = "A repeat takes a time alone, like 9:00.";
pub const PASSED: &str = "That time has passed.";

/// Up, Down and the wheel move a time to the next of these.
const STEP_MINUTES: i32 = 15;
/// The longest "from now" read, in hours: a year.
const LONGEST_HOURS: i64 = 366 * 24;

/// The day and time `text` means at `now`, in `now`'s zone. A time alone,
/// a weekday and a date without its year are the next one coming.
pub fn read(text: &str, now: &Zoned) -> Result<DateTime, &'static str> {
    let text = text.trim().to_lowercase();
    if let Some(ahead) = from_now(&text)? {
        return now
            .checked_add(ahead)
            .map(|at| whole_minute(at.datetime()))
            .map_err(|_| UNREAD);
    }
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|word| !word.is_empty() && *word != "at")
        .collect();
    if words.is_empty() {
        return Err(UNREAD);
    }
    let here = now.datetime();
    if let Some(at) = clock(&words) {
        let at = at?;
        return next_of(here, [Ok(now.date()), now.date().tomorrow()], at);
    }
    // The day and then its time; the other way round only where that says
    // nothing: "3 jan 9" is nine on the 3rd, not three on the 9th.
    let day_first = (1..words.len()).map(|at| words.split_at(at));
    let time_first = day_first.clone().map(|(time, day)| (day, time));
    for (day_words, time_words) in day_first.chain(time_first) {
        if let (Some(day), Some(at)) = (day(day_words), clock(time_words)) {
            return day.with(at?, here);
        }
    }
    match (&words[..], day(&words)) {
        (["tonight"], _) => Day::Today.with(TONIGHT, here),
        (_, Some(Day::Tomorrow)) => Day::Tomorrow.with(MORNING, here),
        (_, Some(_)) => Err(NEEDS_TIME),
        _ => Err(UNREAD),
    }
}

/// The time of day a repeat's `text` means.
pub fn read_time(text: &str) -> Result<Time, &'static str> {
    let text = text.trim().to_lowercase();
    let words: Vec<&str> = text.split_whitespace().collect();
    clock(&words).unwrap_or(Err(TIME_ALONE))
}

/// `at` as the field shows it: the shortest of these that reads back as
/// the same time.
pub fn shown(at: DateTime, now: &Zoned) -> String {
    ["%H:%M", "%a %H:%M", "%-d %b %H:%M"]
        .into_iter()
        .map(|format| at.strftime(format).to_string())
        .find(|text| read(text, now) == Ok(at))
        .unwrap_or_else(|| at.strftime("%Y-%m-%d %H:%M").to_string())
}

/// `at` moved to the quarter after it, or before it.
pub fn step(at: DateTime, later: bool) -> Option<DateTime> {
    let past = i32::from(at.minute()) % STEP_MINUTES;
    let minutes = match (later, past) {
        (true, _) => STEP_MINUTES - past,
        (false, 0) => -STEP_MINUTES,
        (false, _) => -past,
    };
    at.checked_add(minutes.minutes()).ok()
}

fn whole_minute(at: DateTime) -> DateTime {
    at.date().at(at.hour(), at.minute(), 0, 0)
}

/// The first of `days` whose `at` is still to come.
fn next_of<const N: usize>(
    here: DateTime,
    days: [Result<Date, jiff::Error>; N],
    at: Time,
) -> Result<DateTime, &'static str> {
    let mut days = days.into_iter().flatten().peekable();
    if days.peek().is_none() {
        return Err(NO_SUCH_DAY);
    }
    days.map(|day| day.to_datetime(at))
        .find(|at| *at > here)
        .ok_or(PASSED)
}

/// `2h`, `45m`, `1h30`, `in 1 h 30 min`: none where it is not one.
fn from_now(text: &str) -> Result<Option<SignedDuration>, &'static str> {
    let said: String = text.split_whitespace().collect();
    let said = said.strip_prefix("in").unwrap_or(&said);
    let Some((first, unit, rest)) = number_and_unit(said) else {
        return Ok(None);
    };
    let is_minutes = |unit: &str| matches!(unit, "m" | "min" | "mins" | "minute" | "minutes");
    let (hours, minutes) = match unit {
        "h" | "hr" | "hrs" | "hour" | "hours" => match number_and_unit(rest) {
            None if rest.is_empty() => (first, 0),
            Some((minutes, unit, "")) if minutes < 60 && (unit.is_empty() || is_minutes(unit)) => {
                (first, minutes)
            }
            _ => return Err(UNREAD),
        },
        unit if is_minutes(unit) && rest.is_empty() => (0, first),
        _ => return Ok(None),
    };
    let minutes = hours.saturating_mul(60).saturating_add(minutes);
    if minutes == 0 || minutes > LONGEST_HOURS * 60 {
        return Err(UNREAD);
    }
    Ok(Some(SignedDuration::from_mins(minutes)))
}

/// A number, the letters after it, and what is left.
fn number_and_unit(text: &str) -> Option<(i64, &str, &str)> {
    let digits = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    let (number, rest) = text.split_at(digits);
    let letters = rest
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(rest.len());
    let (unit, rest) = rest.split_at(letters);
    Some((number.parse().ok()?, unit, rest))
}

/// A time of day: `9`, `130`, `1330`, `1:30`, `1.30`, `9pm`, `9 pm`. None
/// where the words are not one, an error where no clock shows it.
fn clock(words: &[&str]) -> Option<Result<Time, &'static str>> {
    let said = match words {
        [one] => one.to_string(),
        [one, half @ ("am" | "pm")] => format!("{one}{half}"),
        _ => return None,
    };
    let (said, half) = match (said.strip_suffix("am"), said.strip_suffix("pm")) {
        (Some(said), _) => (said, Some(0)),
        (_, Some(said)) => (said, Some(12)),
        _ => (said.as_str(), None),
    };
    let is_number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let (hour, minute) = match said.split_once([':', '.']) {
        Some((h, m)) if h.len() <= 2 && m.len() == 2 => (h, m),
        None if is_number(said) && said.len() <= 2 => (said, "0"),
        None if is_number(said) && said.len() <= 4 => said.split_at(said.len() - 2),
        _ => return None,
    };
    if !is_number(hour) || !is_number(minute) {
        return None;
    }
    let (hour, minute): (i8, i8) = (hour.parse().ok()?, minute.parse().ok()?);
    let hour = match half {
        None => hour,
        Some(half) if (1..=12).contains(&hour) => hour % 12 + half,
        Some(_) => return Some(Err(NO_SUCH_TIME)),
    };
    Some(Time::new(hour, minute, 0, 0).map_err(|_| NO_SUCH_TIME))
}

/// A day as it is typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Day {
    Today,
    Tomorrow,
    Next(Weekday),
    /// Its day and month, and its year where one was said.
    Date(i8, i8, Option<i16>),
}

impl Day {
    fn with(self, at: Time, here: DateTime) -> Result<DateTime, &'static str> {
        let today = here.date();
        match self {
            Day::Today => next_of(here, [Ok(today)], at),
            Day::Tomorrow => next_of(here, [today.tomorrow()], at),
            Day::Next(weekday) => {
                let ahead = i32::from(today.weekday().until(weekday));
                let day = |days: i32| today.checked_add(days.days());
                next_of(here, [day(ahead), day(ahead + 7)], at)
            }
            Day::Date(day, month, Some(year)) => next_of(here, [Date::new(year, month, day)], at),
            Day::Date(day, month, None) => {
                let on = |year| Date::new(year, month, day);
                next_of(here, [on(today.year()), on(today.year() + 1)], at)
            }
        }
    }
}

/// `today`, `fri`, `friday`, `3.1.`, `3.1.2027`, `2027-01-03`, `3 jan`,
/// `jan 3`, `3 jan 2027`.
fn day(words: &[&str]) -> Option<Day> {
    match words {
        ["today"] => Some(Day::Today),
        ["tomorrow"] => Some(Day::Tomorrow),
        [one] => WEEKDAYS
            .into_iter()
            .find(|(name, _)| is_short_for(one, name))
            .map(|(_, weekday)| Day::Next(weekday))
            .or_else(|| dotted(one))
            .or_else(|| {
                let date: Date = one.parse().ok()?;
                Some(Day::Date(date.day(), date.month(), Some(date.year())))
            }),
        [a, b] => {
            let (day, month) = match month(b) {
                Some(month) => (a, month),
                None => (b, month(a)?),
            };
            Some(Day::Date(
                day.trim_end_matches('.').parse().ok()?,
                month,
                None,
            ))
        }
        [day, name, year] if year.len() == 4 => Some(Day::Date(
            day.trim_end_matches('.').parse().ok()?,
            month(name)?,
            Some(year.parse().ok()?),
        )),
        _ => None,
    }
}

/// `3.1`, `3.1.` and `3.1.2027`, the day first.
fn dotted(text: &str) -> Option<Day> {
    let mut parts = text.split('.');
    let (day, month) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    let year = match parts.next() {
        None | Some("") => None,
        Some(year) if year.len() == 4 => Some(year.parse().ok()?),
        Some(_) => return None,
    };
    parts
        .next()
        .is_none()
        .then_some(Day::Date(day, month, year))
}

/// At least three letters of `name`, from its start.
fn is_short_for(said: &str, name: &str) -> bool {
    said.len() >= 3 && name.starts_with(said)
}

fn month(said: &str) -> Option<i8> {
    let at = MONTHS.iter().position(|name| is_short_for(said, name))?;
    i8::try_from(at + 1).ok()
}

const WEEKDAYS: [(&str, Weekday); 7] = [
    ("monday", Weekday::Monday),
    ("tuesday", Weekday::Tuesday),
    ("wednesday", Weekday::Wednesday),
    ("thursday", Weekday::Thursday),
    ("friday", Weekday::Friday),
    ("saturday", Weekday::Saturday),
    ("sunday", Weekday::Sunday),
];

const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::time;

    /// A Monday, late in the evening.
    const NOW: &str = "2026-12-28T23:38:20[Europe/Helsinki]";

    fn zoned(text: &str) -> Zoned {
        text.parse().unwrap()
    }

    fn at(text: &str, now: &str) -> Result<String, &'static str> {
        read(text, &zoned(now)).map(|at| at.strftime("%Y-%m-%d %H:%M").to_string())
    }

    #[test]
    fn every_way_to_type_a_time_is_read_as_it_is_said() {
        for (typed, meant) in [
            ("130", "2026-12-29 01:30"),
            ("1:30", "2026-12-29 01:30"),
            ("01:30", "2026-12-29 01:30"),
            ("1.30", "2026-12-29 01:30"),
            (" 0130 ", "2026-12-29 01:30"),
            ("2345", "2026-12-28 23:45"),
            ("23:38", "2026-12-29 23:38"),
            ("9", "2026-12-29 09:00"),
            ("9pm", "2026-12-29 21:00"),
            ("9:30 PM", "2026-12-29 21:30"),
            ("12am", "2026-12-29 00:00"),
            ("2h", "2026-12-29 01:38"),
            ("in 2 hours", "2026-12-29 01:38"),
            ("45m", "2026-12-29 00:23"),
            ("90 min", "2026-12-29 01:08"),
            ("1h30", "2026-12-29 01:08"),
            ("1 h 30 min", "2026-12-29 01:08"),
            ("fri 9", "2027-01-01 09:00"),
            ("Friday at 9:15", "2027-01-01 09:15"),
            ("9 pm fri", "2027-01-01 21:00"),
            ("mon 9", "2027-01-04 09:00"),
            ("mon 23:50", "2026-12-28 23:50"),
            ("today 2350", "2026-12-28 23:50"),
            ("tomorrow 14", "2026-12-29 14:00"),
            ("tomorrow", "2026-12-29 09:00"),
            ("3.1. 9:00", "2027-01-03 09:00"),
            ("3.1 9", "2027-01-03 09:00"),
            ("31.12. 1330", "2026-12-31 13:30"),
            ("3.10 14", "2027-10-03 14:00"),
            ("3 jan 9", "2027-01-03 09:00"),
            ("9:00 jan 3", "2027-01-03 09:00"),
            ("jan 3 9 pm", "2027-01-03 21:00"),
            ("3 Jan 2028 09:00", "2028-01-03 09:00"),
            ("3.1.2028 9", "2028-01-03 09:00"),
            ("2027-01-03 09:00", "2027-01-03 09:00"),
        ] {
            assert_eq!(at(typed, NOW), Ok(meant.to_string()), "{typed}");
        }
        let evening = "2026-12-28T19:00[Europe/Helsinki]";
        assert_eq!(at("tonight", evening), Ok("2026-12-28 20:00".into()));
    }

    #[test]
    fn what_is_not_a_coming_time_is_refused() {
        for (typed, why) in [
            ("", UNREAD),
            ("soon", UNREAD),
            ("in 130", UNREAD),
            ("0m", UNREAD),
            ("1h75", UNREAD),
            ("99999999h", UNREAD),
            ("99999999999999999999", UNREAD),
            ("tonight 9", UNREAD),
            ("25:00", NO_SUCH_TIME),
            ("1:75", NO_SUCH_TIME),
            ("2460", NO_SUCH_TIME),
            ("13pm", NO_SUCH_TIME),
            ("fri 25", NO_SUCH_TIME),
            ("fri", NEEDS_TIME),
            ("3.1.", NEEDS_TIME),
            ("3.1", NEEDS_TIME),
            ("31.2. 9", NO_SUCH_DAY),
            ("today 9", PASSED),
            ("tonight", PASSED),
            ("3.1.2026 9", PASSED),
        ] {
            assert_eq!(at(typed, NOW), Err(why), "{typed}");
        }
        assert_eq!(read_time("730"), Ok(time(7, 30, 0, 0)));
        assert_eq!(read_time("24:30"), Err(NO_SUCH_TIME));
        for typed in ["2h", "fri 9", "3.1. 9:00", ""] {
            assert_eq!(read_time(typed), Err(TIME_ALONE), "{typed}");
        }
    }

    /// From now is counted by the clock's running, a time by its face.
    #[test]
    fn a_clock_change_moves_only_what_is_counted_from_now() {
        // The clock goes from 03:00 to 04:00 on this night.
        let before = "2027-03-28T02:30[Europe/Helsinki]";
        assert_eq!(at("1h", before), Ok("2027-03-28 04:30".into()));
        assert_eq!(at("5", before), Ok("2027-03-28 05:00".into()));
        // And from 04:00 back to 03:00 on this one.
        let before = "2026-10-25T02:30[Europe/Helsinki]";
        assert_eq!(at("3h", before), Ok("2026-10-25 04:30".into()));
    }

    #[test]
    fn what_the_field_shows_reads_back_as_the_same_time() {
        let now = zoned(NOW);
        for (typed, said) in [
            ("130", "01:30"),
            ("23:38", "23:38"),
            ("fri 9", "Fri 09:00"),
            ("mon 9", "Mon 09:00"),
            ("5.1. 9", "5 Jan 09:00"),
            ("3 jan 2029 9", "2029-01-03 09:00"),
        ] {
            let at = read(typed, &now).unwrap();
            assert_eq!(shown(at, &now), said);
            assert_eq!(read(said, &now), Ok(at));
        }
        let passed: DateTime = "2026-12-01T09:00".parse().unwrap();
        assert_eq!(shown(passed, &now), "2026-12-01 09:00");
    }

    #[test]
    fn steps_go_to_the_quarter() {
        let step = |from: &str, later| {
            let at = super::step(from.parse().unwrap(), later).unwrap();
            at.strftime("%-d %H:%M").to_string()
        };
        assert_eq!(step("2026-12-28T23:38", true), "28 23:45");
        assert_eq!(step("2026-12-28T23:45", true), "29 00:00");
        assert_eq!(step("2026-12-28T23:38", false), "28 23:30");
        assert_eq!(step("2026-12-29T00:00", false), "28 23:45");
    }
}
