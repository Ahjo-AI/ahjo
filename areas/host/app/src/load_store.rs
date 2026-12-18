//! The machine's load as the page shows it, from `load_show`'s answers:
//! the last day's hours as each group's share of the processor and of
//! Linux memory, the days as rows of hours with each hour's level and
//! marks, and a group's split by name. Days and hours are the user's
//! own, in the zone the page runs in.

use ahjo_app_kit::widgets::chart::{Hour, Level, Shade};
use ahjo_host_contract::commands::LoadShown;
use ahjo_host_contract::record::{HourLoad, LoadGroup, MinuteLoad};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use std::collections::HashMap;

pub const HOUR: u64 = 3_600_000;
pub const DAY: u64 = 24 * HOUR;
/// The days the squares show, today last.
pub const DAYS: u32 = 8;
/// How long an answer stands before the page asks again, while it shows.
pub const FRESH: u64 = 5 * 60_000;

/// The groups' names, as the legend says them.
pub fn group_name(g: LoadGroup) -> &'static str {
    match g {
        LoadGroup::AgentHarnesses => "Agent harnesses",
        LoadGroup::Desks => "Desks",
        LoadGroup::HeavyJobs => "Heavy jobs",
        LoadGroup::Services => "Services and the rest",
        LoadGroup::System => "System",
    }
}

/// Each grid: what its squares measure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Measure {
    Processor,
    Linux,
    Windows,
    Graphics,
    Waiting,
}

impl Measure {
    pub const ALL: [Measure; 5] = [
        Self::Processor,
        Self::Linux,
        Self::Windows,
        Self::Graphics,
        Self::Waiting,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Processor => "Processor · hour's peak",
            Self::Linux => "Linux memory · hour's peak",
            Self::Windows => "Windows memory · hour's peak",
            Self::Graphics => "Graphics card · busy",
            Self::Waiting => "Waiting for memory or disk",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Processor => "processor",
            Self::Linux => "linux",
            Self::Windows => "windows",
            Self::Graphics => "graphics",
            Self::Waiting => "waiting",
        }
    }

    /// The hour's peak as a percentage of what the machine has.
    pub fn peak(self, h: &HourLoad) -> Option<f32> {
        let share = |used: Option<u64>, total: Option<u64>| match (used, total) {
            (Some(u), Some(t)) if t > 0 => Some(u as f32 / t as f32 * 100.),
            _ => None,
        };
        match self {
            Self::Processor => h.processor_peak,
            Self::Linux => share(h.linux_peak, h.linux_total),
            Self::Windows => share(h.windows_peak, h.windows_total),
            Self::Graphics => h.graphics_peak,
            Self::Waiting => h.waiting_peak,
        }
    }
}

/// One node's load as last read, and the hour opened minute by minute.
#[derive(Default)]
pub struct NodeLoad {
    pub shown: Option<LoadShown>,
    /// What the last ask failed with: its code and its words.
    pub error: Option<(String, String)>,
    pub reading: bool,
    /// When it was last asked for, page time.
    pub asked_at: u64,
    pub opened: Option<Opened>,
}

/// A line said above or beside the load, and whether it is a failure.
#[derive(Debug, PartialEq)]
pub struct Note {
    pub words: String,
    pub failure: bool,
}

impl NodeLoad {
    /// Whether no hour has been summed yet: the hours are being counted,
    /// not missing.
    pub fn counting(&self) -> bool {
        self.shown
            .as_ref()
            .is_some_and(|s| s.recorded_from.is_none())
    }

    /// What is said beside what is shown: a failed ask again over an
    /// answer that still shows, and what the answer could not read.
    pub fn notes(&self) -> Vec<Note> {
        let Some(shown) = &self.shown else {
            return vec![];
        };
        let mut notes = vec![];
        if let Some((_, e)) = &self.error {
            notes.push(Note {
                words: format!("Not read again, so this is as it was: {e}"),
                failure: true,
            });
        }
        if self.counting() {
            notes.push(Note {
                words: "The hours are still being counted: each shows here once it ends.".into(),
                failure: false,
            });
        }
        if let Some(why) = &shown.restarts_unread {
            notes.push(Note {
                words: format!("Restarts not read: {why}"),
                failure: false,
            });
        }
        if let Some(why) = &shown.hours_held {
            notes.push(Note {
                words: why.clone(),
                failure: true,
            });
        }
        if let Some(why) = &shown.heavy_unnamed {
            notes.push(Note {
                words: why.clone(),
                failure: false,
            });
        }
        notes
    }
}

/// An hour opened minute by minute: its start and what came back.
pub struct Opened {
    pub hour: u64,
    pub minutes: Option<Result<Vec<MinuteLoad>, String>>,
}

impl NodeLoad {
    /// Whether to ask again at `now`: never asked, or the answer has stood
    /// [`FRESH`] or crossed into a new hour.
    pub fn stale(&self, now: u64) -> bool {
        !self.reading
            && (self.asked_at == 0
                || now.saturating_sub(self.asked_at) >= FRESH
                || now / HOUR != self.asked_at / HOUR)
    }
}

#[derive(Default)]
pub struct Loads {
    pub nodes: HashMap<String, NodeLoad>,
}

/// The hour that holds `at`.
pub fn hour_of(at: u64) -> u64 {
    at / HOUR * HOUR
}

fn zoned(at: u64, zone: &TimeZone) -> Option<jiff::Zoned> {
    Timestamp::from_millisecond(at as i64)
        .ok()
        .map(|t| t.to_zoned(zone.clone()))
}

fn ms(z: &jiff::Zoned) -> u64 {
    z.timestamp().as_millisecond().max(0) as u64
}

/// How far `zone` is ahead of UTC at `at`, in ms.
pub fn offset_at(at: u64, zone: &TimeZone) -> i64 {
    Timestamp::from_millisecond(at as i64)
        .map_or(0, |t| i64::from(zone.to_offset(t).seconds()) * 1000)
}

/// A day's label, its weekday and its date (`Tue 8`), for the day that
/// holds `at` in `zone`.
pub fn day_label(at: u64, zone: &TimeZone) -> String {
    let Some(d) = zoned(at, zone) else {
        return String::new();
    };
    let day = match d.weekday() {
        jiff::civil::Weekday::Monday => "Mon",
        jiff::civil::Weekday::Tuesday => "Tue",
        jiff::civil::Weekday::Wednesday => "Wed",
        jiff::civil::Weekday::Thursday => "Thu",
        jiff::civil::Weekday::Friday => "Fri",
        jiff::civil::Weekday::Saturday => "Sat",
        jiff::civil::Weekday::Sunday => "Sun",
    };
    format!("{day} {}", d.day())
}

/// The days the squares stand for: `DAYS` days in `zone`, today last,
/// each as its midnight. A day may be 23 or 25 hours long.
pub fn days(now: u64, zone: &TimeZone) -> Vec<u64> {
    let Some(today) = zoned(now, zone).map(|z| z.date()) else {
        return vec![];
    };
    (0..i64::from(DAYS))
        .rev()
        .filter_map(|back| {
            let date = today.checked_sub(jiff::Span::new().days(back)).ok()?;
            let z = date.to_zoned(zone.clone()).ok()?;
            Some(ms(&z))
        })
        .collect()
}

/// Where a graph from `from` to `until` is ticked: each moment the
/// user's clock reads a whole multiple of `every` (a quarter hour at the
/// least), each in its own offset, so a clock change between moves the
/// ticks after it.
pub fn ticks(from: u64, until: u64, every: u64, zone: &TimeZone) -> Vec<u64> {
    const QUARTER: u64 = 15 * 60_000;
    let mut out = vec![];
    let mut t = from.div_ceil(QUARTER) * QUARTER;
    while t < until {
        let clock = t as i64 + offset_at(t, zone);
        if clock.rem_euclid(every as i64) == 0 {
            out.push(t);
        }
        t += QUARTER;
    }
    out
}

/// The hours of the day that starts at `midnight`, by the clock hour each
/// starts in: one for most, none for the hour skipped when clocks go
/// forward, two for the hour told twice when they go back. A zone off
/// the hour by half has each hour in the clock hour it starts in.
pub fn clock_hours(midnight: u64, zone: &TimeZone) -> [Vec<u64>; 24] {
    let mut out: [Vec<u64>; 24] = Default::default();
    let Some(date) = zoned(midnight, zone).map(|z| z.date()) else {
        return out;
    };
    let next = date
        .tomorrow()
        .ok()
        .and_then(|d| d.to_zoned(zone.clone()).ok())
        .map_or(midnight + DAY, |z| ms(&z));
    let mut t = midnight.div_ceil(HOUR) * HOUR;
    while t < next {
        if let Some(z) = zoned(t, zone).filter(|z| z.date() == date) {
            out[z.hour() as usize].push(t);
        }
        t += HOUR;
    }
    out
}

/// The squares of one measure: a row per day, a square per clock hour,
/// shaded by its level, marked when something was killed for memory in
/// it or the machine started in it; past with nothing recorded, hatched
/// when the journal says the machine was off and dotted when it was up or
/// nobody can tell; empty while it is to come. The hour the clocks skip is
/// empty; the hour they tell twice is one square holding both, at the
/// higher level, with the marks of either.
pub fn squares(shown: &LoadShown, m: Measure, now: u64, zone: &TimeZone) -> Vec<[Hour; 24]> {
    let by_hour: HashMap<u64, &HourLoad> = shown.hours.iter().map(|h| (h.hour, h)).collect();
    let current = hour_of(now);
    days(now, zone)
        .into_iter()
        .map(|day| {
            let clock = clock_hours(day, zone);
            std::array::from_fn(|i| {
                let starts = &clock[i];
                let Some(first) = starts.first() else {
                    return Hour::default();
                };
                if *first > current {
                    return Hour::default();
                }
                let restart = shown.restarts.iter().any(|r| starts.contains(&hour_of(*r)));
                let recorded: Vec<&HourLoad> = starts
                    .iter()
                    .filter_map(|t| by_hour.get(t).copied())
                    .filter(|h| h.minutes > 0)
                    .collect();
                let peak = recorded
                    .iter()
                    .filter_map(|h| m.peak(h))
                    .max_by(f32::total_cmp);
                let shade = match peak {
                    Some(p) => Shade::Level(Level::of(p)),
                    None if recorded.is_empty() && off(shown, starts) => Shade::Off,
                    None => Shade::NotRecorded,
                };
                Hour {
                    shade,
                    problem: recorded.iter().any(|h| h.oom_kills > 0),
                    restart,
                }
            })
        })
        .collect()
}

/// Whether the machine was off all through the hours starting at
/// `starts`, which hold no record: the journal reaches back to them, and
/// no boot was up in them. Where the journal says nothing, nobody can
/// tell, and the hours are only not recorded.
pub fn off(shown: &LoadShown, starts: &[u64]) -> bool {
    let (Some(first), Some(last)) = (starts.first(), starts.last()) else {
        return false;
    };
    let until = last + HOUR;
    let known_from = shown.up.iter().map(|[from, _]| *from).min();
    shown.restarts_unread.is_none()
        && known_from.is_some_and(|k| k <= *first)
        && !shown
            .up
            .iter()
            .any(|[from, to]| *from < until && *to >= *first)
}

/// The hours a square stands for: one, two where the clock tells it
/// twice, none for the hour the clocks skip.
pub fn square_hours(now: u64, zone: &TimeZone, row: usize, col: usize) -> Vec<u64> {
    days(now, zone)
        .get(row)
        .map(|day| std::mem::take(&mut clock_hours(*day, zone)[col]))
        .unwrap_or_default()
}

/// The hour a square opens minute by minute: the first, where the clock
/// tells it twice; `None` for the hour the clocks skip.
pub fn square_hour(now: u64, zone: &TimeZone, row: usize, col: usize) -> Option<u64> {
    square_hours(now, zone, row, col).first().copied()
}

/// The last day by hour: its first hour, and each hour's share of the
/// processor (percent of the whole machine) and of Linux memory (bytes)
/// by group, `None` where nothing was recorded.
pub struct LastDay {
    pub start: u64,
    pub processor: [Vec<Option<f32>>; 5],
    pub memory: [Vec<Option<f32>>; 5],
    /// The Linux file cache given back when needed, over the used memory:
    /// `None` where it was not read.
    pub file_cache: Vec<Option<f32>>,
}

pub fn last_day(shown: &LoadShown, now: u64) -> LastDay {
    let start = hour_of(now) + HOUR - DAY;
    let by_hour: HashMap<u64, &HourLoad> = shown.hours.iter().map(|h| (h.hour, h)).collect();
    let mut processor: [Vec<Option<f32>>; 5] = Default::default();
    let mut memory: [Vec<Option<f32>>; 5] = Default::default();
    let mut file_cache = vec![];
    for i in 0..24 {
        let h = by_hour.get(&(start + i * HOUR)).filter(|h| h.minutes > 0);
        file_cache.push(h.and_then(|h| h.linux_file_cache).map(|c| c as f32));
        for (k, g) in LoadGroup::ALL.iter().enumerate() {
            let of = |f: fn(&ahjo_host_contract::record::LoadUse) -> f32| {
                h.map(|h| h.uses.iter().filter(|u| u.group == *g).map(f).sum::<f32>())
            };
            processor[k].push(of(|u| u.processor));
            memory[k].push(of(|u| u.memory as f32));
        }
    }
    LastDay {
        start,
        processor,
        memory,
        file_cache,
    }
}

/// One name's part of a group over the last day.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub name: String,
    /// Processor time, in hours of one thread.
    pub thread_hours: f32,
    /// Linux memory, averaged over the hours recorded.
    pub memory: u64,
}

/// A group's split by name over the last day, most processor first.
pub fn split(shown: &LoadShown, group: LoadGroup, now: u64) -> Vec<Part> {
    let start = hour_of(now) + HOUR - DAY;
    let mut parts: HashMap<&str, (f32, u64)> = HashMap::new();
    let mut hours = 0u64;
    for h in shown
        .hours
        .iter()
        .filter(|h| h.hour >= start && h.minutes > 0)
    {
        hours += 1;
        let share = h.minutes as f32 / 60.;
        for u in h.uses.iter().filter(|u| u.group == group) {
            let p = parts.entry(u.name.as_str()).or_default();
            p.0 += u.processor / 100. * shown.threads as f32 * share;
            p.1 += u.memory;
        }
    }
    let mut out: Vec<Part> = parts
        .into_iter()
        .map(|(name, (t, m))| Part {
            name: name.to_string(),
            thread_hours: t,
            memory: m / hours.max(1),
        })
        .collect();
    out.sort_by(|a, b| {
        b.thread_hours
            .total_cmp(&a.thread_hours)
            .then(b.memory.cmp(&a.memory))
            .then(a.name.cmp(&b.name))
    });
    out
}

/// The machine's Linux and Windows memory, as the newest hour read says.
pub fn totals(shown: &LoadShown) -> (Option<u64>, Option<u64>) {
    let newest = |f: fn(&HourLoad) -> Option<u64>| shown.hours.iter().rev().find_map(f);
    (newest(|h| h.linux_total), newest(|h| h.windows_total))
}

/// Bytes in a gigabyte as the load says it: 2^30, so the machine's 31
/// is the 31 its owner knows it by (`31 GB`, as the agreed picture says).
const GB: f64 = (1u64 << 30) as f64;

/// A size in whole gigabytes (`31 GB`), as the scales say it.
pub fn gb(bytes: u64) -> String {
    format!("{:.0} GB", bytes as f64 / GB)
}

/// A size to a tenth of a gigabyte under ten; none is `0 GB`.
pub fn gb_fine(bytes: u64) -> String {
    let g = bytes as f64 / GB;
    if bytes == 0 {
        "0 GB".into()
    } else if g < 10. {
        format!("{g:.1} GB")
    } else {
        format!("{g:.0} GB")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_host_contract::record::{HOURS_VERSION, LoadUse};

    /// 2026-12-14 00:00 in Helsinki (UTC+2).
    const MON: u64 = 1_797_199_200_000;
    fn helsinki() -> TimeZone {
        TimeZone::get("Europe/Helsinki").unwrap()
    }

    fn hour(at: u64, minutes: u32, cpu: f32, oom: u32) -> HourLoad {
        HourLoad {
            v: HOURS_VERSION,
            hour: at,
            minutes,
            processor_peak: Some(cpu),
            processor: Some(cpu / 2.),
            linux_peak: Some(16_000_000_000),
            linux: Some(8_000_000_000),
            linux_total: Some(32_000_000_000),
            linux_file_cache: None,
            windows_peak: None,
            windows: None,
            windows_total: None,
            graphics_peak: None,
            graphics: None,
            waiting_peak: Some(0.),
            oom_kills: oom,
            uses: vec![
                LoadUse {
                    group: LoadGroup::AgentHarnesses,
                    name: "Claude Code".into(),
                    processor: 10.,
                    memory: 4_000_000_000,
                },
                LoadUse {
                    group: LoadGroup::AgentHarnesses,
                    name: "Codex".into(),
                    processor: 5.,
                    memory: 2_000_000_000,
                },
                LoadUse {
                    group: LoadGroup::System,
                    name: "system".into(),
                    processor: 1.,
                    memory: 2_000_000_000,
                },
            ],
        }
    }

    fn shown(hours: Vec<HourLoad>, restarts: Vec<u64>) -> LoadShown {
        LoadShown {
            node: "n".into(),
            from: 0,
            until: 0,
            threads: 24,
            hours,
            recorded_from: None,
            restarts,
            restarts_unread: None,
            up: vec![],
            heavy_unnamed: None,
            hours_held: None,
            minutes: None,
        }
    }

    fn node(shown: LoadShown, error: Option<&str>) -> NodeLoad {
        NodeLoad {
            shown: Some(shown),
            error: error.map(|e| ("unavailable".into(), e.into())),
            reading: false,
            asked_at: 1,
            opened: None,
        }
    }

    /// Nothing summed yet is told as being counted, not as days off; a
    /// failed ask again is said beside the answer that still shows.
    #[test]
    fn what_is_said_beside_the_load() {
        let empty = node(shown(vec![], vec![]), None);
        assert!(empty.counting());
        assert_eq!(
            empty.notes(),
            [Note {
                words: "The hours are still being counted: each shows here once it ends.".into(),
                failure: false,
            }]
        );
        let recorded = || {
            let mut s = shown(vec![hour(MON, 60, 10., 0)], vec![]);
            s.recorded_from = Some(MON);
            s
        };
        let fresh = node(recorded(), None);
        assert!(!fresh.counting());
        assert!(fresh.notes().is_empty());
        let stale = node(recorded(), Some("the node went quiet"));
        assert_eq!(
            stale.notes(),
            [Note {
                words: "Not read again, so this is as it was: the node went quiet".into(),
                failure: true,
            }]
        );
    }

    #[test]
    fn days_are_the_users_from_midnight() {
        let zone = &helsinki();
        assert_eq!(*days(MON - 1, zone).last().unwrap(), MON - DAY);
        assert_eq!(day_label(MON, zone), "Mon 14");
        let now = MON + 10 * HOUR + 5;
        let d = days(now, zone);
        assert_eq!(d.len(), DAYS as usize);
        assert_eq!(*d.last().unwrap(), MON);
        assert_eq!(square_hour(now, zone, 7, 9), Some(MON + 9 * HOUR));
    }

    /// Across the night clocks go back (Helsinki, 25 October 2026, 04:00
    /// back to 03:00), each day starts at its own midnight and each square
    /// is its hour on the clock.
    #[test]
    fn days_hold_their_own_hours_across_a_clock_change() {
        let zone = &helsinki();
        // Tuesday 27 October 2026, 10:00 in Helsinki (UTC+2).
        let now = 1_793_052_000_000 + 10 * HOUR;
        let d = days(now, zone);
        assert_eq!(day_label(d[7], zone), "Tue 27");
        assert_eq!(day_label(d[5], zone), "Sun 25");
        // Sunday was 25 hours long; Saturday's midnight was still summer time.
        assert_eq!(d[6] - d[5], 25 * HOUR);
        assert_eq!(d[5] - d[4], DAY);
        assert_eq!(offset_at(d[4], zone), 3 * HOUR as i64);
        assert_eq!(offset_at(d[7], zone), 2 * HOUR as i64);
        // Sunday's 12:00 square is noon on the clock, 13 hours after midnight.
        assert_eq!(square_hour(now, zone, 5, 12), Some(d[5] + 13 * HOUR));
        assert_eq!(
            day_label(square_hour(now, zone, 5, 23).unwrap(), zone),
            "Sun 25"
        );
    }

    /// Ticks stand on the clock's 00, 06, 12 and 18 on each side of the
    /// night clocks go back, not at the offset the graph started in.
    #[test]
    fn ticks_follow_the_clock_across_a_change() {
        let zone = &helsinki();
        let october = 1_792_886_400_000;
        // From Saturday 12:00 local (09:00 UTC, summer) a day and a half.
        let from = october - 15 * HOUR;
        let got = ticks(from, from + 36 * HOUR, 6 * HOUR, zone);
        let utc = |h: i64| (october as i64 + h * HOUR as i64) as u64;
        assert_eq!(
            got,
            [
                utc(-15), // Sat 12:00 EEST
                utc(-9),  // Sat 18:00 EEST
                utc(-3),  // Sun 00:00 EEST
                utc(4),   // Sun 06:00 EET
                utc(10),  // Sun 12:00 EET
                utc(16),  // Sun 18:00 EET
            ]
        );
    }

    /// Helsinki's 03:00 is skipped on 29 March 2026: its square is empty,
    /// not a copy of 04:00's. On 25 October it comes twice: one square
    /// holds both, at the higher level, with the second one's marks.
    #[test]
    fn the_clock_hours_skipped_and_told_twice() {
        let zone = &helsinki();
        let level = |p: f32| Shade::Level(Level::of(p));
        // Sunday 29 March 2026: 00:00 local is 22:00 UTC the day before;
        // 03:00 local does not exist, 04:00 local is 01:00 UTC.
        let march = 1_774_742_400_000;
        let midnight = march - 2 * HOUR;
        let clock = clock_hours(midnight, zone);
        assert_eq!(clock[2], [march]);
        assert!(clock[3].is_empty());
        assert_eq!(clock[4], [march + HOUR]);
        let now = march + 2 * DAY;
        let row = days(now, zone).iter().position(|d| *d == midnight).unwrap();
        let s = shown(
            vec![hour(march, 60, 30., 0), hour(march + HOUR, 60, 90., 1)],
            vec![],
        );
        let sunday = squares(&s, Measure::Processor, now, zone)[row];
        assert_eq!(sunday[2].shade, level(30.));
        assert_eq!(sunday[3], Hour::default(), "skipped: empty");
        assert_eq!(
            sunday[4],
            Hour {
                shade: level(90.),
                problem: true,
                restart: false,
            }
        );
        assert_eq!(square_hour(now, zone, row, 3), None);

        // Sunday 25 October 2026: 00:00 local is 21:00 UTC the day
        // before; 03:00 local is 00:00 UTC, then 01:00 UTC again.
        let october = 1_792_886_400_000;
        let midnight = october - 3 * HOUR;
        let clock = clock_hours(midnight, zone);
        assert_eq!(clock[3], [october, october + HOUR]);
        assert_eq!(clock[4], [october + 2 * HOUR]);
        assert_eq!(clock.iter().map(Vec::len).sum::<usize>(), 25);
        let now = october + 2 * DAY;
        let row = days(now, zone).iter().position(|d| *d == midnight).unwrap();
        let s = shown(
            vec![hour(october, 60, 20., 0), hour(october + HOUR, 60, 60., 2)],
            vec![october + HOUR + 60_000],
        );
        let sunday = squares(&s, Measure::Processor, now, zone)[row];
        assert_eq!(
            sunday[3],
            Hour {
                shade: level(60.),
                problem: true,
                restart: true,
            },
            "the second 03:00 is not hidden"
        );
        assert_eq!(square_hour(now, zone, row, 3), Some(october));
        assert_eq!(square_hours(now, zone, row, 3), [october, october + HOUR]);
    }

    /// An hour recorded takes its level and its marks; one past and not
    /// recorded is only that, a restart still marked on it, unless the
    /// journal says the machine was off all of it; one to come is empty.
    #[test]
    fn each_hour_is_shaded_marked_or_left() {
        let now = MON + 10 * HOUR + 5;
        let mut s = shown(
            vec![
                hour(MON + 8 * HOUR, 60, 90., 148),
                hour(MON + 10 * HOUR, 1, 30., 0),
            ],
            vec![MON + 9 * HOUR + 22 * 60_000],
        );
        let today = squares(&s, Measure::Processor, now, &helsinki())[7];
        assert_eq!(
            today[8],
            Hour {
                shade: Shade::Level(Level::Full),
                problem: true,
                restart: false
            }
        );
        assert_eq!(
            today[9],
            Hour {
                shade: Shade::NotRecorded,
                problem: false,
                restart: true
            }
        );
        assert_eq!(today[10].shade, Shade::Level(Level::Working));
        assert_eq!(today[11], Hour::default());
        assert_eq!(today[0].shade, Shade::NotRecorded, "no journal");
        let memory = squares(&s, Measure::Linux, now, &helsinki())[7];
        assert_eq!(memory[8].shade, Shade::Level(Level::Working), "16 of 32 GB");
        let windows = squares(&s, Measure::Windows, now, &helsinki())[7];
        assert_eq!(
            windows[8].shade,
            Shade::NotRecorded,
            "not measured is not idle"
        );
        assert!(windows[8].problem);

        // The journal: up until 02:10, then off until the restart at 09:22.
        s.up = vec![
            [MON - 3 * DAY, MON + 2 * HOUR + 10 * 60_000],
            [MON + 9 * HOUR + 22 * 60_000, now],
        ];
        let today = squares(&s, Measure::Processor, now, &helsinki())[7];
        let row = |h: usize| today[h].shade;
        assert_eq!(row(4), Shade::Off, "between the boots");
        assert_eq!(row(9), Shade::NotRecorded, "up from the restart");
        assert_eq!(row(8), Shade::Level(Level::Full));
        let windows = squares(&s, Measure::Windows, now, &helsinki())[7];
        assert_eq!(windows[8].shade, Shade::NotRecorded, "recorded, so up");
        s.restarts_unread = Some("no journal".into());
        let today = squares(&s, Measure::Processor, now, &helsinki())[7];
        assert_eq!(today[4].shade, Shade::NotRecorded, "nobody can tell");
    }

    #[test]
    fn a_groups_split_counts_thread_hours_over_the_last_day() {
        let now = MON + 10 * HOUR + 5;
        let s = shown(
            vec![
                hour(MON - 2 * DAY, 60, 10., 0),
                hour(MON + 8 * HOUR, 60, 10., 0),
                HourLoad {
                    linux_file_cache: Some(9e9 as u64),
                    ..hour(MON + 10 * HOUR, 30, 10., 0)
                },
            ],
            vec![],
        );
        let parts = split(&s, LoadGroup::AgentHarnesses, now);
        let names: Vec<&str> = parts.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Claude Code", "Codex"]);
        // 10% of 24 threads for an hour and a half.
        assert!((parts[0].thread_hours - 3.6).abs() < 1e-4);
        assert_eq!(parts[0].memory, 4_000_000_000);
        let day = last_day(&s, now);
        assert_eq!(day.start, MON + 11 * HOUR - DAY);
        assert_eq!(day.processor[0][21], Some(15.));
        assert_eq!(day.processor[0][22], None);
        assert_eq!(day.memory[4][23], Some(2e9));
        assert_eq!(day.file_cache[23], Some(9e9), "the cache apart, over it");
        assert_eq!(day.file_cache[21], None, "an hour without the figure");
    }
}
