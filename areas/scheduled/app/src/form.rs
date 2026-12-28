//! The editor's model: the API speaks interval, cron and once, the editor
//! its presets (Once, Daily, Weekdays, Weekly, Monthly, Every) and Cron as
//! the way to say anything else; and the plain words a prompt is described
//! in.

use ahjo_scheduled_contract::commands::{ScheduledCopy, ScheduledCreate, ScheduledEdit};
use ahjo_scheduled_contract::schedule::{daily_or_weekly, monthly};
use ahjo_scheduled_contract::{Schedule, ScheduledPrompt, Target, schedule};
use jiff::Timestamp;

use ahjo_scheduled_contract::USER;

use crate::when;

/// An interval's length in minutes, from `every_minutes` or `duration`, as
/// the node reads it.
pub fn interval_minutes(s: &Schedule) -> Option<f64> {
    schedule::interval(s).ok().map(|d| d.as_secs_f64() / 60.)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Once,
    Daily,
    Weekdays,
    Weekly,
    Monthly,
    Every,
    Cron,
}

/// Monday first, Sunday last: (cron value, short, long).
pub const WEEKDAYS: [(u8, &str, &str); 7] = [
    (1, "Mon", "Monday"),
    (2, "Tue", "Tuesday"),
    (3, "Wed", "Wednesday"),
    (4, "Thu", "Thursday"),
    (5, "Fri", "Friday"),
    (6, "Sat", "Saturday"),
    (0, "Sun", "Sunday"),
];

#[derive(Clone, Debug, PartialEq)]
pub struct ScheduleForm {
    pub mode: Mode,
    pub every_value: String,
    /// Hours rather than minutes.
    pub every_hours: bool,
    pub time: String,
    /// Once's day, `YYYY-MM-DD`.
    pub date: String,
    pub weekdays: Vec<u8>,
    /// Monthly's day of the month, 1 to 31.
    pub day_of_month: u8,
    pub cron: String,
    pub timezone: String,
    /// The zone `Local` names, where `timezone` leaves it to the prompt's
    /// node: the node's own, as it says it. None where it does not.
    pub node_zone: Option<String>,
    /// The choices whose fields are the form's own while the editor is
    /// open: the one it opened as and each chosen since. Choosing one of
    /// them again finds its days as they were; the others start from the
    /// form's day.
    pub kept: Vec<Mode>,
    /// Why what is typed as its time gives none; `time` and `date` are then
    /// the last that did.
    pub unread: Option<&'static str>,
}

/// This computer's IANA zone, so nobody types one.
pub fn local_zone() -> String {
    #[cfg(windows)]
    if let Some(zone) = windows_zone() {
        return zone;
    }
    jiff::tz::TimeZone::system()
        .iana_name()
        .map(str::to_string)
        .unwrap_or_else(|| "UTC".into())
}

/// The IANA zone for Windows' zone key in the user's home region (#222).
/// One Windows zone covers several places ("FLE Standard Time" is Helsinki,
/// Kyiv, Riga, Sofia, Tallinn and Vilnius); jiff picks the world default,
/// so a Finnish machine would read Europe/Kiev. Windows' own ICU resolves
/// the key with the region the user set as home. `None` when any step
/// fails or the answer is a zone jiff does not know, and jiff's choice
/// stands.
#[cfg(windows)]
fn windows_zone() -> Option<String> {
    use windows_sys::Win32::Globalization::{
        GetUserDefaultGeoName, ucal_getTimeZoneIDForWindowsID,
    };
    use windows_sys::Win32::System::Time::{
        DYNAMIC_TIME_ZONE_INFORMATION, GetDynamicTimeZoneInformation,
    };
    // SAFETY: each call writes at most the capacity it is given into a
    // buffer owned here, and the strings passed in are NUL-terminated.
    unsafe {
        let mut info: DYNAMIC_TIME_ZONE_INFORMATION = std::mem::zeroed();
        if GetDynamicTimeZoneInformation(&mut info) == u32::MAX {
            return None;
        }
        let key = &info.TimeZoneKeyName;
        let key_len = key.iter().position(|&c| c == 0).unwrap_or(key.len());
        let mut geo = [0u16; 16];
        let geo_len = GetUserDefaultGeoName(geo.as_mut_ptr(), geo.len() as i32);
        let mut region: Vec<u8> = match geo_len {
            n if n > 1 => String::from_utf16(&geo[..n as usize - 1])
                .ok()?
                .into_bytes(),
            _ => b"001".to_vec(),
        };
        region.push(0);
        let mut id = [0u16; 64];
        let mut status = 0;
        let n = ucal_getTimeZoneIDForWindowsID(
            key.as_ptr(),
            key_len as i32,
            region.as_ptr(),
            id.as_mut_ptr(),
            id.len() as i32,
            &mut status,
        );
        if status > 0 || n <= 0 || n as usize > id.len() {
            return None;
        }
        let zone = String::from_utf16(&id[..n as usize]).ok()?;
        ahjo_core::zone::named(&zone).map(|_| zone)
    }
}

impl Default for ScheduleForm {
    fn default() -> Self {
        ScheduleForm {
            mode: Mode::Daily,
            every_value: "30".into(),
            every_hours: false,
            time: "09:00".into(),
            date: jiff::Zoned::now()
                .date()
                .tomorrow()
                .map_or_else(|_| String::new(), |d| d.to_string()),
            weekdays: vec![1, 2, 3, 4, 5],
            day_of_month: 1,
            cron: "0 9 * * *".into(),
            timezone: local_zone(),
            node_zone: None,
            kept: vec![],
            unread: None,
        }
    }
}

fn parse_time(time: &str) -> Option<(u32, u32)> {
    let (h, m) = time.trim().split_once(':')?;
    if h.is_empty() || h.len() > 2 || m.len() != 2 {
        return None;
    }
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h <= 23 && m <= 59).then_some((h, m))
}

fn sort_days(days: &[u8]) -> Vec<u8> {
    let order = |d: &u8| WEEKDAYS.iter().position(|w| w.0 == *d).unwrap_or(9);
    let mut out: Vec<u8> = days.iter().map(|d| if *d == 7 { 0 } else { *d }).collect();
    out.sort_by_key(order);
    out.dedup();
    out
}

/// Mon to Fri, the Weekdays preset's days.
fn is_weekdays(days: &[u8]) -> bool {
    days.len() == 5 && (1..=5).all(|d| days.contains(&d))
}

impl ScheduleForm {
    /// The days the week's letters show pressed: every day for Daily,
    /// Monday to Friday for Weekdays, Weekly's own; none for the rest.
    pub fn days(&self) -> Vec<u8> {
        match self.mode {
            Mode::Daily => WEEKDAYS.iter().map(|d| d.0).collect(),
            Mode::Weekdays => vec![1, 2, 3, 4, 5],
            Mode::Weekly => sort_days(&self.weekdays),
            _ => vec![],
        }
    }

    /// A day's letter pressed while Weekly: that day goes or comes, and
    /// the last day stays, so Weekly always has one. The Repeat choice
    /// stays Weekly; the read-back says what the days add up to.
    pub fn press_day(&mut self, day: u8) {
        let mut days = sort_days(&self.weekdays);
        match days.iter().position(|d| *d == day) {
            Some(_) if days.len() == 1 => {}
            Some(i) => {
                days.remove(i);
            }
            None => days.push(day),
        }
        self.mode = Mode::Weekly;
        self.weekdays = sort_days(&days);
    }

    /// The day the choices are read from: the day pressed for a new
    /// prompt, the next send's day for one being edited.
    fn day(&self) -> Option<jiff::civil::Date> {
        self.date.trim().parse().ok()
    }

    /// One Repeat choice made. The first time while the editor is open,
    /// Weekly starts on the form's day ("Weekly on Thursday"), Monthly on
    /// its day of the month ("Monthly on the 10th") and Cron from what the
    /// form says now; a choice the form opened as or was given before keeps
    /// its own days and text (`kept`), so trying another choice and coming
    /// back rewrites nothing.
    pub fn choose(&mut self, mode: Mode) {
        if mode == self.mode {
            return;
        }
        let day = self.day();
        let own = self.kept.contains(&mode);
        if !own {
            self.kept.push(mode);
        }
        match mode {
            _ if own => {}
            Mode::Weekly => {
                if let Some(d) = day {
                    self.weekdays = vec![d.weekday().to_sunday_zero_offset() as u8];
                }
            }
            Mode::Monthly => {
                if let Some(d) = day {
                    self.day_of_month = d.day() as u8;
                }
            }
            Mode::Cron => {
                let now = self.schedule();
                if now.kind == "cron" && self.error().is_none() {
                    self.cron = now.expression;
                }
            }
            _ => {}
        }
        self.mode = mode;
    }

    /// A Repeat choice in words, read from the form's day: "Weekly on
    /// Thursday", "Monthly on the 10th".
    pub fn repeat_words(&self, mode: Mode) -> String {
        let mut chosen = self.clone();
        chosen.choose(mode);
        let day = |d: u8| WEEKDAYS.iter().find(|w| w.0 == d).map_or("?", |w| w.2);
        match mode {
            Mode::Once => "Does not repeat".into(),
            Mode::Daily => "Every day".into(),
            Mode::Weekdays => "Every weekday".into(),
            Mode::Weekly => match chosen.days()[..] {
                [one] => format!("Weekly on {}", day(one)),
                ref days => format!(
                    "Weekly on {}",
                    days.iter().map(|d| day(*d)).collect::<Vec<_>>().join(", ")
                ),
            },
            Mode::Monthly => format!("Monthly on the {}", ordinal(chosen.day_of_month as u32)),
            Mode::Every => "Every few minutes or hours".into(),
            Mode::Cron => "Cron".into(),
        }
    }

    /// Whether a time of day is asked for: Every and Cron have none.
    pub fn has_time(&self) -> bool {
        !matches!(self.mode, Mode::Every | Mode::Cron)
    }

    /// `now` on the clock its times are read on.
    pub fn clock(&self, now: Timestamp) -> jiff::Zoned {
        let zone = schedule::zone(self.zone_name()).unwrap_or(jiff::tz::TimeZone::UTC);
        now.to_zoned(zone)
    }

    /// Its day and time as they are written, whether or not its zone's
    /// clock shows them.
    fn written(&self) -> Option<jiff::civil::DateTime> {
        let (h, m) = parse_time(&self.time)?;
        Some(self.day()?.at(h as i8, m as i8, 0, 0))
    }

    /// Goes once, at `at` on its zone's clock.
    pub fn set_once(&mut self, at: jiff::civil::DateTime) {
        self.mode = Mode::Once;
        self.date = at.date().to_string();
        self.time = at.strftime("%H:%M").to_string();
        // What a repeat chosen later starts from.
        if !self.kept.contains(&Mode::Cron) {
            self.cron = format!("{} {} * * *", at.minute(), at.hour());
        }
        self.unread = None;
    }

    /// `text` typed as its time at `now`: a day and a time for Once, a time
    /// alone for a repeat. What cannot be read leaves both as they were.
    pub fn type_time(&mut self, text: &str, now: Timestamp) {
        let read = if self.mode == Mode::Once {
            when::read(text, &self.clock(now)).map(|at| self.set_once(at))
        } else {
            when::read_time(text).map(|at| self.time = at.strftime("%H:%M").to_string())
        };
        self.unread = read.err();
    }

    /// The time moved to the quarter after it or before it; whether it
    /// moved. Once stays in what is to come: a time that has passed goes on
    /// to the next quarter from now.
    pub fn step_time(&mut self, later: bool, now: Timestamp) -> bool {
        let Some(to) = self.written().and_then(|at| when::step(at, later)) else {
            return false;
        };
        if self.mode != Mode::Once {
            self.time = to.strftime("%H:%M").to_string();
            self.unread = None;
            return true;
        }
        let here = self.clock(now).datetime();
        let to = match to > here {
            true => Some(to),
            false => when::step(here, true).filter(|_| later),
        };
        if let Some(to) = to {
            self.set_once(to);
        }
        to.is_some()
    }

    /// Its time as the field shows it.
    pub fn time_shown(&self, now: Timestamp) -> String {
        match self.written() {
            Some(at) if self.mode == Mode::Once => when::shown(at, &self.clock(now)),
            _ => self.time.clone(),
        }
    }

    /// What the editor reads back: why the form cannot be saved, or when it
    /// goes in words, and how far off that is or the next day it repeats
    /// on, after `now`.
    pub fn read_back(&self, now: Timestamp) -> Result<(String, Option<String>), &'static str> {
        if let Some(why) = self.error() {
            return Err(why);
        }
        if let (Mode::Once, Ok(at)) = (self.mode, self.once_at()) {
            let words = self.clock(at).strftime("%a %-d %b at %H:%M").to_string();
            let far = if at <= now {
                when::PASSED.into()
            } else {
                // From the minute it is: times are whole minutes, so an
                // hour ahead reads as an hour.
                let minute = now.as_second().div_euclid(60) * 60;
                countdown(Some(at), Timestamp::from_second(minute).unwrap_or(now))
            };
            return Ok((words, Some(far)));
        }
        let Some(s) = self.read_schedule() else {
            return Ok((describe(&self.schedule()), None));
        };
        let words = describe(&s);
        let next = match (self.mode, schedule::next_send(&s, now)) {
            (Mode::Once | Mode::Every, _) | (_, Err(_)) => return Ok((words, None)),
            (mode, Ok(at)) => {
                let zone = schedule::zone(&s.timezone).unwrap_or(jiff::tz::TimeZone::UTC);
                let format = if mode == Mode::Cron {
                    "%a %-d %b %H:%M"
                } else {
                    "%a %-d %b"
                };
                at.to_zoned(zone).strftime(format).to_string()
            }
        };
        Ok((words, Some(format!("next {next}"))))
    }

    pub fn error(&self) -> Option<&'static str> {
        if self.timezone.trim().is_empty() {
            return Some("Timezone is required.");
        }
        if let Some(why) = self.unread.filter(|_| self.has_time()) {
            return Some(why);
        }
        match self.mode {
            Mode::Every => match self.every_value.trim().parse::<f64>() {
                Ok(v) if v.is_finite() && v > 0. => {
                    (self.every_hours && v > 24. * 30.).then_some("Interval is too long.")
                }
                _ => Some("Interval must be a positive number."),
            },
            Mode::Daily | Mode::Weekdays | Mode::Monthly | Mode::Once
                if parse_time(&self.time).is_none() =>
            {
                Some("Time must be HH:MM.")
            }
            Mode::Daily | Mode::Weekdays => None,
            Mode::Monthly => {
                (!(1..=31).contains(&self.day_of_month)).then_some("Pick a day of the month.")
            }
            Mode::Once => self.once_at().err(),
            Mode::Weekly if parse_time(&self.time).is_none() => Some("Time must be HH:MM."),
            Mode::Weekly => self.weekdays.is_empty().then_some("Pick at least one day."),
            Mode::Cron => (self.cron.split_whitespace().count() != 5)
                .then_some("Cron needs five fields: minute hour day month weekday."),
        }
    }

    /// The schedule as its node reads it, `Local` named: what its times
    /// are worked out from, never what is saved. None where they are not
    /// known ([`schedule::as_read_on`]).
    pub fn read_schedule(&self) -> Option<Schedule> {
        schedule::as_read_on(&self.schedule(), self.node_zone.as_deref())
    }

    /// The zone its times are written in: its own, or the one its node
    /// names for `Local`.
    pub fn zone_name(&self) -> &str {
        let zone = self.timezone.trim();
        match &self.node_zone {
            Some(node) if schedule::is_local(zone) => node,
            _ => zone,
        }
    }

    /// Once's time: its date and time read in its zone. A time the clock
    /// skips or shows twice there is refused, as the node would.
    pub fn once_at(&self) -> Result<Timestamp, &'static str> {
        let date: jiff::civil::Date = self
            .date
            .trim()
            .parse()
            .map_err(|_| "Date must be YYYY-MM-DD.")?;
        let (h, m) = parse_time(&self.time).ok_or("Time must be HH:MM.")?;
        let zone = schedule::zone(self.zone_name()).map_err(|_| "Unknown timezone.")?;
        let civil = date.at(h as i8, m as i8, 0, 0);
        zone.to_ambiguous_timestamp(civil)
            .unambiguous()
            .map_err(|_| "The clock skips that time or shows it twice that day.")
    }

    /// The schedule with one of its sends, at `from`, dragged to `to`, both
    /// read in the schedule's zone: Once goes to that day and time; Daily
    /// and Weekdays keep their days at the new time; Weekly gives `from`'s
    /// weekday up for `to`'s; Monthly takes `to`'s day of the month.
    /// Every and Cron do not move by dragging, nor does a repeat whose
    /// node does not say its zone (`None`): edit them.
    pub fn moved(&self, from: Timestamp, to: Timestamp) -> Option<ScheduleForm> {
        self.read_schedule()?;
        let zone = schedule::zone(self.zone_name()).ok()?;
        let (from, to) = (from.to_zoned(zone.clone()), to.to_zoned(zone));
        let mut moved = self.clone();
        moved.time = format!("{:02}:{:02}", to.hour(), to.minute());
        match self.mode {
            Mode::Every | Mode::Cron => return None,
            Mode::Daily | Mode::Weekdays => {}
            Mode::Once => moved.date = to.date().to_string(),
            Mode::Weekly => {
                let day = |z: &jiff::Zoned| z.weekday().to_sunday_zero_offset() as u8;
                moved.weekdays.retain(|d| *d != day(&from));
                moved.weekdays.push(day(&to));
                moved.weekdays.sort_unstable();
                moved.weekdays.dedup();
            }
            Mode::Monthly => moved.day_of_month = to.day() as u8,
        }
        Some(moved)
    }

    /// A preset filled from a slot pressed in the calendar: its day and
    /// time, its weekday, its day of the month.
    pub fn at_slot(slot: &jiff::Zoned) -> ScheduleForm {
        let weekday = slot.date().weekday().to_sunday_zero_offset() as u8;
        ScheduleForm {
            mode: Mode::Once,
            time: format!("{:02}:{:02}", slot.hour(), slot.minute()),
            date: slot.date().to_string(),
            weekdays: vec![weekday],
            day_of_month: slot.day() as u8,
            cron: format!("{} {} * * *", slot.minute(), slot.hour()),
            timezone: slot
                .time_zone()
                .iana_name()
                .map_or_else(local_zone, str::to_string),
            ..ScheduleForm::default()
        }
    }

    pub fn schedule(&self) -> Schedule {
        let timezone = match self.timezone.trim() {
            "" => "UTC".to_string(),
            z => z.to_string(),
        };
        let (h, m) = parse_time(&self.time).unwrap_or((9, 0));
        match self.mode {
            Mode::Once => Schedule {
                kind: "once".into(),
                at: self.once_at().ok(),
                timezone,
                ..Schedule::default()
            },
            Mode::Weekdays => Schedule {
                kind: "cron".into(),
                expression: format!("{m} {h} * * 1-5"),
                timezone,
                ..Schedule::default()
            },
            Mode::Monthly => Schedule {
                kind: "cron".into(),
                expression: format!("{m} {h} {} * *", self.day_of_month),
                timezone,
                ..Schedule::default()
            },
            Mode::Every => {
                let v: f64 = self.every_value.trim().parse().unwrap_or(0.);
                let minutes = if self.every_hours { v * 60. } else { v };
                Schedule {
                    kind: "interval".into(),
                    every_minutes: minutes.round() as i64,
                    timezone,
                    ..Schedule::default()
                }
            }
            Mode::Cron => Schedule {
                kind: "cron".into(),
                expression: self.cron.trim().into(),
                timezone,
                ..Schedule::default()
            },
            Mode::Daily | Mode::Weekly => {
                let days = if self.mode == Mode::Weekly {
                    sort_days(&self.weekdays)
                        .iter()
                        .map(u8::to_string)
                        .collect::<Vec<_>>()
                        .join(",")
                } else {
                    "*".into()
                };
                Schedule {
                    kind: "cron".into(),
                    expression: format!("{m} {h} * * {days}"),
                    timezone,
                    ..Schedule::default()
                }
            }
        }
    }

    /// The form for a schedule kept on a node whose own zone is
    /// `node_zone`, its choice kept as it opened.
    pub fn of(s: &Schedule, node_zone: Option<&str>) -> ScheduleForm {
        let mut form = ScheduleForm::read(s, node_zone);
        form.kept = vec![form.mode];
        form
    }

    fn read(s: &Schedule, node_zone: Option<&str>) -> ScheduleForm {
        let base = ScheduleForm {
            node_zone: node_zone.map(str::to_owned),
            ..ScheduleForm::default()
        };
        // A file that names no zone leaves it to the node, as `Local` does.
        let timezone = match s.timezone.trim() {
            "" => "Local".to_string(),
            z => z.to_string(),
        };
        if s.kind == "interval" {
            // A duration that is not whole minutes shows rounded; it is
            // kept as it was unless When is changed (`PromptForm::opened`).
            let minutes = interval_minutes(s).map_or(30, |m| (m.round() as i64).max(1));
            let hours = minutes >= 60 && minutes % 60 == 0;
            return ScheduleForm {
                mode: Mode::Every,
                every_value: (if hours { minutes / 60 } else { minutes }).to_string(),
                every_hours: hours,
                timezone,
                ..base
            };
        }
        if let Some(at) = schedule::once(s) {
            let named = ScheduleForm {
                timezone: timezone.clone(),
                ..base.clone()
            };
            let local = schedule::zone(named.zone_name())
                .map(|z| at.to_zoned(z))
                .unwrap_or_else(|_| at.to_zoned(jiff::tz::TimeZone::UTC));
            return ScheduleForm {
                mode: Mode::Once,
                time: format!("{:02}:{:02}", local.hour(), local.minute()),
                date: local.date().to_string(),
                timezone,
                ..base
            };
        }
        let expression = s.expression.trim();
        if let Some((h, m, d)) = monthly(expression) {
            return ScheduleForm {
                mode: Mode::Monthly,
                time: format!("{h:02}:{m:02}"),
                day_of_month: d,
                cron: expression.into(),
                timezone,
                ..base
            };
        }
        match daily_or_weekly(expression) {
            Some((h, m, Some(days))) if is_weekdays(&sort_days(&days)) => ScheduleForm {
                mode: Mode::Weekdays,
                time: format!("{h:02}:{m:02}"),
                weekdays: sort_days(&days),
                cron: expression.into(),
                timezone,
                ..base
            },
            Some((h, m, None)) => ScheduleForm {
                mode: Mode::Daily,
                time: format!("{h:02}:{m:02}"),
                cron: expression.into(),
                timezone,
                ..base
            },
            Some((h, m, Some(days))) => ScheduleForm {
                mode: Mode::Weekly,
                time: format!("{h:02}:{m:02}"),
                weekdays: sort_days(&days),
                cron: expression.into(),
                timezone,
                ..base
            },
            None => ScheduleForm {
                mode: Mode::Cron,
                cron: if expression.is_empty() {
                    base.cron.clone()
                } else {
                    expression.into()
                },
                timezone,
                ..base
            },
        }
    }
}

/// The plain words a prompt card shows, CHROTE's `describeSchedule`.
pub fn describe(s: &Schedule) -> String {
    if let Some(at) = schedule::once(s) {
        let zone = schedule::zone(&s.timezone).unwrap_or(jiff::tz::TimeZone::UTC);
        return format!("Once, {}", at.to_zoned(zone).strftime("%a %-d %b at %H:%M"));
    }
    if s.kind == "interval" {
        let Some(exact) = interval_minutes(s) else {
            return "No schedule".into();
        };
        if exact.fract() != 0. {
            return format!("Every {}", s.duration.trim());
        }
        let m = exact as i64;
        if m % 60 == 0 && m >= 60 {
            let h = m / 60;
            return if h == 1 {
                "Every hour".into()
            } else {
                format!("Every {h} hours")
            };
        }
        return if m == 1 {
            "Every minute".into()
        } else {
            format!("Every {m} minutes")
        };
    }
    let expression = s.expression.trim();
    match daily_or_weekly(expression) {
        Some((h, m, None)) => format!("Daily at {h:02}:{m:02}"),
        Some((h, m, Some(days))) => {
            let days = sort_days(&days);
            let weekdays = days.len() == 5 && (1..=5).all(|d| days.contains(&d));
            let when = if weekdays {
                "Weekdays".to_string()
            } else if let [one] = days[..] {
                let day = WEEKDAYS.iter().find(|w| w.0 == one).map_or("?", |w| w.2);
                format!("Weekly on {day}")
            } else {
                days.iter()
                    .map(|d| WEEKDAYS.iter().find(|w| w.0 == *d).map_or("?", |w| w.1))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            format!("{when} at {h:02}:{m:02}")
        }
        None if expression.is_empty() => "No schedule".into(),
        None => cron_words(expression).unwrap_or_else(|| format!("Cron {expression}")),
    }
}

/// The cron shapes people write that read as a sentence: every N minutes
/// or hours, at a minute past each hour, a day of each month. `None` for
/// the rest, which keep their cron text.
fn cron_words(expression: &str) -> Option<String> {
    let f: Vec<&str> = expression.split_whitespace().collect();
    let [minute, hour, day, month, weekday] = f[..] else {
        return None;
    };
    if month != "*" {
        return None;
    }
    let num = |s: &str, most: u32| s.parse::<u32>().ok().filter(|n| *n <= most);
    let step = |s: &str| match s {
        "*" => Some(1),
        s => s.strip_prefix("*/")?.parse::<u32>().ok().filter(|n| *n > 0),
    };
    let every = |n: u32, one: &str, many: &str| match n {
        1 => format!("Every {one}"),
        n => format!("Every {n} {many}"),
    };
    let when = match (step(minute), num(minute, 59), step(hour), num(hour, 23)) {
        // `*/15 * …`: every so many minutes.
        (Some(n), _, Some(1), _) => every(n, "minute", "minutes"),
        // `0 */3 …`, `30 * …`: every so many hours, at a minute past.
        (_, Some(m), Some(n), _) => match m {
            0 => every(n, "hour", "hours"),
            m => format!("{} at :{m:02}", every(n, "hour", "hours")),
        },
        // `30 9 1 * *`: a day of each month.
        (_, Some(m), _, Some(h)) if weekday == "*" => {
            let d = num(day, 31).filter(|d| *d > 0)?;
            return Some(format!("Monthly on the {} at {h:02}:{m:02}", ordinal(d)));
        }
        _ => return None,
    };
    if day != "*" {
        return None;
    }
    match weekday {
        "*" => Some(when),
        "1-5" => Some(format!("{when} on weekdays")),
        "0,6" | "6,0" => Some(format!("{when} at weekends")),
        _ => None,
    }
}

/// 1st, 2nd, 3rd, 4th, 11th, 21st.
fn ordinal(n: u32) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// `in 2h 5m`, `due now`: liveness as words.
pub fn countdown(at: Option<Timestamp>, now: Timestamp) -> String {
    let Some(at) = at else {
        return String::new();
    };
    let seconds = (at.as_millisecond() - now.as_millisecond() + 500).div_euclid(1000);
    if seconds <= 0 {
        return "due now".into();
    }
    let (d, h, m) = (
        seconds / 86_400,
        seconds % 86_400 / 3_600,
        seconds % 3_600 / 60,
    );
    if d > 0 {
        format!("in {d}d {h}h")
    } else if h > 0 && m > 0 {
        format!("in {h}h {m}m")
    } else if h > 0 {
        format!("in {h}h")
    } else if m > 0 {
        format!("in {m}m")
    } else {
        "in <1m".into()
    }
}

/// `2h ago`, `just now`: how long since a send.
pub fn ago(at: Timestamp, now: Timestamp) -> String {
    let seconds = (now.as_millisecond() - at.as_millisecond()).div_euclid(1000);
    let (d, h, m) = (seconds / 86_400, seconds / 3_600, seconds / 60);
    if d > 0 {
        format!("{d}d ago")
    } else if h > 0 {
        format!("{h}h ago")
    } else if m > 0 {
        format!("{m}m ago")
    } else {
        "just now".into()
    }
}

/// `09:00` today, `Nov 9, 09:00` any other day, in this computer's zone.
pub fn when(at: Option<Timestamp>) -> String {
    let zone = jiff::tz::TimeZone::system();
    when_on(at, Timestamp::now().to_zoned(zone.clone()).date(), zone)
}

/// [`when`] with today and the zone given.
pub fn when_on(
    at: Option<Timestamp>,
    today: jiff::civil::Date,
    zone: jiff::tz::TimeZone,
) -> String {
    let Some(at) = at else {
        return "—".into();
    };
    let at = at.to_zoned(zone);
    let format = if at.date() == today {
        "%H:%M"
    } else {
        "%b %-d, %H:%M"
    };
    at.strftime(format).to_string()
}

/// How a send went, in words: `ok`, or `failed` and why. The node's reason
/// leads with what kind of failure it was, which the page has just said.
pub fn result(status: &str, message: &str) -> String {
    if status == ahjo_scheduled_contract::SUCCESS {
        return "ok".into();
    }
    if status.is_empty() {
        return "unknown".into();
    }
    let why = message.replace("scheduled prompt target not found: ", "");
    let said = if status == "error" { "failed" } else { status };
    if why.is_empty() {
        said.to_string()
    } else {
        format!("{said}: {why}")
    }
}

/// The editor: a new prompt or one being edited, on the node it lives on.
#[derive(Clone, Debug, PartialEq)]
pub struct PromptForm {
    pub node: String,
    /// `None` for a new prompt.
    pub id: Option<String>,
    pub name: String,
    pub prompt: String,
    pub targets: Vec<Target>,
    pub schedule: ScheduleForm,
    /// The form the prompt's schedule opened as: an edit leaves the
    /// schedule to the node unless the form's When was changed, so a cadence
    /// the form cannot say (a `duration`, a zone left to the node) is never
    /// rewritten.
    pub opened: Option<ScheduleForm>,
    /// The prompt this form duplicates: nothing is saved until the form is,
    /// and then it is that prompt's copy (`scheduled_copy`, paused, enabled
    /// as it was) with the form's changes.
    pub copy_of: Option<String>,
    /// The prompt as it was opened, so a name that was its first line
    /// follows an edited first line.
    pub opened_prompt: Option<String>,
}

/// A prompt's name when none is given: its first line, without Markdown's
/// heading marks, at most 60 characters.
pub fn name_of(prompt: &str) -> String {
    let line = prompt.trim().lines().next().unwrap_or("");
    line.trim_start_matches('#')
        .trim()
        .chars()
        .take(60)
        .collect()
}

impl PromptForm {
    pub fn new(node: &str, targets: Vec<Target>) -> PromptForm {
        PromptForm {
            node: node.into(),
            id: None,
            name: String::new(),
            prompt: String::new(),
            targets,
            schedule: ScheduleForm::default(),
            opened: None,
            copy_of: None,
            opened_prompt: None,
        }
    }

    /// A copy of `t`, named as its copy, saved paused.
    pub fn duplicate(node: &str, t: &ScheduledPrompt, node_zone: Option<&str>) -> PromptForm {
        PromptForm {
            id: None,
            name: format!("{} (copy)", t.name),
            copy_of: Some(t.id.clone()),
            ..PromptForm::edit(node, t, node_zone)
        }
    }

    /// `t` as `node`, whose own zone is `node_zone`, keeps it.
    pub fn edit(node: &str, t: &ScheduledPrompt, node_zone: Option<&str>) -> PromptForm {
        let mut schedule = ScheduleForm::of(&t.schedule, node_zone);
        // The Repeat choices read their day from the next send.
        if let (Some(next), Ok(zone)) = (t.next_send, schedule::zone(schedule.zone_name()))
            && schedule.mode != Mode::Once
        {
            schedule.date = next.to_zoned(zone).date().to_string();
        }
        PromptForm {
            node: node.into(),
            id: Some(t.id.clone()),
            name: t.name.clone(),
            prompt: t.prompt.clone(),
            targets: t.targets.clone(),
            opened: Some(schedule.clone()),
            schedule,
            copy_of: None,
            opened_prompt: Some(t.prompt.clone()),
        }
    }

    pub fn toggle(&mut self, target: Target) {
        match self.targets.iter().position(|t| *t == target) {
            Some(i) => {
                self.targets.remove(i);
            }
            None => self.targets.push(target),
        }
    }

    /// What is wrong before saving at `now`, CHROTE's order of asking.
    pub fn error(&self, now: Timestamp) -> Option<&'static str> {
        if self.prompt.trim().is_empty() {
            return Some("Prompt is required.");
        }
        if self.targets.is_empty() {
            return Some("Add at least one target session.");
        }
        self.schedule
            .error()
            .or_else(|| self.is_over(now).then_some(when::PASSED))
    }

    /// Once's time has passed. A prompt that went is still edited, as long
    /// as its time is left alone.
    pub fn is_over(&self, now: Timestamp) -> bool {
        self.schedule_to_save()
            .and_then(|s| s.at)
            .is_some_and(|at| at <= now)
    }

    /// A Repeat choice made ([`ScheduleForm::choose`]). Back to Once after
    /// its time has passed, it is the next such time.
    pub fn choose(&mut self, mode: Mode, now: Timestamp) {
        self.schedule.choose(mode);
        if mode == Mode::Once && self.is_over(now) {
            let time = self.schedule.time.clone();
            self.schedule.type_time(&time, now);
        }
    }

    /// The form's schedule, or `None` while When says what it said when
    /// opened (choices tried and left leave a day behind in the form), so
    /// an edit keeps the schedule as the node has it.
    pub fn schedule_to_save(&self) -> Option<Schedule> {
        match &self.opened {
            Some(form) if *form == self.schedule || form.schedule() == self.schedule.schedule() => {
                None
            }
            _ => Some(self.schedule.schedule()),
        }
    }

    /// The command that saves the form: an edit of the prompt it opened,
    /// a copy of the one it duplicates then an edit of the copy, or a new
    /// prompt. The name defaults to the prompt's first line. An
    /// edit leaves what the form does not show (enabled, paused) as it is.
    pub fn save(&self) -> Save {
        // A name that was the old prompt's first line follows the prompt.
        let given = self.name.trim();
        let follows = self.opened_prompt.as_deref().map(name_of) == Some(given.to_string());
        let name = if given.is_empty() || follows {
            name_of(&self.prompt)
        } else {
            given.to_string()
        };
        let sessions: Vec<String> = self.targets.iter().map(Target::label).collect();
        let (every, cron, at, timezone) = match self.schedule_to_save() {
            None => (None, None, None, None),
            Some(s) if s.kind == "cron" => (None, Some(s.expression), None, Some(s.timezone)),
            Some(s) if s.kind == "once" => {
                (None, None, s.at.map(|at| at.to_string()), Some(s.timezone))
            }
            Some(s) => (Some(s.every_minutes), None, None, Some(s.timezone)),
        };
        let by = Some(USER.to_string());
        let edit = |id: &str| ScheduledEdit {
            id: id.into(),
            name: Some(name.clone()),
            prompt: Some(self.prompt.clone()),
            sessions: Some(sessions.clone()),
            every,
            cron: cron.clone(),
            at: at.clone(),
            timezone: timezone.clone(),
            by: by.clone(),
            // The editor saves what it shows, whatever came since.
            updated_at: None,
            // The page says what it reads on the node it saves to.
            reads: None,
        };
        match (&self.id, &self.copy_of) {
            (Some(id), _) => Save::Edit(edit(id)),
            // The copy's id is the node's to give: the page sets it.
            (None, Some(from)) => Save::Copy(
                ScheduledCopy {
                    id: from.clone(),
                    name: Some(name.clone()),
                    by: by.clone(),
                },
                edit(""),
            ),
            (None, None) => Save::Create(ScheduledCreate {
                name,
                prompt: self.prompt.clone(),
                sessions,
                every,
                cron,
                at,
                timezone,
                paused: None,
                by,
                issue: None,
            }),
        }
    }
}

/// What saving a form asks the node.
#[derive(Debug)]
pub enum Save {
    Create(ScheduledCreate),
    Edit(ScheduledEdit),
    /// The copy, then the edit of it the form's changes make.
    Copy(ScheduledCopy, ScheduledEdit),
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is read back, in one line.
    fn joined(read: Result<(String, Option<String>), &'static str>) -> String {
        let (words, next) = read.unwrap();
        next.map_or(words.clone(), |next| format!("{words} · {next}"))
    }

    #[test]
    fn the_day_letters_keep_weekly_with_at_least_one_day() {
        let mut s = ScheduleForm {
            mode: Mode::Weekly,
            weekdays: vec![4],
            ..ScheduleForm::default()
        };
        s.press_day(4);
        assert_eq!(
            (s.mode, s.days()),
            (Mode::Weekly, vec![4]),
            "the last day stays"
        );
        for d in [1, 2, 3, 5] {
            s.press_day(d);
        }
        assert_eq!((s.mode, s.days()), (Mode::Weekly, vec![1, 2, 3, 4, 5]));
        assert_eq!(
            describe(&s.schedule()),
            "Weekdays at 09:00",
            "the words say what the days add up to"
        );
        s.press_day(0);
        s.press_day(4);
        assert_eq!(s.days(), vec![1, 2, 3, 5, 0]);
    }

    /// Journey 5: one Repeat choice, read from the day pressed (Thursday
    /// 10 December 2026, 09:00 in Helsinki), and the read-back says it.
    #[test]
    fn each_repeat_choice_reads_from_the_day_pressed() {
        let slot = jiff::civil::date(2026, 12, 10)
            .at(9, 0, 0, 0)
            .in_tz("Europe/Helsinki")
            .unwrap();
        let now: Timestamp = "2026-12-09T12:00:00Z".parse().unwrap();
        let mut f = ScheduleForm::at_slot(&slot);
        let said = |f: &mut ScheduleForm, mode| {
            f.choose(mode);
            (joined(f.read_back(now)), f.schedule().expression)
        };
        assert_eq!(said(&mut f, Mode::Once).0, "Thu 10 Dec at 09:00 · in 19h");
        assert_eq!(
            said(&mut f, Mode::Daily),
            (
                "Daily at 09:00 · next Thu 10 Dec".into(),
                "0 9 * * *".into()
            )
        );
        assert_eq!(
            said(&mut f, Mode::Weekdays),
            (
                "Weekdays at 09:00 · next Thu 10 Dec".into(),
                "0 9 * * 1-5".into()
            )
        );
        assert_eq!(
            said(&mut f, Mode::Weekly),
            (
                "Weekly on Thursday at 09:00 · next Thu 10 Dec".into(),
                "0 9 * * 4".into()
            )
        );
        assert_eq!(
            said(&mut f, Mode::Monthly),
            (
                "Monthly on the 10th at 09:00 · next Thu 10 Dec".into(),
                "0 9 10 * *".into()
            )
        );
        // Cron starts from what the form says now.
        assert_eq!(
            said(&mut f, Mode::Cron),
            (
                "Monthly on the 10th at 09:00 · next Thu 10 Dec 09:00".into(),
                "0 9 10 * *".into()
            )
        );
        f.choose(Mode::Every);
        assert_eq!(joined(f.read_back(now)), "Every 30 minutes");
        // Each choice says itself in words before it is made.
        let words: Vec<String> = [Mode::Once, Mode::Weekly, Mode::Monthly]
            .into_iter()
            .map(|m| ScheduleForm::at_slot(&slot).repeat_words(m))
            .collect();
        assert_eq!(
            words,
            [
                "Does not repeat",
                "Weekly on Thursday",
                "Monthly on the 10th"
            ]
        );
    }

    /// Trying another choice and coming back finds the first as it was:
    /// Weekly's days, and Monthly's day on a paused prompt, which has no
    /// next send to read a day from.
    #[test]
    fn a_choice_tried_and_left_keeps_its_own_days() {
        let opened = |schedule: &str| -> PromptForm {
            let prompt: ScheduledPrompt = serde_json::from_str(&format!(
                r#"{{"id":"tsk_1","name":"n","prompt":"p","targets":[{{"session_name":"ops"}}],
                "schedule":{schedule},"enabled":true,"paused":true,
                "created_at":"2026-06-27T14:00:00Z","updated_at":"2026-06-27T14:00:00Z"}}"#
            ))
            .unwrap();
            PromptForm::edit("n", &prompt, None)
        };
        let mut weekly = opened(r#"{"type":"cron","expression":"0 9 * * 1,3,5","timezone":"UTC"}"#);
        weekly.schedule.choose(Mode::Monthly);
        weekly.schedule.choose(Mode::Weekly);
        assert_eq!(weekly.schedule.days(), vec![1, 3, 5]);
        assert_eq!(weekly.schedule_to_save(), None);

        let mut monthly = opened(r#"{"type":"cron","expression":"0 9 31 * *","timezone":"UTC"}"#);
        monthly.schedule.choose(Mode::Daily);
        monthly.schedule.choose(Mode::Monthly);
        assert_eq!(monthly.schedule.day_of_month, 31);
        assert_eq!(monthly.schedule_to_save(), None);

        // A choice first made in this editor keeps what it was given too.
        weekly.schedule.choose(Mode::Monthly);
        weekly.schedule.day_of_month = 12;
        weekly.schedule.choose(Mode::Daily);
        weekly.schedule.choose(Mode::Monthly);
        assert_eq!(weekly.schedule.day_of_month, 12);
    }

    #[test]
    fn ordinals_read_as_words() {
        let said: Vec<String> = [1, 2, 3, 4, 10, 11, 12, 13, 21, 22, 23, 31]
            .into_iter()
            .map(ordinal)
            .collect();
        assert_eq!(
            said,
            [
                "1st", "2nd", "3rd", "4th", "10th", "11th", "12th", "13th", "21st", "22nd", "23rd",
                "31st"
            ]
        );
    }

    /// An advanced cron opened in the editor stays as it is: its words and
    /// next send are read back, nothing is saved for When, and a trip
    /// through a preset and back to Cron keeps its text.
    #[test]
    fn an_advanced_cron_is_kept() {
        let prompt: ScheduledPrompt = serde_json::from_str(
            r#"{"id":"tsk_1","name":"work hours","prompt":"p","targets":[{"session_name":"ops"}],
            "schedule":{"type":"cron","expression":"*/15 9-17 * * 1-5","timezone":"Europe/Helsinki"},
            "next_send":"2026-12-10T07:00:00Z",
            "enabled":true,"paused":false,"created_at":"2026-06-27T14:00:00Z","updated_at":"2026-06-27T14:00:00Z"}"#,
        )
        .unwrap();
        let mut form = PromptForm::edit("n", &prompt, None);
        assert_eq!(form.schedule.mode, Mode::Cron);
        let now: Timestamp = "2026-12-09T12:00:00Z".parse().unwrap();
        assert!(
            joined(form.schedule.read_back(now)).starts_with("Cron */15 9-17 * * 1-5 · next "),
            "{:?}",
            form.schedule.read_back(now)
        );
        assert_eq!(form.schedule_to_save(), None);
        form.schedule.choose(Mode::Weekly);
        assert_eq!(form.schedule.weekdays, vec![4], "the next send's Thursday");
        form.schedule.choose(Mode::Cron);
        assert_eq!(form.schedule.cron, "*/15 9-17 * * 1-5");
        assert_eq!(form.schedule_to_save(), None, "back where it opened");
    }

    #[test]
    fn a_name_that_was_the_first_line_follows_it() {
        let prompt: ScheduledPrompt = serde_json::from_str(
            r##"{"id":"tsk_1","name":"Check the quota","prompt":"# Check the quota\nthen stop","targets":[{"session_name":"ops"}],
            "schedule":{"type":"cron","expression":"0 9 * * *","timezone":"UTC"},
            "enabled":true,"paused":false,"created_at":"2026-06-27T14:00:00Z","updated_at":"2026-06-27T14:00:00Z"}"##,
        )
        .unwrap();
        let named = |form: &PromptForm| match form.save() {
            Save::Edit(e) => e.name.unwrap(),
            _ => unreachable!(),
        };
        let mut form = PromptForm::edit("n", &prompt, None);
        form.prompt = "Check the GPU quota\nthen stop".into();
        assert_eq!(named(&form), "Check the GPU quota");
        let mut own = prompt.clone();
        own.name = "quota".into();
        let mut form = PromptForm::edit("n", &own, None);
        form.prompt = "Check the GPU quota".into();
        assert_eq!(named(&form), "quota");
    }

    #[test]
    fn a_time_today_goes_without_its_date() {
        let utc = jiff::tz::TimeZone::UTC;
        let at: Timestamp = "2026-11-18T07:27:00Z".parse().unwrap();
        let day = |d| jiff::civil::date(2026, 11, d);
        assert_eq!(when_on(Some(at), day(18), utc.clone()), "07:27");
        assert_eq!(when_on(Some(at), day(19), utc.clone()), "Nov 18, 07:27");
        assert_eq!(when_on(None, day(18), utc), "—");
    }

    #[test]
    fn a_failed_send_says_why_once() {
        assert_eq!(result("success", ""), "ok");
        assert_eq!(
            result(
                "error",
                "ops: scheduled prompt target not found: no session ops on this node"
            ),
            "failed: ops: no session ops on this node"
        );
        assert_eq!(result("partial", ""), "partial");
        assert_eq!(result("", ""), "unknown");
    }

    /// The zone read from Windows' ICU is one jiff knows and keeps this
    /// machine's clock; on a Finnish home region it reads Helsinki (#222).
    #[cfg(windows)]
    #[test]
    fn windows_names_the_zone_of_the_home_region() {
        let zone = windows_zone().expect("Windows answers a zone");
        eprintln!("windows zone: {zone}");
        let now = Timestamp::now();
        let named = jiff::tz::TimeZone::get(&zone).unwrap();
        let system = jiff::tz::TimeZone::system();
        assert_eq!(named.to_offset(now), system.to_offset(now));
        assert_eq!(local_zone(), zone);
    }

    fn cron(expression: &str) -> Schedule {
        Schedule {
            kind: "cron".into(),
            expression: expression.into(),
            timezone: "Europe/Helsinki".into(),
            ..Schedule::default()
        }
    }

    /// CHROTE's scheduledSchedule.test.ts.
    #[test]
    fn the_editor_reads_and_writes_chrotes_shapes() {
        let mut f = ScheduleForm {
            timezone: "Europe/Helsinki".into(),
            ..ScheduleForm::default()
        };
        assert_eq!(f.schedule().expression, "0 9 * * *");
        f.mode = Mode::Weekly;
        f.weekdays = vec![0, 3, 1];
        f.time = "07:05".into();
        assert_eq!(f.schedule().expression, "5 7 * * 1,3,0");
        f.mode = Mode::Every;
        f.every_value = "2".into();
        f.every_hours = true;
        assert_eq!(f.schedule().every_minutes, 120);
        assert_eq!(f.schedule().kind, "interval");

        let weekly = ScheduleForm::of(&cron("30 8 * * 1,3,5"), None);
        assert_eq!((weekly.mode, weekly.time.as_str()), (Mode::Weekly, "08:30"));
        assert_eq!(weekly.weekdays, [1, 3, 5]);
        // Monday to Friday is the Weekdays preset, however it is written.
        let weekdays = ScheduleForm::of(&cron("30 8 * * 1,2,3,4,5"), None);
        assert_eq!(
            (weekdays.mode, weekdays.time.as_str()),
            (Mode::Weekdays, "08:30")
        );
        assert_eq!(
            ScheduleForm::of(&cron("0 16 * * *"), None).mode,
            Mode::Daily
        );
        assert_eq!(
            ScheduleForm::of(&cron("*/5 * * * *"), None).mode,
            Mode::Cron
        );
        let hours = ScheduleForm::of(
            &Schedule {
                kind: "interval".into(),
                every_minutes: 180,
                ..Schedule::default()
            },
            None,
        );
        assert_eq!((hours.every_value.as_str(), hours.every_hours), ("3", true));
    }

    /// Review 13: an imported `duration` interval read as every 30 minutes
    /// and, saved with only its name changed, became every 30 minutes.
    #[test]
    fn an_unedited_cadence_is_saved_as_it_was() {
        let prompt: ScheduledPrompt = serde_json::from_str(
            r#"{"id":"tsk_1","name":"daily","prompt":"p","targets":[{"session_name":"ops"}],
            "schedule":{"type":"interval","duration":"24h","timezone":"Local"},
            "enabled":true,"paused":false,"created_at":"2026-06-27T14:00:00Z","updated_at":"2026-06-27T14:00:00Z"}"#,
        )
        .unwrap();
        assert_eq!(describe(&prompt.schedule), "Every 24 hours");
        let mut form = PromptForm::edit("n", &prompt, None);
        assert_eq!(
            (
                form.schedule.every_value.as_str(),
                form.schedule.every_hours
            ),
            ("24", true)
        );
        form.name = "renamed".into();
        let Save::Edit(edit) = form.save() else {
            panic!("an opened prompt saves as an edit")
        };
        assert_eq!(
            (edit.every, edit.cron, edit.timezone),
            (None, None, None),
            "the node keeps its 24h duration"
        );
        form.schedule.every_value = "12".into();
        let Save::Edit(edit) = form.save() else {
            panic!("an opened prompt saves as an edit")
        };
        assert_eq!(
            (edit.every, edit.cron, edit.timezone),
            (Some(720), None, Some(form.schedule.timezone.clone()))
        );
        let odd = Schedule {
            kind: "interval".into(),
            duration: "90s".into(),
            ..Schedule::default()
        };
        assert_eq!(describe(&odd), "Every 90s");
    }

    /// Review 17: saving an edit sent `enabled: true` and so turned a
    /// disabled prompt back on. An edit does not say enabled or paused.
    #[test]
    fn an_edit_keeps_a_disabled_prompt_disabled() {
        let prompt: ScheduledPrompt = serde_json::from_str(
            r#"{"id":"tsk_1","name":"off","prompt":"p","targets":[{"session_name":"ops"}],
            "schedule":{"type":"interval","every_minutes":5,"timezone":"UTC"},
            "enabled":false,"paused":false,"created_at":"2026-06-27T14:00:00Z","updated_at":"2026-06-27T14:00:00Z"}"#,
        )
        .unwrap();
        let mut form = PromptForm::edit("n", &prompt, None);
        form.name = "renamed".into();
        let Save::Edit(edit) = form.save() else {
            panic!("an opened prompt saves as an edit")
        };
        let said = serde_json::to_value(edit).unwrap();
        assert!(said.get("enabled").is_none(), "{said}");
        assert!(said.get("paused").is_none(), "{said}");
    }

    /// A duplicate is the prompt's copy, which the node makes as the CLI
    /// does (paused, enabled as it was), then the form's changes to it.
    #[test]
    fn a_duplicate_saves_as_the_prompts_copy() {
        let prompt: ScheduledPrompt = serde_json::from_str(
            r#"{"id":"tsk_1","name":"daily","prompt":"p","targets":[{"session_name":"ops"}],
            "schedule":{"type":"interval","every_minutes":5,"timezone":"UTC"},
            "enabled":true,"paused":false,"created_at":"2026-06-27T14:00:00Z","updated_at":"2026-06-27T14:00:00Z"}"#,
        )
        .unwrap();
        let mut form = PromptForm::duplicate("n", &prompt, None);
        form.prompt = "p, changed".into();
        let Save::Copy(copy, edit) = form.save() else {
            panic!("a duplicate saves as the prompt's copy")
        };
        assert_eq!(
            (copy.id.as_str(), copy.name.as_deref()),
            ("tsk_1", Some("daily (copy)"))
        );
        assert_eq!(edit.prompt.as_deref(), Some("p, changed"));
        assert_eq!(edit.sessions.as_deref(), Some(&["ops".to_string()][..]));
        // The schedule is the copy's, as the node made it, unless changed.
        assert_eq!(edit.every, None);
    }

    #[test]
    fn schedules_read_as_words() {
        assert_eq!(describe(&cron("0 9 * * 1")), "Weekly on Monday at 09:00");
        assert_eq!(describe(&cron("0 9 * * 1-5")), "Weekdays at 09:00");
        assert_eq!(
            describe(&cron("0 9 * * 1-3,5")),
            "Mon, Tue, Wed, Fri at 09:00"
        );
        assert_eq!(describe(&cron("0 9 * * 5-1")), "Cron 0 9 * * 5-1");
        assert_eq!(describe(&cron("0 9 * * 1,2,3,4,5")), "Weekdays at 09:00");
        assert_eq!(describe(&cron("0 9 * * 0,6")), "Sat, Sun at 09:00");
        assert_eq!(describe(&cron("15 16 * * *")), "Daily at 16:15");
        assert_eq!(describe(&cron("0 */3 * * *")), "Every 3 hours");
        assert_eq!(describe(&cron("0 * * * *")), "Every hour");
        assert_eq!(describe(&cron("30 */2 * * *")), "Every 2 hours at :30");
        assert_eq!(describe(&cron("*/15 * * * *")), "Every 15 minutes");
        assert_eq!(describe(&cron("* * * * *")), "Every minute");
        assert_eq!(
            describe(&cron("*/10 * * * 1-5")),
            "Every 10 minutes on weekdays"
        );
        assert_eq!(describe(&cron("30 9 1 * *")), "Monthly on the 1st at 09:30");
        // What does not read as a sentence keeps its cron text.
        assert_eq!(describe(&cron("0 9-17 * * *")), "Cron 0 9-17 * * *");
        assert_eq!(describe(&cron("0 0 1 1 *")), "Cron 0 0 1 1 *");
        assert_eq!(describe(&cron("0 */3 1 * *")), "Cron 0 */3 1 * *");
        let every = |m| Schedule {
            kind: "interval".into(),
            every_minutes: m,
            ..Schedule::default()
        };
        assert_eq!(describe(&every(60)), "Every hour");
        assert_eq!(describe(&every(90)), "Every 90 minutes");
        assert_eq!(describe(&every(1)), "Every minute");
    }

    #[test]
    fn a_form_says_what_is_missing_in_chrotes_order() {
        let mut f = PromptForm::new("n", vec![]);
        assert_eq!(f.error(Timestamp::now()), Some("Prompt is required."));
        f.prompt = "Continue if work is clear\nmore".into();
        assert_eq!(
            f.error(Timestamp::now()),
            Some("Add at least one target session.")
        );
        f.toggle(Target {
            session_name: "ops".into(),
            unix_user: String::new(),
        });
        f.schedule.time = "25:00".into();
        assert_eq!(f.error(Timestamp::now()), Some("Time must be HH:MM."));
        f.schedule.time = "09:00".into();
        assert_eq!(f.error(Timestamp::now()), None);
        let Save::Create(create) = f.save() else {
            panic!("a new form saves as a create")
        };
        assert_eq!(create.name, "Continue if work is clear");
        assert_eq!(create.sessions, ["ops"]);
    }

    #[test]
    fn countdowns_read_as_words() {
        let now: Timestamp = "2026-06-27T14:00:00Z".parse().unwrap();
        let at = |s: &str| Some(s.parse::<Timestamp>().unwrap());
        assert_eq!(countdown(at("2026-06-27T15:05:00Z"), now), "in 1h 5m");
        assert_eq!(countdown(at("2026-06-29T15:00:00Z"), now), "in 2d 1h");
        assert_eq!(countdown(at("2026-06-27T13:00:00Z"), now), "due now");
        assert_eq!(countdown(at("2026-06-27T14:00:20Z"), now), "in <1m");
        let ran = |s: &str| ago(s.parse().unwrap(), now);
        assert_eq!(ran("2026-06-27T13:59:40Z"), "just now");
        assert_eq!(ran("2026-06-27T13:15:00Z"), "45m ago");
        assert_eq!(ran("2026-06-27T11:00:00Z"), "3h ago");
        assert_eq!(ran("2026-06-25T13:00:00Z"), "2d ago");
    }

    #[test]
    fn a_slot_fills_every_preset_and_each_saves_its_shape() {
        let zone = jiff::tz::TimeZone::get("Europe/Helsinki").unwrap();
        let slot = jiff::civil::date(2026, 12, 10)
            .at(14, 30, 0, 0)
            .to_zoned(zone)
            .unwrap();
        let mut f = ScheduleForm::at_slot(&slot);
        assert_eq!(f.timezone, "Europe/Helsinki");
        let saved = |f: &ScheduleForm| {
            let s = f.schedule();
            (s.kind.clone(), s.expression.clone(), s.at)
        };
        assert_eq!(
            saved(&f),
            (
                "once".into(),
                String::new(),
                Some("2026-12-10T12:30:00Z".parse().unwrap())
            )
        );
        f.mode = Mode::Daily;
        assert_eq!(saved(&f).1, "30 14 * * *");
        f.mode = Mode::Weekdays;
        assert_eq!(saved(&f).1, "30 14 * * 1-5");
        f.mode = Mode::Weekly;
        assert_eq!(saved(&f).1, "30 14 * * 4", "the slot's Thursday");
        f.mode = Mode::Monthly;
        assert_eq!(saved(&f).1, "30 14 10 * *", "the slot's day of the month");
        for mode in [
            Mode::Once,
            Mode::Daily,
            Mode::Weekdays,
            Mode::Weekly,
            Mode::Monthly,
        ] {
            f.mode = mode;
            assert_eq!(
                ScheduleForm::of(&f.schedule(), None).mode,
                mode,
                "{mode:?} opens as itself"
            );
            assert_eq!(f.error(), None);
        }
    }

    /// A send dragged to another time moves its schedule as its preset
    /// reads: the time in the schedule's own zone, the day where the
    /// preset has one; a cron or an interval does not move.
    #[test]
    fn a_drop_moves_each_preset_in_its_own_zone() {
        let at = |s: &str| s.parse::<Timestamp>().unwrap();
        let of = |kind: &str, expression: &str, zone: &str| {
            ScheduleForm::of(
                &Schedule {
                    kind: kind.into(),
                    expression: expression.into(),
                    timezone: zone.into(),
                    ..Schedule::default()
                },
                None,
            )
        };
        // Wednesday 2 December 2026 09:00 Helsinki (07:00Z) to Thursday
        // 10:30 Helsinki (08:30Z).
        let (from, to) = (at("2026-12-02T07:00:00Z"), at("2026-12-03T08:30:00Z"));
        let moved = |f: ScheduleForm| f.moved(from, to).map(|f| f.schedule().expression);
        let helsinki = "Europe/Helsinki";
        assert_eq!(
            moved(of("cron", "0 9 * * *", helsinki)).as_deref(),
            Some("30 10 * * *")
        );
        assert_eq!(
            moved(of("cron", "0 9 * * 1-5", helsinki)).as_deref(),
            Some("30 10 * * 1-5")
        );
        assert_eq!(
            moved(of("cron", "0 9 * * 1,3,5", helsinki)).as_deref(),
            Some("30 10 * * 1,4,5")
        );
        assert_eq!(
            moved(of("cron", "0 9 2 * *", helsinki)).as_deref(),
            Some("30 10 3 * *")
        );
        // In UTC the same drop is 08:30.
        assert_eq!(
            moved(of("cron", "0 7 * * *", "UTC")).as_deref(),
            Some("30 8 * * *")
        );
        assert_eq!(moved(of("cron", "*/5 9 * * *", helsinki)), None);
        assert_eq!(
            moved(ScheduleForm::of(
                &Schedule {
                    kind: "interval".into(),
                    every_minutes: 60,
                    timezone: helsinki.into(),
                    ..Schedule::default()
                },
                None
            )),
            None
        );
        let once = ScheduleForm::of(
            &Schedule {
                kind: "once".into(),
                at: Some(from),
                timezone: helsinki.into(),
                ..Schedule::default()
            },
            None,
        )
        .moved(from, to)
        .unwrap();
        assert_eq!(once.schedule().at, Some(to));
    }

    #[test]
    fn the_users_thursday_cron_opens_as_weekly() {
        let f = ScheduleForm::of(
            &Schedule {
                kind: "cron".into(),
                expression: "0 3 * * 4".into(),
                timezone: "Europe/Helsinki".into(),
                ..Schedule::default()
            },
            None,
        );
        assert_eq!(
            (f.mode, f.time.as_str(), f.weekdays.clone()),
            (Mode::Weekly, "03:00", vec![4])
        );
    }

    #[test]
    fn a_once_at_a_clock_change_is_refused_in_the_editor() {
        let mut f = ScheduleForm {
            mode: Mode::Once,
            date: "2026-03-29".into(),
            time: "03:30".into(),
            timezone: "Europe/Helsinki".into(),
            ..ScheduleForm::default()
        };
        assert!(f.error().unwrap().contains("skips"));
        f.date = "2026-10-25".into();
        assert!(f.error().is_some(), "shown twice");
        f.date = "2026-10-26".into();
        assert_eq!(f.error(), None);
        assert!(describe(&f.schedule()).starts_with("Once, Mon 26 Oct at 03:30"));
    }

    /// Typed once, the day and time stay what was shown, whatever the hour
    /// is when it is saved.
    #[test]
    fn a_typed_time_is_read_once_and_refused_when_it_is_over() {
        let now: Timestamp = "2026-12-28T21:38:20.7Z".parse().unwrap();
        let mut f = PromptForm::new("n", vec![target("ops")]);
        f.prompt = "go".into();
        f.schedule.timezone = "Europe/Helsinki".into();
        f.schedule.mode = Mode::Once;
        f.schedule.type_time("130", now);
        assert_eq!(
            joined(f.schedule.read_back(now)),
            "Tue 29 Dec at 01:30 · in 1h 52m"
        );
        assert_eq!(f.schedule.time_shown(now), "01:30");
        assert_eq!(f.error(now), None);
        let after: Timestamp = "2026-12-28T23:30:00Z".parse().unwrap();
        assert_eq!(f.error(after), Some(when::PASSED));

        // A refused text saves nothing, and a step goes on from the last
        // time that was read.
        f.schedule.type_time("25:00", now);
        assert!(f.error(now).is_some());
        f.schedule.step_time(true, now);
        assert_eq!((f.schedule.time.as_str(), f.error(now)), ("01:45", None));
        for _ in 0..20 {
            f.schedule.step_time(false, now);
        }
        assert_eq!(f.schedule.time, "23:45", "no step back past now");
        f.schedule.type_time("25:00", now);
        assert!(!f.schedule.step_time(false, now));
        assert!(f.error(now).is_some(), "still what was typed");
        f.schedule.type_time("2345", now);

        // A repeat takes the time and keeps its own days.
        f.choose(Mode::Weekly, now);
        f.schedule.type_time("9", now);
        assert_eq!(f.schedule.schedule().expression, "0 9 * * 1");
        f.schedule.type_time("2h", now);
        assert!(f.error(now).is_some());
        f.schedule.type_time("9", now);
        // Back to Once, 09:00 this Monday is over: the next one is meant.
        f.choose(Mode::Once, now);
        assert_eq!(f.schedule.date, "2026-12-29");

        // The clock skips 03:30 on this day.
        f.schedule.type_time("28.3. 3:30", now);
        assert!(f.error(now).is_some());
    }

    #[test]
    fn a_prompt_that_went_is_edited_with_its_time_left_alone() {
        let prompt: ScheduledPrompt = serde_json::from_str(
            r#"{"id":"tsk_1","name":"p","prompt":"p","targets":[{"session_name":"ops"}],
            "schedule":{"type":"once","at":"2026-12-01T07:00:00Z","timezone":"Europe/Helsinki"},
            "enabled":true,"paused":false,"created_at":"2026-06-27T14:00:00Z","updated_at":"2026-06-27T14:00:00Z"}"#,
        )
        .unwrap();
        let now: Timestamp = "2026-12-28T21:38:20.7Z".parse().unwrap();
        let mut f = PromptForm::edit("n", &prompt, None);
        f.prompt = "q".into();
        assert_eq!((f.error(now), f.schedule_to_save()), (None, None));
        let shown = f.schedule.time_shown(now);
        assert_eq!(shown, "2026-12-01 09:00");
        f.schedule.type_time("1 dec 2026 10", now);
        assert_eq!(f.error(now), Some(when::PASSED));
        assert!(f.schedule.step_time(true, now));
        assert_eq!((f.schedule.time.as_str(), f.error(now)), ("23:45", None));
    }

    fn target(name: &str) -> Target {
        Target {
            session_name: name.into(),
            unix_user: String::new(),
        }
    }
}
