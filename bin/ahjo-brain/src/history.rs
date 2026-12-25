//! The brain's history by the calendar: what was worked on each day since
//! its first, the days between too, and how a span of days, and who changed
//! a page in it, are said.

use crate::corpus::julian;
use ahjo_app_kit::widgets::day_range::{Day, Range, Strip};
use ahjo_brain_contract::pages::DaysListed;
use std::collections::{BTreeMap, HashSet};

/// The Unix epoch as a Julian day, which `time` counts in.
const EPOCH: i64 = 2_440_588;

/// What was done to the pages on one day, by the paths they have now or
/// had last.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Worked {
    pub pages: Vec<String>,
    pub gone: Vec<String>,
}

impl Worked {
    pub fn count(&self) -> usize {
        self.pages.len() + self.gone.len()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct History {
    pub first: Day,
    /// Each day from the first, also those nothing was done.
    pub days: Vec<Worked>,
}

impl History {
    /// The days listed, those left out filled in, up to `today`. None when
    /// nothing was ever done.
    pub fn new(listed: DaysListed, today: Day) -> Option<History> {
        let worked = listed.days.into_iter().filter_map(|it| {
            let done = Worked {
                pages: it.pages,
                gone: it.gone,
            };
            Some((day_of(&it.day)?, done))
        });
        let mut worked: BTreeMap<Day, Worked> = worked.collect();
        let first = *worked.iter().find(|(_, done)| done.count() > 0)?.0;
        let last = (*worked.keys().next_back()?).max(today);
        let days = (first..=last).map(|day| worked.remove(&day).unwrap_or_default());
        Some(History {
            first,
            days: days.collect(),
        })
    }

    pub fn strip(&self) -> Strip {
        Strip {
            first: self.first,
            count: self.days.len(),
        }
    }

    /// Every day there is.
    pub fn whole(&self) -> Range {
        Range::between(self.first, self.strip().last())
    }

    /// `range`, held to the days there are.
    pub fn held(&self, range: Range) -> Range {
        let whole = self.whole();
        let within = |day: Day| day.clamp(whole.from, whole.to);
        Range::between(within(range.from), within(range.to))
    }

    /// Where the days of `range` are in [`Self::days`].
    pub fn within(&self, range: Range) -> std::ops::Range<usize> {
        let at = |day: Day| (day - self.first).clamp(0, self.days.len() as i64) as usize;
        at(range.from)..at(range.to + 1)
    }

    /// Each page something was done to in `range`, and on how many days.
    pub fn touched(&self, range: Range) -> BTreeMap<&str, usize> {
        let mut touched = BTreeMap::new();
        for day in &self.days[self.within(range)] {
            let pages: HashSet<&str> = (day.pages.iter().chain(&day.gone))
                .map(String::as_str)
                .collect();
            for page in pages {
                *touched.entry(page).or_default() += 1;
            }
        }
        touched
    }
}

/// `2031-02-03` as a day.
pub fn day_of(date: &str) -> Option<Day> {
    julian(date).map(|day| i64::from(day) - EPOCH)
}

/// A day as a date of the calendar.
fn date(day: Day) -> time::Date {
    let julian = i32::try_from(day + EPOCH).unwrap_or(i32::MAX);
    time::Date::from_julian_day(julian).unwrap_or(time::Date::MAX)
}

/// A day as the server reads it: `2031-02-03`.
pub fn iso(day: Day) -> String {
    let d = date(day);
    format!("{:04}-{:02}-{:02}", d.year(), u8::from(d.month()), d.day())
}

/// A day as a person writes it: `14 December`, with its year when that is
/// not the year of `today`.
pub fn day_words(day: Day, today: Day) -> String {
    let d = date(day);
    match d.year() == date(today).year() {
        true => format!("{} {}", d.day(), d.month()),
        false => format!("{} {} {}", d.day(), d.month(), d.year()),
    }
}

/// Some days as a person writes them: `14 to 20 December`, saying a month
/// and a year once where both ends share it.
pub fn words(range: Range, today: Day) -> String {
    let to = day_words(range.to, today);
    let (a, b) = (date(range.from), date(range.to));
    if a == b {
        to
    } else if (a.year(), a.month()) == (b.year(), b.month()) {
        format!("{} to {to}", a.day())
    } else if a.year() == b.year() {
        format!("{} {} to {to}", a.day(), a.month())
    } else {
        // Beside another year, this one is said too.
        let whole = |d: time::Date| format!("{} {} {}", d.day(), d.month(), d.year());
        format!("{} to {}", whole(a), whole(b))
    }
}

/// The session's name in an agent's label, `lead ($3) · claude-code · Opus 5.6`;
/// any other name whole.
fn name_in(by: &str) -> &str {
    by.split_once(" ($").map_or(by, |(name, _)| name)
}

/// Who made some changes to a page, each as its commit says it, which nothing
/// proves, or not. An agent's session goes by its name alone.
pub fn who(by: &[Option<&str>]) -> String {
    let mut named: Vec<(&str, usize)> = vec![];
    for name in by.iter().flatten().map(|by| name_in(by)) {
        match named.iter_mut().find(|(it, _)| *it == name) {
            Some((_, n)) => *n += 1,
            None => named.push((name, 1)),
        }
    }
    let unknown = by.iter().filter(|it| it.is_none()).count();
    let says = match by.len() - unknown {
        1 => "as the change itself says",
        _ => "as the changes themselves say",
    };
    let names: Vec<String> = match named.as_slice() {
        [] => return "Who changed it was not recorded.".into(),
        [(name, _)] if unknown == 0 => return format!("Changed by {name}, {says}."),
        named => (named.iter())
            .map(|(name, n)| match n {
                1 => format!("{name} once"),
                n => format!("{name} {n} times"),
            })
            .collect(),
    };
    let known = match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => names.concat(),
    };
    match unknown {
        0 => format!("Changed by {known}, {says}."),
        1 => format!("Changed by {known}, {says}. Who made the other change was not recorded."),
        n => {
            format!("Changed by {known}, {says}. Who made the other {n} changes was not recorded.")
        }
    }

    fn at(date: &str) -> Day {
        day_of(date).unwrap()
    }

    #[test]
    fn days_nothing_was_done_are_days_of_the_calendar_too() {
        assert_eq!((at("1970-01-01"), at("1970-01-02")), (0, 1));
        assert_eq!(iso(at("2032-02-29")), "2032-02-29");
        // As a server from before spans lists them, over a leap day.
        let days = listed(&[
            ("2032-02-27", &["a.md", "b.md"], &[]),
            ("2032-03-01", &["a.md"], &["c.md"]),
        ]);
        let history = History::new(days, at("2032-03-03")).unwrap();
        let counts: Vec<usize> = history.days.iter().map(Worked::count).collect();
        assert_eq!(counts, [2, 0, 0, 2, 0, 0]);
        assert_eq!(history.strip().last(), at("2032-03-03"));

        let last = Range::between(at("2032-02-28"), at("2032-03-01"));
        let touched: Vec<_> = history.touched(last).into_iter().collect();
        assert_eq!(touched, [("a.md", 1), ("c.md", 1)]);
        assert_eq!(history.touched(history.whole())["a.md"], 2);
        assert_eq!(
            history.held(Range::between(0, at("2032-02-28"))),
            Range::between(at("2032-02-27"), at("2032-02-28"))
        );
        // A brain where nothing was done has no days to choose from.
        assert_eq!(History::new(listed(&[("2032-03-01", &[], &[])]), 0), None);
    }

    #[test]
    fn days_are_said_with_their_month_and_year_once() {
        let today = at("2031-12-25");
        let said = |a: &str, b: &str| words(Range::between(at(a), at(b)), today);
        assert_eq!(said("2031-12-14", "2031-12-20"), "14 to 20 December");
        assert_eq!(said("2031-12-20", "2031-12-20"), "20 December");
        assert_eq!(
            said("2031-11-28", "2031-12-04"),
            "28 November to 4 December"
        );
        assert_eq!(said("2030-12-01", "2030-12-04"), "1 to 4 December 2030");
        assert_eq!(
            said("2030-12-28", "2031-01-04"),
            "28 December 2030 to 4 January 2031"
        );
    }

    #[test]
    fn who_changed_a_page_is_said_once_and_so_is_that_it_is_not_known() {
        let (pine, fir) = (Some("pine"), Some("fir"));
        assert_eq!(who(&[None, None]), "Who changed it was not recorded.");
        assert_eq!(who(&[pine, pine]), "Changed by pine.");
        assert_eq!(
            who(&[pine, fir, pine]),
            "Changed by pine 2 times and fir once."
        );
        assert_eq!(
            who(&[pine, None, None]),
            "Changed by pine once. Who made the other 2 changes was not recorded."
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_brain_contract::pages::DayWorked;

    fn listed(days: &[(&str, &[&str], &[&str])]) -> DaysListed {
        let owned = |it: &[&str]| it.iter().map(|it| it.to_string()).collect();
        let days = days.iter().map(|(day, pages, gone)| DayWorked {
            day: day.to_string(),
            pages: owned(pages),
            gone: owned(gone),
        });
        DaysListed {
            days: days.collect(),
            ..DaysListed::default()
        }
    }

    fn at(date: &str) -> Day {
        day_of(date).unwrap()
    }

    #[test]
    fn days_nothing_was_done_are_days_of_the_calendar_too() {
        assert_eq!((at("1970-01-01"), at("1970-01-02")), (0, 1));
        assert_eq!(iso(at("2032-02-29")), "2032-02-29");
        // As a server from before spans lists them, over a leap day.
        let days = listed(&[
            ("2032-02-27", &["a.md", "b.md"], &[]),
            ("2032-03-01", &["a.md"], &["c.md"]),
        ]);
        let history = History::new(days, at("2032-03-03")).unwrap();
        let counts: Vec<usize> = history.days.iter().map(Worked::count).collect();
        assert_eq!(counts, [2, 0, 0, 2, 0, 0]);
        assert_eq!(history.strip().last(), at("2032-03-03"));

        let last = Range::between(at("2032-02-28"), at("2032-03-01"));
        let touched: Vec<_> = history.touched(last).into_iter().collect();
        assert_eq!(touched, [("a.md", 1), ("c.md", 1)]);
        assert_eq!(history.touched(history.whole())["a.md"], 2);
        assert_eq!(
            history.held(Range::between(0, at("2032-02-28"))),
            Range::between(at("2032-02-27"), at("2032-02-28"))
        );
        // A brain where nothing was done has no days to choose from.
        assert_eq!(History::new(listed(&[("2032-03-01", &[], &[])]), 0), None);
    }

    #[test]
    fn days_are_said_with_their_month_and_year_once() {
        let today = at("2031-12-25");
        let said = |a: &str, b: &str| words(Range::between(at(a), at(b)), today);
        assert_eq!(said("2031-12-14", "2031-12-20"), "14 to 20 December");
        assert_eq!(said("2031-12-20", "2031-12-20"), "20 December");
        assert_eq!(
            said("2031-11-28", "2031-12-04"),
            "28 November to 4 December"
        );
        assert_eq!(said("2030-12-01", "2030-12-04"), "1 to 4 December 2030");
        assert_eq!(
            said("2030-12-28", "2031-01-04"),
            "28 December 2030 to 4 January 2031"
        );
    }

    #[test]
    fn who_changed_a_page_is_said_once_and_so_is_that_it_is_not_known() {
        let (pine, fir) = (Some("pine"), Some("fir"));
        assert_eq!(who(&[None, None]), "Who changed it was not recorded.");
        assert_eq!(
            who(&[pine, pine]),
            "Changed by pine, as the changes themselves say."
        );
        assert_eq!(
            who(&[pine, fir, pine]),
            "Changed by pine 2 times and fir once, as the changes themselves say."
        );
        assert_eq!(
            who(&[pine, None, Some("pine ($3) · claude-code · Opus 5.6")]),
            "Changed by pine 2 times, as the changes themselves say. \
             Who made the other change was not recorded."
        );
        assert_eq!(
            who(&[pine, None, None]),
            "Changed by pine once, as the change itself says. Who made the other 2 changes was not recorded."
        );
    }
}
