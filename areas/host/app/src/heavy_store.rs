//! How heavy's jobs have fared, as the Machine page's column tells it:
//! from `heavy_show`'s answer, a few lines, and each of the week's days
//! for the card the entry opens. Counts and durations only.

use ahjo_host_contract::heavy::{HeavyShown, HeavyTally};
use jiff::tz::TimeZone;

use crate::software_store::{Line, Mark};

/// How long an answer stands before the page asks again: the node reads
/// on from where it stopped, so asking is cheap.
pub const FRESH: u64 = 60 * 1000;
/// A wait this long wants a look.
pub const LONG_WAIT: u64 = 10 * 60 * 1000;

/// A node's heavy jobs, as `heavy_show` last answered.
#[derive(Default)]
pub struct NodeHeavy {
    pub shown: Option<HeavyShown>,
    pub error: Option<String>,
    pub reading: bool,
    /// When it was last asked for, page time.
    pub asked_at: u64,
}

impl NodeHeavy {
    /// Whether to ask again at `now`: never asked, or the answer has stood
    /// [`FRESH`].
    pub fn stale(&self, now: u64) -> bool {
        !self.reading && (self.asked_at == 0 || now.saturating_sub(self.asked_at) >= FRESH)
    }
}

/// A wait in words: `40 s`, `12 min`, `2 h 5 min`.
pub fn wait(ms: u64) -> String {
    let s = ms / 1000;
    match s {
        0..60 => format!("{s} s"),
        60..3600 => format!("{} min", s / 60),
        _ => match s / 60 % 60 {
            0 => format!("{} h", s / 3600),
            m => format!("{} h {m} min", s / 3600),
        },
    }
}

/// A span's ends in words: `12 done, 1 failed, 1 stopped for memory`,
/// leaving out what is none; `none ended` when nothing did, and `no end
/// read` when the only ends could not be read. How many could not is
/// said once, in the answer's `not_read`, not here.
pub fn ends(t: &HeavyTally) -> String {
    let mut parts = vec![];
    if t.done > 0 {
        parts.push(format!("{} done", t.done));
    }
    if t.failed > 0 {
        parts.push(format!("{} failed", t.failed));
    }
    if t.stopped_for_memory > 0 {
        parts.push(format!("{} stopped for memory", t.stopped_for_memory));
    }
    match (parts.is_empty(), t.end_not_read) {
        (true, 0) => "none ended".into(),
        (true, _) => "no end read".into(),
        (false, _) => parts.join(", "),
    }
}

fn line(mark: Mark, words: String) -> Line {
    Line { mark, words }
}

/// The entry's lines, five at most: now, the last 24 hours' ends, the 7
/// days', the week's longest wait when it is a second or more, and what
/// was not read when something was.
pub fn lines(s: &HeavyShown) -> Vec<Line> {
    let mut out = vec![];
    let waiting = match (s.waiting, s.waiting_longest_ms) {
        (0, _) => String::new(),
        (n, Some(longest)) => format!(", {n} waiting up to {}", wait(longest)),
        (n, None) => format!(", {n} waiting"),
    };
    let long = s.waiting_longest_ms.is_some_and(|w| w >= LONG_WAIT);
    out.push(line(
        if long { Mark::Look } else { Mark::Fine },
        format!("{} running{waiting}", s.running),
    ));
    let span = |name: &str, t: &HeavyTally| {
        let bad = t.failed + t.stopped_for_memory > 0;
        line(
            if bad { Mark::Look } else { Mark::Fine },
            format!("{name}: {}", ends(t)),
        )
    };
    out.push(span("24 h", &s.day));
    out.push(span("7 days", &s.week));
    if let Some(w) = s.week.longest_wait_ms.filter(|w| *w >= 1000) {
        let long = w >= LONG_WAIT;
        out.push(line(
            if long { Mark::Look } else { Mark::Fine },
            format!("Longest wait this week {}", wait(w)),
        ));
    }
    if let Some(why) = &s.not_read {
        out.push(line(Mark::Unread, format!("Not all read: {why}")));
    }
    out
}

/// Each of the week's days in `zone`, oldest first: its start and its
/// hours' jobs summed, with the longest of their waits.
pub fn by_day(s: &HeavyShown, zone: &TimeZone) -> Vec<(u64, HeavyTally)> {
    let mut starts = crate::load_store::days(s.now, zone);
    let keep = starts.len().saturating_sub(7);
    starts.drain(..keep);
    let mut days: Vec<(u64, HeavyTally)> = starts
        .iter()
        .map(|start| (*start, HeavyTally::default()))
        .collect();
    for h in &s.hours {
        let Some(i) = starts.iter().rposition(|start| *start <= h.hour) else {
            continue;
        };
        let t = &mut days[i].1;
        t.done += h.tally.done;
        t.failed += h.tally.failed;
        t.stopped_for_memory += h.tally.stopped_for_memory;
        t.end_not_read += h.tally.end_not_read;
        t.longest_wait_ms = t.longest_wait_ms.max(h.tally.longest_wait_ms);
    }
    days
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_host_contract::heavy::HeavyHour;

    const DAY: u64 = 24 * 3_600_000;
    const NOW: u64 = 1_800_000_000_000;

    fn shown() -> HeavyShown {
        HeavyShown {
            node: "n".into(),
            now: NOW,
            waiting: 2,
            waiting_longest_ms: Some(12 * 60_000),
            running: 1,
            day: HeavyTally {
                done: 3,
                failed: 1,
                stopped_for_memory: 0,
                end_not_read: 0,
                longest_wait_ms: Some(90_000),
            },
            week: HeavyTally {
                done: 9,
                failed: 1,
                stopped_for_memory: 2,
                end_not_read: 0,
                longest_wait_ms: Some(2 * 3_600_000 + 5 * 60_000),
            },
            hours: vec![
                HeavyHour {
                    hour: NOW - 3 * DAY,
                    tally: HeavyTally {
                        stopped_for_memory: 1,
                        end_not_read: 0,
                        longest_wait_ms: Some(5_000),
                        ..HeavyTally::default()
                    },
                },
                HeavyHour {
                    hour: NOW - 3 * DAY + 3_600_000,
                    tally: HeavyTally {
                        done: 1,
                        longest_wait_ms: Some(60_000),
                        ..HeavyTally::default()
                    },
                },
                HeavyHour {
                    hour: NOW - 3_600_000,
                    tally: HeavyTally {
                        failed: 1,
                        ..HeavyTally::default()
                    },
                },
            ],
            waits_from: None,
            ends_from: None,
            not_read: None,
        }
    }

    #[test]
    fn the_entry_tells_now_the_day_and_the_week() {
        let words: Vec<(Mark, String)> = lines(&shown())
            .into_iter()
            .map(|l| (l.mark, l.words))
            .collect();
        assert_eq!(
            words,
            [
                (Mark::Look, "1 running, 2 waiting up to 12 min".into()),
                (Mark::Look, "24 h: 3 done, 1 failed".into()),
                (
                    Mark::Look,
                    "7 days: 9 done, 1 failed, 2 stopped for memory".into()
                ),
                (Mark::Look, "Longest wait this week 2 h 5 min".into()),
            ]
        );
        let mut calm = shown();
        calm.waiting = 0;
        calm.waiting_longest_ms = None;
        calm.day = HeavyTally::default();
        calm.not_read = Some("claims.jsonl: gone".into());
        let words: Vec<(Mark, String)> = lines(&calm)
            .into_iter()
            .map(|l| (l.mark, l.words))
            .collect();
        assert_eq!(words[0], (Mark::Fine, "1 running".into()));
        assert_eq!(words[1], (Mark::Fine, "24 h: none ended".into()));
        assert_eq!(
            words[4],
            (Mark::Unread, "Not all read: claims.jsonl: gone".into())
        );
    }

    #[test]
    fn each_day_of_the_week_counts_its_ends() {
        let zone = TimeZone::UTC;
        let days = by_day(&shown(), &zone);
        assert_eq!(days.len(), 7);
        assert!(days.windows(2).all(|d| d[0].0 < d[1].0), "oldest first");
        let three_back = days
            .iter()
            .find(|(start, _)| *start <= NOW - 3 * DAY && NOW - 3 * DAY < start + DAY)
            .unwrap();
        assert_eq!(
            three_back.1,
            HeavyTally {
                done: 1,
                failed: 0,
                stopped_for_memory: 1,
                end_not_read: 0,
                longest_wait_ms: Some(60_000),
            }
        );
        assert_eq!(days[6].1.failed, 1, "today's");
        assert_eq!(days[6].1.longest_wait_ms, None, "its wait not known");
        assert_eq!(wait(40_000), "40 s");
        assert_eq!(wait(3_600_000), "1 h");
        let unread = HeavyTally {
            done: 1,
            end_not_read: 2,
            ..HeavyTally::default()
        };
        assert_eq!(
            ends(&unread),
            "1 done",
            "not taken as done, and told once, in not_read"
        );
        let only_unread = HeavyTally {
            end_not_read: 1,
            ..HeavyTally::default()
        };
        assert_eq!(ends(&only_unread), "no end read");
    }
}
