//! The order `hours.jsonl` is written in. Ended hours come from three
//! places at their own pace: the meter's own lines as each hour ends, the
//! hour that began before the meter (worked out from the day files), and
//! what a start fills in (everything after the last hour written). Each
//! hour is written once, after every hour before it, so the file is in
//! time order with no holes and can be read back from its end.
//!
//! [`Order`] only decides; the meter does the asking and the writing. An
//! answer that failed is asked again, all of it, when the next hour ends.
//! An hour that follows one not yet written waits while the hours between
//! are worked out from the day files, empty where nothing was recorded;
//! only a gap longer than [`MOST_GAP`] (the clock jumped) is left as it
//! is. So a fill that fails for longer than [`MOST_GAP`] leaves its gap for
//! good, said only by the meter's event.

use ahjo_host_contract::record::HourLoad;

use super::hours::HOUR_MS;

/// The longest run of hours worked out to close a gap: longer, the clock
/// jumped, and the gap stays.
pub const MOST_GAP: u64 = 31 * 24 * HOUR_MS;

/// What [`Order::ready`] has for the meter.
#[derive(Debug, Default)]
pub struct Ready {
    /// To write, oldest first.
    pub write: Vec<HourLoad>,
    /// To work out first: the hours between the last written and the
    /// next held.
    pub ask: Option<Ask>,
    /// A gap left as it is: the last hour written before it, the first
    /// after.
    pub jumped: Option<(u64, u64)>,
}

/// What the meter is to work out from the day files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    /// Every hour after the last written, before this one.
    After { before: u64 },
    /// This hour alone: it began before the meter.
    Hour(u64),
}

#[derive(Debug)]
pub struct Order {
    /// When the meter started: an hour that began before it is worked out
    /// from the day files.
    since: u64,
    /// Asks not yet answered: while any is out, ended hours wait.
    out: usize,
    /// Why the last ask failed; the next ended hour asks again.
    failed: Option<String>,
    held: Vec<HourLoad>,
    /// The first hour of each answer: an answer holds every hour the day
    /// files can give, so a gap before one is one they would not fill.
    answered_from: Vec<u64>,
}

impl Order {
    /// A meter started at `now`: first it fills in what is missing.
    pub fn start(now: u64) -> (Order, Ask) {
        let order = Order {
            since: now,
            out: 1,
            failed: None,
            held: vec![],
            answered_from: vec![],
        };
        (
            order,
            Ask::After {
                before: super::hours::hour_of(now),
            },
        )
    }

    /// An hour the meter's lines ended.
    pub fn ended(&mut self, hour: HourLoad) -> Option<Ask> {
        if hour.hour < self.since {
            self.out += 1;
            return Some(Ask::Hour(hour.hour));
        }
        let after = hour.hour + HOUR_MS;
        self.held.push(hour);
        self.failed.take().map(|_| {
            self.out += 1;
            Ask::After { before: after }
        })
    }

    /// An ask answered.
    pub fn answered(&mut self, answer: Result<Vec<HourLoad>, String>) {
        self.out = self.out.saturating_sub(1);
        match answer {
            Ok(hours) => {
                self.answered_from
                    .extend(hours.iter().map(|h| h.hour).min());
                self.held.extend(hours);
            }
            Err(why) => self.failed = Some(why),
        }
    }

    /// The hours to write now, after `last` (the last written), oldest
    /// first, each once: none while an ask is out or the last one failed.
    /// The hours after one missing wait, and the hours between are asked
    /// for.
    pub fn ready(&mut self, last: Option<u64>) -> Ready {
        let mut ready = Ready::default();
        if self.out > 0 || self.failed.is_some() {
            return ready;
        }
        let mut hours = std::mem::take(&mut self.held);
        // Stable: of two for one hour, the first kept is the meter's own.
        hours.sort_by_key(|h| h.hour);
        hours.dedup_by_key(|h| h.hour);
        let mut next = last.map(|l| l + HOUR_MS);
        let mut hours = hours.into_iter();
        while let Some(hour) = hours.next() {
            if let Some(expected) = next
                && hour.hour > expected
            {
                if hour.hour - expected > MOST_GAP || self.answered_from.contains(&hour.hour) {
                    ready.jumped = Some((expected - HOUR_MS, hour.hour));
                } else {
                    let before = hour.hour;
                    self.held.push(hour);
                    self.held.extend(hours);
                    self.out += 1;
                    ready.ask = Some(Ask::After { before });
                    return ready;
                }
            }
            next = Some(next.map_or(hour.hour + HOUR_MS, |n| n.max(hour.hour + HOUR_MS)));
            ready.write.push(hour);
        }
        self.answered_from.clear();
        ready
    }

    /// Whether hours are being worked out from the day files now.
    pub fn working(&self) -> bool {
        self.out > 0
    }

    /// Why ended hours are not written yet, while some are held for an
    /// earlier one that could not be worked out.
    pub fn held(&self) -> Option<String> {
        let why = self.failed.as_ref()?;
        let first = self.held.iter().map(|h| h.hour).min();
        Some(match first {
            Some(_) => format!(
                "{} ended hours are held until the ones before them are worked out, \
                 tried again when this hour ends: {why}",
                self.held.len()
            ),
            None => format!(
                "The hours before this one are not worked out yet, \
                 tried again when this hour ends: {why}"
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meter::hours::{HOURS, empty_hour};
    use crate::meter::store::Store;
    use ahjo_host_contract::record::HourLoad;

    const H: u64 = HOUR_MS;
    /// The meter starts a quarter into hour 10.
    const START: u64 = 10 * H + H / 4;

    fn hour(at: u64, minutes: u32) -> HourLoad {
        HourLoad {
            minutes,
            ..empty_hour(at * H)
        }
    }

    /// The meter's part: each ready hour to the store, and whether the
    /// store kept any out.
    fn write(order: &mut Order, store: &mut Store) -> bool {
        let ready = order.ready(store.last_hour());
        assert_eq!(ready.ask, None, "no gap here");
        let mut all_in = true;
        for h in ready.write {
            all_in &= store.hour(&h).unwrap();
        }
        all_in
    }

    fn written(dir: &std::path::Path) -> Vec<(u64, u32)> {
        std::fs::read_to_string(dir.join(HOURS))
            .unwrap_or_default()
            .lines()
            .map(|l| {
                let h: HourLoad = serde_json::from_str(l).unwrap();
                (h.hour / H, h.minutes)
            })
            .collect()
    }

    fn fresh(label: &str) -> (std::path::PathBuf, Store) {
        let dir = ahjo_testkit::fresh_dir(label);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir).unwrap();
        (dir, store)
    }

    /// The hour begun before the meter ends before what the start fills
    /// in is back: nothing is written until both are, then all in order.
    #[test]
    fn the_first_hour_ending_before_the_fill_waits_for_it() {
        let (dir, mut store) = fresh("order-first-before");
        let (mut order, ask) = Order::start(START);
        assert_eq!(ask, Ask::After { before: 10 * H });
        assert_eq!(order.ended(hour(10, 45)), Some(Ask::Hour(10 * H)));
        order.answered(Ok(vec![hour(10, 60)]));
        assert!(write(&mut order, &mut store));
        assert!(written(&dir).is_empty(), "the fill is still out");
        order.answered(Ok(vec![hour(8, 60), hour(9, 60)]));
        assert!(write(&mut order, &mut store));
        assert_eq!(written(&dir), [(8, 60), (9, 60), (10, 60)]);
        assert_eq!(order.ended(hour(11, 60)), None);
        assert!(write(&mut order, &mut store));
        assert_eq!(written(&dir), [(8, 60), (9, 60), (10, 60), (11, 60)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_fill_back_before_the_first_hour_ends() {
        let (dir, mut store) = fresh("order-fill-first");
        let (mut order, _) = Order::start(START);
        order.answered(Ok(vec![hour(9, 60)]));
        assert!(write(&mut order, &mut store));
        assert_eq!(written(&dir), [(9, 60)]);
        assert_eq!(order.ended(hour(10, 45)), Some(Ask::Hour(10 * H)));
        assert!(write(&mut order, &mut store));
        assert_eq!(written(&dir), [(9, 60)], "the first hour is still out");
        order.answered(Ok(vec![hour(10, 60)]));
        assert!(write(&mut order, &mut store));
        assert_eq!(written(&dir), [(9, 60), (10, 60)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A failed fill holds the hours after it, says so, and is asked
    /// again, all of it, when the next hour ends; nothing is written out
    /// of order and nothing kept out.
    #[test]
    fn a_failed_fill_is_asked_again_when_the_next_hour_ends() {
        let (dir, mut store) = fresh("order-failed");
        let (mut order, _) = Order::start(START);
        order.answered(Err("disk unreadable".into()));
        assert!(order.held().is_some_and(|w| w.contains("disk unreadable")));
        assert_eq!(order.ended(hour(10, 45)), Some(Ask::Hour(10 * H)));
        order.answered(Ok(vec![hour(10, 60)]));
        assert!(write(&mut order, &mut store));
        assert!(written(&dir).is_empty(), "held behind the failed fill");
        assert_eq!(
            order.ended(hour(11, 60)),
            Some(Ask::After { before: 12 * H })
        );
        assert_eq!(order.held(), None, "asked again");
        // The ask again works out every hour since the last written,
        // the held ones among them.
        order.answered(Ok(vec![
            hour(8, 60),
            hour(9, 60),
            hour(10, 60),
            hour(11, 60),
        ]));
        assert!(write(&mut order, &mut store), "nothing kept out");
        assert_eq!(written(&dir), [(8, 60), (9, 60), (10, 60), (11, 60)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Failed, then the node restarts before the next hour ends: the new
    /// start fills in after what was written, in order.
    #[test]
    fn a_failed_fill_then_a_restart() {
        let (dir, mut store) = fresh("order-failed-restart");
        let (mut first, _) = Order::start(START);
        first.answered(Ok(vec![hour(9, 60)]));
        assert!(write(&mut first, &mut store));
        assert_eq!(first.ended(hour(10, 45)), Some(Ask::Hour(10 * H)));
        first.answered(Err("disk unreadable".into()));
        assert_eq!(
            first.ended(hour(11, 60)),
            Some(Ask::After { before: 12 * H })
        );
        drop(first);
        drop(store);
        let mut store = Store::open(&dir).unwrap();
        let (mut second, ask) = Order::start(12 * H + H / 2);
        assert_eq!(ask, Ask::After { before: 12 * H });
        second.answered(Ok(vec![hour(10, 60), hour(11, 60)]));
        assert!(write(&mut second, &mut store));
        assert_eq!(written(&dir), [(9, 60), (10, 60), (11, 60)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The node restarts two seconds before hour 10 ends: its fill is
    /// for the hours before 10, and its first line comes after 11:00, so
    /// nothing of its own ends hour 10. Hour 11 waits while 10 is worked
    /// out from the day files, its minutes and all.
    #[test]
    fn an_hour_the_meter_never_ended_is_worked_out_before_the_next() {
        let (dir, mut store) = fresh("order-restart-at-the-hour");
        let (mut order, ask) = Order::start(11 * H - 2_000);
        assert_eq!(ask, Ask::After { before: 10 * H });
        order.answered(Ok(vec![hour(9, 60)]));
        assert!(write(&mut order, &mut store));
        assert_eq!(order.ended(hour(11, 60)), None);
        let ready = order.ready(store.last_hour());
        assert!(ready.write.is_empty(), "11 waits for 10");
        assert_eq!(ready.ask, Some(Ask::After { before: 11 * H }));
        order.answered(Ok(vec![hour(10, 59)]));
        assert!(write(&mut order, &mut store));
        assert_eq!(written(&dir), [(9, 60), (10, 59), (11, 60)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Hours with no lines between two (the machine asleep) are worked out
    /// from the day files, and come back empty: the file has no holes and
    /// a start does not want them again.
    #[test]
    fn a_gap_is_worked_out_as_empty_hours() {
        let (dir, mut store) = fresh("order-gap");
        let (mut order, _) = Order::start(START);
        order.answered(Ok(vec![hour(9, 60)]));
        assert_eq!(order.ended(hour(10, 45)), Some(Ask::Hour(10 * H)));
        order.answered(Ok(vec![hour(10, 60)]));
        assert_eq!(order.ended(hour(11, 30)), None);
        assert!(write(&mut order, &mut store));
        assert_eq!(order.ended(hour(15, 20)), None);
        let ready = order.ready(store.last_hour());
        assert_eq!(ready.ask, Some(Ask::After { before: 15 * H }));
        order.answered(Ok(vec![hour(12, 0), hour(13, 0), hour(14, 0)]));
        assert!(write(&mut order, &mut store));
        assert_eq!(
            written(&dir),
            [
                (9, 60),
                (10, 60),
                (11, 30),
                (12, 0),
                (13, 0),
                (14, 0),
                (15, 20)
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A start after more than a month off fills in only the last month:
    /// the gap before it is said and stays, and is not asked for again.
    #[test]
    fn a_start_after_long_off_fills_in_only_the_last_month() {
        let (dir, mut store) = fresh("order-long-off");
        let (mut first, _) = Order::start(START);
        first.answered(Ok(vec![hour(9, 60)]));
        assert!(write(&mut first, &mut store));
        let now = 10 * H + 24 * 50 * H;
        let (mut order, ask) = Order::start(now);
        assert_eq!(ask, Ask::After { before: now });
        // What missing() gives: the month before the start.
        let month: Vec<HourLoad> = (now - MOST_GAP..now)
            .step_by(H as usize)
            .map(|t| hour(t / H, 0))
            .collect();
        order.answered(Ok(month));
        let ready = order.ready(store.last_hour());
        assert_eq!(ready.ask, None, "not asked again");
        assert_eq!(ready.jumped, Some((9 * H, now - MOST_GAP)));
        assert_eq!(ready.write.len(), 31 * 24);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A gap longer than a month is a clock that jumped: it is said, and
    /// not filled with hundreds of empty hours.
    #[test]
    fn a_clock_that_jumped_leaves_its_gap() {
        let (dir, mut store) = fresh("order-jump");
        let (mut order, _) = Order::start(START);
        order.answered(Ok(vec![hour(9, 60)]));
        assert!(write(&mut order, &mut store));
        let later = 9 + 24 * 40;
        assert_eq!(order.ended(hour(later, 60)), None);
        let ready = order.ready(store.last_hour());
        assert_eq!(ready.ask, None);
        assert_eq!(ready.jumped, Some((9 * H, later * H)));
        for h in ready.write {
            assert!(store.hour(&h).unwrap());
        }
        assert_eq!(written(&dir), [(9, 60), (later, 60)]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
