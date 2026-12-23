//! The brain's history, as its home tells it: which pages were worked on, day
//! by day, for the replay.

use crate::corpus::julian;
use ahjo_brain_contract::pages::DaysListed;

/// One day the brain was worked on, and the pages, by their paths now.
#[derive(Clone, Debug, PartialEq)]
pub struct Day {
    /// A Julian day, in UTC.
    pub day: i32,
    pub paths: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct History {
    /// Oldest first, only days something was done.
    pub days: Vec<Day>,
    /// Commits left out, which changed so many pages at once that they say
    /// nothing of any one of them.
    pub reshuffles: usize,
}

impl From<DaysListed> for History {
    fn from(listed: DaysListed) -> History {
        let days = listed.days.into_iter().filter_map(|it| {
            Some(Day {
                day: julian(&it.day)?,
                paths: it.pages,
            })
        });
        History {
            days: days.collect(),
            reshuffles: listed.reordered,
        }
    }
}
