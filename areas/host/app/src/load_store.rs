//! The machine's load as the page shows it, from `load_show`'s answers:
//! the last day's hours as each group's share of the processor and of
//! Linux memory, the days as rows of hours with each hour's level and
//! marks, and a group's split by name. Days and hours are the user's
//! own, in the zone the page runs in.

use ahjo_app_kit::widgets::chart::{Hour, Level, Shade};
use ahjo_host_contract::commands::LoadShown;
use ahjo_host_contract::record::{HourLoad, LoadGroup, MinuteLoad};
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
        LoadGroup::System => "System and file cache",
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

/// The local midnight before `at`, for a zone `offset` seconds east.
pub fn midnight(at: u64, offset: i64) -> u64 {
    let local = at as i64 + offset * 1000;
    let day = local.div_euclid(DAY as i64) * DAY as i64;
    (day - offset * 1000).max(0) as u64
}

/// A day's label, its weekday and its date (`Tue 8`), for the local
/// midnight `at`.
pub fn day_label(at: u64, offset: i64) -> String {
    let local = (at as i64 + offset * 1000).div_euclid(1000);
    let Ok(d) = time::OffsetDateTime::from_unix_timestamp(local) else {
        return String::new();
    };
    let day = match d.weekday() {
        time::Weekday::Monday => "Mon",
        time::Weekday::Tuesday => "Tue",
        time::Weekday::Wednesday => "Wed",
        time::Weekday::Thursday => "Thu",
        time::Weekday::Friday => "Fri",
        time::Weekday::Saturday => "Sat",
        time::Weekday::Sunday => "Sun",
    };
    format!("{day} {}", d.day())
}

/// The hours each square stands for: `DAYS` local days, today last, each
/// from its midnight.
pub fn days(now: u64, offset: i64) -> Vec<u64> {
    let today = midnight(now, offset);
    (0..DAYS as u64)
        .rev()
        .map(|back| today.saturating_sub(back * DAY))
        .collect()
}

/// The squares of one measure: a row per day, each hour shaded by its
/// level, marked when something was killed for memory in it or the
/// machine started in it, striped when it is past and nothing was
/// recorded, empty while it is to come.
pub fn squares(shown: &LoadShown, m: Measure, now: u64, offset: i64) -> Vec<[Hour; 24]> {
    let by_hour: HashMap<u64, &HourLoad> = shown.hours.iter().map(|h| (h.hour, h)).collect();
    let current = hour_of(now);
    days(now, offset)
        .into_iter()
        .map(|day| {
            std::array::from_fn(|i| {
                let at = day + i as u64 * HOUR;
                let restart = shown.restarts.iter().any(|r| hour_of(*r) == at);
                if at > current {
                    return Hour::default();
                }
                let Some(h) = by_hour.get(&at).filter(|h| h.minutes > 0) else {
                    return Hour {
                        shade: Shade::Off,
                        restart,
                        problem: false,
                    };
                };
                Hour {
                    shade: m.peak(h).map_or(Shade::Off, |p| Shade::Level(Level::of(p))),
                    problem: h.oom_kills > 0,
                    restart,
                }
            })
        })
        .collect()
}

/// The hour a square stands for.
pub fn square_hour(now: u64, offset: i64, row: usize, col: usize) -> u64 {
    days(now, offset)[row] + col as u64 * HOUR
}

/// The last day by hour: its first hour, and each hour's share of the
/// processor (percent of the whole machine) and of Linux memory (bytes)
/// by group, `None` where nothing was recorded.
pub struct LastDay {
    pub start: u64,
    pub processor: [Vec<Option<f32>>; 5],
    pub memory: [Vec<Option<f32>>; 5],
}

pub fn last_day(shown: &LoadShown, now: u64) -> LastDay {
    let start = hour_of(now) + HOUR - DAY;
    let by_hour: HashMap<u64, &HourLoad> = shown.hours.iter().map(|h| (h.hour, h)).collect();
    let mut processor: [Vec<Option<f32>>; 5] = Default::default();
    let mut memory: [Vec<Option<f32>>; 5] = Default::default();
    for i in 0..24 {
        let h = by_hour.get(&(start + i * HOUR)).filter(|h| h.minutes > 0);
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
    const EET: i64 = 7200;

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
                    name: "system and file cache".into(),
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
            heavy_unnamed: None,
            minutes: None,
        }
    }

    #[test]
    fn days_are_the_users_from_midnight() {
        assert_eq!(midnight(MON + 5 * HOUR, EET), MON);
        assert_eq!(midnight(MON - 1, EET), MON - DAY);
        assert_eq!(day_label(MON, EET), "Mon 14");
        let now = MON + 10 * HOUR + 5;
        let d = days(now, EET);
        assert_eq!(d.len(), DAYS as usize);
        assert_eq!(*d.last().unwrap(), MON);
        assert_eq!(square_hour(now, EET, 7, 9), MON + 9 * HOUR);
    }

    /// An hour recorded takes its level and its marks; one past and not
    /// recorded is off, a restart still marked on it; one to come is empty.
    #[test]
    fn each_hour_is_shaded_marked_or_left() {
        let now = MON + 10 * HOUR + 5;
        let s = shown(
            vec![
                hour(MON + 8 * HOUR, 60, 90., 148),
                hour(MON + 10 * HOUR, 1, 30., 0),
            ],
            vec![MON + 9 * HOUR + 22 * 60_000],
        );
        let today = squares(&s, Measure::Processor, now, EET)[7];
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
                shade: Shade::Off,
                problem: false,
                restart: true
            }
        );
        assert_eq!(today[10].shade, Shade::Level(Level::Working));
        assert_eq!(today[11], Hour::default());
        assert_eq!(today[0].shade, Shade::Off);
        let memory = squares(&s, Measure::Linux, now, EET)[7];
        assert_eq!(memory[8].shade, Shade::Level(Level::Working), "16 of 32 GB");
        let windows = squares(&s, Measure::Windows, now, EET)[7];
        assert_eq!(windows[8].shade, Shade::Off, "not measured is not idle");
        assert!(windows[8].problem);
    }

    #[test]
    fn a_groups_split_counts_thread_hours_over_the_last_day() {
        let now = MON + 10 * HOUR + 5;
        let s = shown(
            vec![
                hour(MON - 2 * DAY, 60, 10., 0),
                hour(MON + 8 * HOUR, 60, 10., 0),
                hour(MON + 10 * HOUR, 30, 10., 0),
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
    }
}
