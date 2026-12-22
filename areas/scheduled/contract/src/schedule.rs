//! When a prompt fires: an interval, five cron fields read in an IANA time
//! zone, as CHROTE's `schedule.go` reads them (both day fields must match;
//! 7 is Sunday too), or once, at one time (Ahjo's own). The node keeps each prompt's next send by it, and the app
//! lays out the coming week by it, so both read a schedule the same way.
//!
//! A cron schedule's single sends can be changed ([`SendChanges`]): moved to
//! another time or skipped, each known by the time the schedule gives it.
//! [`next_effective`] and [`effective_between`] read the schedule with its
//! changes, one way for the next send and for a window; with no changes
//! they read it as [`next_send`] and [`sends_between`] do.

use std::collections::{BTreeMap, BTreeSet};

use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::Schedule;

/// Why a schedule does not read, in words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invalid(pub String);

impl Invalid {
    pub fn new(m: impl Into<String>) -> Invalid {
        Invalid(m.into())
    }
}

impl std::fmt::Display for Invalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Trims and defaults the fields, and checks that the trigger can name a
/// future send.
pub fn normalize(mut s: Schedule) -> Result<Schedule, Invalid> {
    s.kind = s.kind.trim().to_lowercase();
    s.expression = s.expression.trim().to_string();
    s.timezone = s.timezone.trim().to_string();
    s.duration = s.duration.trim().to_string();
    if s.timezone.is_empty() {
        s.timezone = "Local".into();
    }
    match s.kind.as_str() {
        "interval" => {
            interval(&s)?;
        }
        "cron" => {
            if s.expression.is_empty() {
                return Err(Invalid::new("cron expression is required"));
            }
            zone(&s.timezone)?;
            Cron::parse(&s.expression)?;
        }
        "once" => {
            if s.at.is_none() {
                return Err(Invalid::new("a once schedule needs its time, at"));
            }
            zone(&s.timezone)?;
        }
        _ => return Err(Invalid::new("schedule type must be interval, cron or once")),
    }
    Ok(s)
}

/// The next firing strictly after `after`. A once whose time is not after
/// `after` has none: [`Invalid`] says it has passed ([`passed`]).
pub fn next_send(s: &Schedule, after: Timestamp) -> Result<Timestamp, Invalid> {
    let s = normalize(s.clone())?;
    if let Some(at) = once(&s) {
        return if at > after {
            Ok(at)
        } else {
            Err(Invalid::new(PASSED))
        };
    }
    if s.kind == "interval" {
        return after
            .checked_add(interval(&s)?)
            .map_err(|_| Invalid::new("interval is too long"));
    }
    let tz = zone(&s.timezone)?;
    let cron = Cron::parse(&s.expression)?;
    let until = after
        .checked_add(SignedDuration::from_hours(5 * 366 * 24))
        .unwrap_or(Timestamp::MAX);
    cron.next(&tz, after, until)
        .ok_or_else(|| Invalid::new("cron expression has no match in the next five years"))
}

/// Every firing in `[from, until)`, the first at `first` where it is known
/// (a prompt's `next_send`, which may differ from the schedule's own reading
/// after a missed send); at most `most`, which also says when it stopped
/// short. An interval keeps the phase of a `first` before `from`: its sends
/// fall whole steps after it. A schedule that does not read fires never.
pub fn sends_between(
    s: &Schedule,
    first: Option<Timestamp>,
    from: Timestamp,
    until: Timestamp,
    most: usize,
) -> (Vec<Timestamp>, bool) {
    let mut out = vec![];
    let Ok(s) = normalize(s.clone()) else {
        return (out, false);
    };
    if let Some(at) = once(&s) {
        if from <= at && at < until && most > 0 {
            out.push(at);
        }
        return (out, false);
    }
    let mut at = match first {
        Some(at) if at >= from => Some(at),
        _ => from
            .checked_sub(SignedDuration::from_secs(1))
            .ok()
            .and_then(|before| next_send(&s, before).ok()),
    };
    if s.kind == "interval" {
        let Ok(step) = interval(&s) else {
            return (out, false);
        };
        if let Some(first) = first.filter(|f| *f < from) {
            at = in_phase(first, step, from);
        }
        while let Some(t) = at.filter(|t| *t < until) {
            if out.len() == most {
                return (out, true);
            }
            out.push(t);
            at = t.checked_add(step).ok();
        }
        return (out, false);
    }
    let (Ok(tz), Ok(cron)) = (zone(&s.timezone), Cron::parse(&s.expression)) else {
        return (out, false);
    };
    while let Some(t) = at.filter(|t| *t < until) {
        if out.len() == most {
            return (out, true);
        }
        out.push(t);
        at = cron.next(&tz, t, until);
    }
    (out, false)
}

/// One scheduled send: the time its schedule gives it (`nominal`, which
/// with the prompt's id names the send, at full precision) and the time it
/// goes (`effective`), the same unless a [`SendChange`] moved it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScheduledSend {
    pub nominal: Timestamp,
    pub effective: Timestamp,
}

impl ScheduledSend {
    /// A send that goes at its own time.
    pub fn unchanged(at: Timestamp) -> ScheduledSend {
        ScheduledSend {
            nominal: at,
            effective: at,
        }
    }

    /// Whether a change moved it from its own time.
    pub fn moved(&self) -> bool {
        self.nominal != self.effective
    }
}

/// What happens to one send instead of going at its own time. Written in
/// a prompt's file as `{"move_to": "<instant>"}` or `"skip"`
/// ([`crate::ChangedSend`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SendChange {
    /// It goes at this time instead.
    MoveTo(Timestamp),
    /// It does not go.
    Skip,
}

/// The most sends of one prompt that may be changed at once.
pub const MOST_CHANGES: usize = 64;

/// How far a send may be moved from its own time (v1), so every move lets
/// go within it and a schedule is never held from an edit for longer.
pub const FARTHEST_MOVE: SignedDuration = SignedDuration::from_hours(7 * 24);

/// A prompt's changed sends, each keyed by its nominal time, checked
/// against the schedule they change: a cron schedule in a named zone; each
/// key a send of it; at most [`MOST_CHANGES`]; no two sends going at one
/// time, whether two moved ones or a moved one and a send at its own time.
/// None at all suits any schedule.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SendChanges(BTreeMap<Timestamp, SendChange>);

impl SendChanges {
    /// The changes, refused if one nominal time is changed twice or they
    /// do not suit `s` (see [`SendChanges`]).
    pub fn new(
        s: &Schedule,
        changes: impl IntoIterator<Item = (Timestamp, SendChange)>,
    ) -> Result<SendChanges, Invalid> {
        let mut by_nominal = BTreeMap::new();
        for (nominal, change) in changes {
            if by_nominal.insert(nominal, change).is_some() {
                return Err(Invalid::new(format!(
                    "the send at {nominal} is changed twice"
                )));
            }
        }
        let changes = SendChanges(by_nominal);
        changes.check(s)?;
        Ok(changes)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Each change, by nominal time.
    pub fn iter(&self) -> impl Iterator<Item = (Timestamp, SendChange)> + '_ {
        self.0.iter().map(|(n, c)| (*n, *c))
    }

    /// The change to the send whose nominal time is `nominal`.
    pub fn get(&self, nominal: Timestamp) -> Option<SendChange> {
        self.0.get(&nominal).copied()
    }

    /// Changes the send at `nominal` at `now`, replacing an earlier change
    /// to it; moving it to its own time undoes the change. Refused, leaving
    /// the changes as they were, when the send's time (as it stands) has
    /// come, when it would move to a time that has, or when the result does
    /// not suit `s`.
    pub fn set(
        &mut self,
        s: &Schedule,
        nominal: Timestamp,
        change: SendChange,
        now: Timestamp,
    ) -> Result<(), Invalid> {
        let due = match self.get(nominal) {
            Some(SendChange::MoveTo(at)) => at,
            _ => nominal,
        };
        if due <= now {
            return Err(Invalid::new(format!(
                "the send at {nominal} is due or gone"
            )));
        }
        let mut changed = self.clone();
        match change {
            SendChange::MoveTo(at) if at <= now => {
                return Err(Invalid::new("a send cannot move to a time that has come"));
            }
            SendChange::MoveTo(at) if at == nominal => {
                changed.0.remove(&nominal);
            }
            _ => {
                changed.0.insert(nominal, change);
            }
        }
        changed.check(s)?;
        *self = changed;
        Ok(())
    }

    fn check(&self, s: &Schedule) -> Result<(), Invalid> {
        if self.0.is_empty() {
            return Ok(());
        }
        if self.0.len() > MOST_CHANGES {
            return Err(Invalid::new(format!(
                "at most {MOST_CHANGES} sends can be changed"
            )));
        }
        let s = normalize(s.clone())?;
        if s.kind != "cron" {
            return Err(Invalid::new(
                "only a cron schedule's sends can be changed one by one",
            ));
        }
        if s.timezone.eq_ignore_ascii_case("local") {
            return Err(Invalid::new(
                "a schedule needs a named time zone to change its sends one by one",
            ));
        }
        let mut destinations = BTreeSet::new();
        for (&nominal, change) in &self.0 {
            if !is_nominal(&s, nominal) {
                return Err(Invalid::new(format!(
                    "{nominal} is not a send of this schedule"
                )));
            }
            let SendChange::MoveTo(at) = *change else {
                continue;
            };
            if at == nominal {
                return Err(Invalid::new(format!(
                    "the send at {nominal} is moved to its own time"
                )));
            }
            if !destinations.insert(at) || (is_nominal(&s, at) && !self.0.contains_key(&at)) {
                return Err(Invalid::new(format!("another send goes at {at}")));
            }
        }
        Ok(())
    }

    /// The moved sends that go in `[from, until)`, wherever they were.
    fn moved_into(
        &self,
        from: Timestamp,
        until: Timestamp,
    ) -> impl Iterator<Item = ScheduledSend> + '_ {
        self.0
            .iter()
            .filter_map(move |(&nominal, change)| match *change {
                SendChange::MoveTo(effective) if from <= effective && effective < until => {
                    Some(ScheduledSend { nominal, effective })
                }
                _ => None,
            })
    }
}

/// Whether the schedule gives a send at exactly `at`.
fn is_nominal(s: &Schedule, at: Timestamp) -> bool {
    at.checked_sub(SignedDuration::from_nanos(1))
        .ok()
        .and_then(|before| next_send(s, before).ok())
        == Some(at)
}

/// The first send that goes strictly after `after`, with `changes`: the
/// earlier of the first unchanged send and the first send moved there.
/// [`next_send`]'s answer when there are no changes, and its refusal when
/// nothing goes.
pub fn next_effective(
    s: &Schedule,
    changes: &SendChanges,
    after: Timestamp,
) -> Result<ScheduledSend, Invalid> {
    let mut nominal = next_send(s, after);
    while let Ok(at) = nominal
        && changes.0.contains_key(&at)
    {
        nominal = next_send(s, at);
    }
    let moved = changes
        .moved_into(after, Timestamp::MAX)
        .filter(|m| m.effective > after)
        .min_by_key(|m| m.effective);
    match (nominal, moved) {
        (Ok(at), Some(m)) if m.effective < at => Ok(m),
        (Ok(at), _) => Ok(ScheduledSend::unchanged(at)),
        (Err(_), Some(m)) => Ok(m),
        (Err(e), None) => Err(e),
    }
}

/// Every send that goes in `[from, until)`, with `changes`, in the order
/// they go: [`sends_between`]'s unchanged sends and the sends moved into
/// the window, wherever their own time; at most `most`, which also says
/// when it stopped short. It counts after merging, so a skipped or moved
/// send never hides one that goes, and reads only as many of the
/// schedule's own sends as `most` and the changes in the window need.
pub fn effective_between(
    s: &Schedule,
    changes: &SendChanges,
    first: Option<Timestamp>,
    from: Timestamp,
    until: Timestamp,
    most: usize,
) -> (Vec<ScheduledSend>, bool) {
    let changed_here = changes.0.range(from..until).count();
    let (nominal, nominal_short) =
        sends_between(s, first, from, until, most.saturating_add(changed_here));
    let mut out: Vec<ScheduledSend> = nominal
        .into_iter()
        .filter(|at| !changes.0.contains_key(at))
        .map(ScheduledSend::unchanged)
        .chain(changes.moved_into(from, until))
        .collect();
    out.sort_by_key(|send| send.effective);
    let short = nominal_short || out.len() > most;
    out.truncate(most);
    (out, short)
}

/// The most sends a day of a prompt lists one by one. A day with more,
/// kept and coming, is frequent: it is drawn as one band.
pub const LISTED_A_DAY: usize = 12;

/// One day of a prompt's sends, as [`sends_by_day`] gives it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DaySends {
    /// More than [`LISTED_A_DAY`] kept and coming sends fall in the day.
    pub frequent: bool,
    /// Its coming sends from now on, every one, in the order they go; none
    /// on a frequent day.
    pub coming: Vec<ScheduledSend>,
}

/// A prompt's sends in each of `days` (`[start, end)`, in order): its
/// `kept` sends (the node's record of its recent ones) and the coming ones
/// from `now`, as the schedule with its `changes` gives them
/// ([`effective_between`]), the first at `first` where the node knows it.
/// A day holds the sends that go in it, a moved send on the day it goes.
/// Every day reads one phase: an interval falls whole steps after `first`,
/// else after the schedule's own first coming send in the days. Each day
/// is worked out only as far as a band needs, so a prompt every minute
/// costs a few sends a day; no past send is made up, so a day with no kept
/// send and nothing coming is empty.
pub fn sends_by_day(
    s: &Schedule,
    changes: &SendChanges,
    first: Option<Timestamp>,
    kept: &[Timestamp],
    now: Timestamp,
    days: &[(Timestamp, Timestamp)],
) -> Vec<DaySends> {
    let (Some(from), Some(until)) = (days.first().map(|d| d.0), days.last().map(|d| d.1)) else {
        return vec![];
    };
    let start = now.max(from);
    let coming = !passed(s, now);
    let first = first.or_else(|| sends_between(s, None, start, until, 1).0.first().copied());
    days.iter()
        .map(|&(open, close)| {
            let kept = kept.iter().filter(|t| open <= **t && **t < close).count();
            let open = open.max(start);
            let coming = if coming && open < close {
                effective_between(s, changes, first, open, close, LISTED_A_DAY + 1).0
            } else {
                vec![]
            };
            if kept + coming.len() > LISTED_A_DAY {
                DaySends {
                    frequent: true,
                    coming: vec![],
                }
            } else {
                DaySends {
                    frequent: false,
                    coming,
                }
            }
        })
        .collect()
}

/// The first time at or after `from` a whole number of `step`s after
/// `first`.
fn in_phase(first: Timestamp, step: SignedDuration, from: Timestamp) -> Option<Timestamp> {
    let (gap, step) = (from.duration_since(first).as_nanos(), step.as_nanos());
    if step <= 0 {
        return None;
    }
    let steps = (gap + step - 1) / step;
    let nanos = i64::try_from(steps.checked_mul(step)?).ok()?;
    first.checked_add(SignedDuration::from_nanos(nanos)).ok()
}

/// Why a once whose time has come has no next send.
pub const PASSED: &str = "it sends once, and its time has passed";

/// A once schedule's one time.
pub fn once(s: &Schedule) -> Option<Timestamp> {
    (s.kind.trim().eq_ignore_ascii_case("once"))
        .then_some(s.at)
        .flatten()
}

/// A monthly preset's cron, `m h d * *`: its hour, minute and day.
pub fn monthly(expression: &str) -> Option<(u32, u32, u8)> {
    let f: Vec<&str> = expression.split(' ').collect();
    let num = |s: &str| (1..=2).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    if f.len() != 5 || f[3] != "*" || f[4] != "*" || !num(f[0]) || !num(f[1]) || !num(f[2]) {
        return None;
    }
    let (m, h, d): (u32, u32, u8) = (f[0].parse().ok()?, f[1].parse().ok()?, f[2].parse().ok()?);
    (h <= 23 && m <= 59 && (1..=31).contains(&d)).then_some((h, m, d))
}

/// A daily, weekday or weekly preset's cron, `m h * * days`: its hour,
/// minute and days (cron values, 7 as well as 0 for Sunday), none for
/// every day.
pub fn daily_or_weekly(expression: &str) -> Option<(u32, u32, Option<Vec<u8>>)> {
    let f: Vec<&str> = expression.split(' ').collect();
    if f.len() != 5 || f[2] != "*" || f[3] != "*" {
        return None;
    }
    let num = |s: &str| (1..=2).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    if !num(f[0]) || !num(f[1]) {
        return None;
    }
    let (m, h): (u32, u32) = (f[0].parse().ok()?, f[1].parse().ok()?);
    if h > 23 || m > 59 {
        return None;
    }
    if f[4] == "*" {
        return Some((h, m, None));
    }
    // Days as a list (`1,3`) or ranges (`1-5`), or both.
    let mut days = vec![];
    for d in f[4].split(',') {
        match d.as_bytes() {
            [c @ b'0'..=b'7'] => days.push(c - b'0'),
            [a @ b'0'..=b'7', b'-', b @ b'0'..=b'7'] if a <= b => {
                days.extend((a - b'0')..=(b - b'0'))
            }
            _ => return None,
        }
    }
    Some((h, m, Some(days)))
}

/// Whether one send of the schedule may be moved (v1): a daily, weekday,
/// weekly or monthly preset in a named zone. Refused, saying why, for a
/// once (edited directly), an interval, a cron no preset says, and a zone
/// left to the node's own.
pub fn movable(s: &Schedule) -> Result<(), Invalid> {
    if !s.kind.trim().eq_ignore_ascii_case("cron") {
        return Err(Invalid::new(
            "only a daily, weekday, weekly or monthly schedule's single sends can be moved",
        ));
    }
    let zone = s.timezone.trim();
    if is_local(zone) {
        return Err(Invalid::new(
            "a schedule on the node's own time zone cannot have a send moved; name its zone first",
        ));
    }
    zone_named(zone)?;
    let expression = s.expression.trim();
    if monthly(expression).is_none() && daily_or_weekly(expression).is_none() {
        return Err(Invalid::new(
            "only a daily, weekday, weekly or monthly schedule's single sends can be moved",
        ));
    }
    Ok(())
}

fn zone_named(name: &str) -> Result<TimeZone, Invalid> {
    ahjo_core::zone::named(name).ok_or_else(|| Invalid::new(format!("invalid timezone {name:?}")))
}

/// Whether a schedule sends once and its time is not after `now`: it will
/// never send on its own again.
pub fn passed(s: &Schedule, now: Timestamp) -> bool {
    once(s).is_some_and(|at| at <= now)
}

/// An interval schedule's length.
pub fn interval(s: &Schedule) -> Result<SignedDuration, Invalid> {
    if s.every_minutes < 0 {
        return Err(Invalid::new("interval every_minutes must be positive"));
    }
    if s.every_minutes > 0 {
        return Ok(SignedDuration::from_mins(s.every_minutes));
    }
    if s.duration.is_empty() {
        return Err(Invalid::new(
            "interval every_minutes or duration is required",
        ));
    }
    match go_duration(&s.duration) {
        Some(d) if d.is_positive() => Ok(d),
        _ => Err(Invalid::new(
            "interval duration must be a positive duration",
        )),
    }
}

/// The zone a schedule names; `Local` (or nothing) is the node's own.
pub fn zone(name: &str) -> Result<TimeZone, Invalid> {
    let name = name.trim();
    if is_local(name) {
        return Ok(TimeZone::system());
    }
    ahjo_core::zone::named(name).ok_or_else(|| Invalid::new(format!("invalid timezone {name:?}")))
}

/// Whether a schedule's zone is left to its node: `Local`, or nothing.
pub fn is_local(zone: &str) -> bool {
    let zone = zone.trim();
    zone.is_empty() || zone.eq_ignore_ascii_case("local")
}

/// The zone this machine reads `Local` in, by its IANA name; none where
/// the machine's zone has no name to say.
pub fn local_zone() -> Option<String> {
    let zone = TimeZone::system();
    // A machine that sets no zone runs in UTC, which jiff calls unknown.
    if zone.is_unknown() {
        return Some("UTC".into());
    }
    zone.iana_name().map(str::to_owned)
}

/// `s` as the node that keeps it reads it, for a reader elsewhere: `Local`
/// named by the node's own zone (`node_zone`, as the node says it). None
/// for a cron schedule left to a zone the node does not say (an older
/// node): when it sends is then not known, and the reader's own zone is
/// not a guess at it. An interval and a once send at the same instant in
/// any zone, so they always read.
pub fn as_read_on(s: &Schedule, node_zone: Option<&str>) -> Option<Schedule> {
    if !is_local(&s.timezone) {
        return Some(s.clone());
    }
    match node_zone {
        Some(zone) => Some(Schedule {
            timezone: zone.into(),
            ..s.clone()
        }),
        None => (!s.kind.trim().eq_ignore_ascii_case("cron")).then(|| s.clone()),
    }
}

/// Go's `time.ParseDuration`: decimal numbers with units, `1h30m`, `90s`.
fn go_duration(text: &str) -> Option<SignedDuration> {
    let (negative, mut rest) = match text.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    if rest == "0" {
        return Some(SignedDuration::ZERO);
    }
    if rest.is_empty() {
        return None;
    }
    let mut nanos: f64 = 0.;
    while !rest.is_empty() {
        let digits = rest
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .unwrap_or(rest.len());
        let value: f64 = rest[..digits].parse().ok()?;
        rest = &rest[digits..];
        let unit_end = rest
            .find(|c: char| c.is_ascii_digit() || c == '.')
            .unwrap_or(rest.len());
        let scale = match &rest[..unit_end] {
            "ns" => 1.,
            "us" | "µs" | "μs" => 1e3,
            "ms" => 1e6,
            "s" => 1e9,
            "m" => 60e9,
            "h" => 3600e9,
            _ => return None,
        };
        rest = &rest[unit_end..];
        nanos += value * scale;
    }
    let nanos = if negative { -nanos } else { nanos };
    (nanos.abs() < 9.2e18).then(|| SignedDuration::from_nanos(nanos as i64))
}

struct Cron {
    minute: Field,
    hour: Field,
    day: Field,
    month: Field,
    week: Field,
}

/// `None` is `*`; otherwise the values that match.
struct Field(Option<Vec<bool>>);

impl Cron {
    fn parse(expression: &str) -> Result<Cron, Invalid> {
        let fields: Vec<&str> = expression.split_whitespace().collect();
        if fields.len() != 5 {
            return Err(Invalid::new("cron expression must have five fields"));
        }
        let field = |i: usize, name: &str, min, max, sunday| {
            Field::parse(fields[i], min, max, sunday)
                .map_err(|e| Invalid::new(format!("invalid cron {name}: {e}")))
        };
        Ok(Cron {
            minute: field(0, "minute", 0, 59, false)?,
            hour: field(1, "hour", 0, 23, false)?,
            day: field(2, "day-of-month", 1, 31, false)?,
            month: field(3, "month", 1, 12, false)?,
            week: field(4, "day-of-week", 0, 7, true)?,
        })
    }

    /// The first minute strictly after `after` and before `until` that
    /// matches, read in `tz`. It walks absolute minutes, so a minute a
    /// clock change skips never matches, as in CHROTE; a day or an hour
    /// that cannot match is stepped over whole.
    fn next(&self, tz: &TimeZone, after: Timestamp, until: Timestamp) -> Option<Timestamp> {
        let minute = after.as_second().div_euclid(60) * 60 + 60;
        let mut at = Timestamp::from_second(minute).ok()?;
        while at < until {
            let local = at.to_zoned(tz.clone());
            let day = self.day.has(local.day() as usize)
                && self.month.has(local.month() as usize)
                && self
                    .week
                    .has(local.weekday().to_sunday_zero_offset() as usize);
            if !day {
                let midnight = local.date().tomorrow().ok()?.to_zoned(tz.clone()).ok()?;
                at = midnight
                    .timestamp()
                    .max(at.checked_add(SignedDuration::from_mins(1)).ok()?);
                continue;
            }
            if !self.hour.has(local.hour() as usize) {
                at = at
                    .checked_add(SignedDuration::from_mins(60 - local.minute() as i64))
                    .ok()?;
                continue;
            }
            if self.minute.has(local.minute() as usize) {
                return Some(at);
            }
            at = at.checked_add(SignedDuration::from_mins(1)).ok()?;
        }
        None
    }
}

impl Field {
    fn has(&self, v: usize) -> bool {
        match &self.0 {
            None => true,
            Some(values) => values.get(v).copied().unwrap_or(false),
        }
    }

    fn parse(raw: &str, min: usize, max: usize, sunday: bool) -> Result<Field, String> {
        let raw = raw.trim();
        if raw.is_empty() {
            return Err("empty field".into());
        }
        if raw == "*" {
            return Ok(Field(None));
        }
        let mut values = vec![false; max + 1];
        for token in raw.split(',') {
            let token = token.trim();
            if token.is_empty() {
                return Err("empty list item".into());
            }
            let (base, step) = match token.split_once('/') {
                Some((base, step)) => {
                    let step: usize = step
                        .parse()
                        .ok()
                        .filter(|s| *s > 0)
                        .ok_or_else(|| format!("invalid step {token:?}"))?;
                    (base, step)
                }
                None => (token, 1),
            };
            let (start, end) = if base == "*" {
                (min, max)
            } else if let Some((a, b)) = base.split_once('-') {
                if a.is_empty() || b.is_empty() || b.contains('-') {
                    return Err(format!("invalid range {token:?}"));
                }
                let a = a
                    .parse()
                    .map_err(|_| format!("invalid range start {token:?}"))?;
                let b = b
                    .parse()
                    .map_err(|_| format!("invalid range end {token:?}"))?;
                (a, b)
            } else if !base.is_empty() {
                let v = base
                    .parse()
                    .map_err(|_| format!("invalid value {token:?}"))?;
                (v, v)
            } else {
                return Err(format!("invalid token {token:?}"));
            };
            if start < min || start > max || end < min || end > max || start > end {
                return Err(format!("value out of range {token:?}"));
            }
            for v in (start..=end).step_by(step) {
                values[if sunday && v == 7 { 0 } else { v }] = true;
            }
        }
        Ok(Field(Some(values)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    fn sched(kind: &str, expression: &str, every: i64) -> Schedule {
        Schedule {
            kind: kind.into(),
            expression: expression.into(),
            timezone: "UTC".into(),
            every_minutes: every,
            duration: String::new(),
            at: None,
        }
    }

    fn once_at(when: &str) -> Schedule {
        Schedule {
            kind: "once".into(),
            timezone: "Europe/Helsinki".into(),
            at: Some(at(when)),
            ..Schedule::default()
        }
    }

    /// A once sends at its time and never after it; in a window it is one
    /// send, or none outside the window.
    #[test]
    fn a_once_sends_one_time() {
        let s = once_at("2026-12-04T07:00:00Z");
        assert_eq!(
            next_send(&s, at("2026-12-03T00:00:00Z")),
            Ok(at("2026-12-04T07:00:00Z"))
        );
        assert_eq!(
            next_send(&s, at("2026-12-04T07:00:00Z")),
            Err(Invalid::new(PASSED))
        );
        assert!(passed(&s, at("2026-12-04T07:00:00Z")));
        assert!(!passed(&s, at("2026-12-04T06:59:59Z")));
        let week = |from, until| sends_between(&s, None, at(from), at(until), 10).0;
        assert_eq!(
            week("2026-12-01T00:00:00Z", "2026-12-08T00:00:00Z"),
            vec![at("2026-12-04T07:00:00Z")]
        );
        assert!(week("2026-12-05T00:00:00Z", "2026-12-12T00:00:00Z").is_empty());
    }

    /// An interval's first send before the window keeps its phase: the
    /// window's sends fall whole steps after it.
    #[test]
    fn an_interval_keeps_the_phase_of_a_first_before_the_window() {
        let s = sched("interval", "", 1440);
        let first = Some(at("2026-12-03T15:00:00Z"));
        let sends = |from, until| sends_between(&s, first, at(from), at(until), 10).0;
        assert_eq!(
            sends("2026-12-05T00:00:00Z", "2026-12-06T00:00:00Z"),
            vec![at("2026-12-05T15:00:00Z")]
        );
        assert_eq!(
            sends("2026-12-05T15:00:00Z", "2026-12-05T15:00:01Z"),
            vec![at("2026-12-05T15:00:00Z")],
            "a send at the window's start is in it"
        );
    }

    /// The week of 2026-11-30 in UTC, day by day.
    fn week() -> Vec<(Timestamp, Timestamp)> {
        let monday = at("2026-11-30T00:00:00Z");
        (0..7)
            .map(|d| {
                let day = |n: i64| {
                    monday
                        .checked_add(SignedDuration::from_hours(24 * n))
                        .unwrap()
                };
                (day(d), day(d + 1))
            })
            .collect()
    }

    /// Thursday noon, the week's now.
    fn now() -> Timestamp {
        at("2026-12-03T12:00:00Z")
    }

    #[test]
    fn a_prompt_every_minute_is_frequent_on_each_coming_day_at_a_bounded_cost() {
        let s = sched("cron", "* * * * *", 0);
        let days = sends_by_day(
            &s,
            &SendChanges::default(),
            Some(at("2026-12-03T12:01:00Z")),
            &[],
            now(),
            &week(),
        );
        let frequent: Vec<bool> = days.iter().map(|d| d.frequent).collect();
        // Nothing kept before now, so no band is made up there.
        assert_eq!(frequent, [false, false, false, true, true, true, true]);
        assert!(days.iter().all(|d| d.coming.is_empty()));
    }

    #[test]
    fn a_daily_interval_keeps_its_time_of_day_from_day_to_day() {
        let s = sched("interval", "", 1440);
        let times = |first: Option<Timestamp>| -> Vec<String> {
            sends_by_day(&s, &SendChanges::default(), first, &[], now(), &week())
                .into_iter()
                .flat_map(|d| {
                    assert!(!d.frequent);
                    d.coming
                })
                .map(|t| t.effective.strftime("%a %H:%M:%S").to_string())
                .collect()
        };
        // The node's next send is the phase of every day after it.
        assert_eq!(
            times(Some(at("2026-12-03T15:00:00Z"))),
            [
                "Thu 15:00:00",
                "Fri 15:00:00",
                "Sat 15:00:00",
                "Sun 15:00:00"
            ]
        );
        // Without one, the schedule's own first coming send is: a step
        // after the second before now.
        assert_eq!(
            times(None),
            ["Fri 11:59:59", "Sat 11:59:59", "Sun 11:59:59"]
        );
    }

    #[test]
    fn a_day_is_frequent_by_its_kept_and_coming_sends_together() {
        // Every two hours from 13:00: Thursday holds six coming sends.
        let s = sched("cron", "0 1-23/2 * * *", 0);
        let first = Some(at("2026-12-03T13:00:00Z"));
        let hourly = |day: &str, hours: std::ops::Range<i64>| -> Vec<Timestamp> {
            hours
                .map(|h| {
                    at(&format!("{day}T00:00:00Z"))
                        .checked_add(SignedDuration::from_mins(h * 40))
                        .unwrap()
                })
                .collect()
        };
        // Tuesday kept 16 sends; Thursday's morning 7, with six to come.
        let mut kept = hourly("2026-12-01", 0..16);
        kept.extend(hourly("2026-12-03", 0..7));
        let days = sends_by_day(&s, &SendChanges::default(), first, &kept, now(), &week());
        let seen: Vec<(bool, usize)> = days.iter().map(|d| (d.frequent, d.coming.len())).collect();
        assert_eq!(
            seen,
            [
                (false, 0),
                (true, 0),
                (false, 0),
                (true, 0),
                (false, 12),
                (false, 12),
                (false, 12),
            ],
            "Monday kept nothing and Wednesday nothing: no band"
        );
        // Thursday's coming sends alone are listed when it kept few.
        let days = sends_by_day(
            &s,
            &SendChanges::default(),
            first,
            &kept[..18],
            now(),
            &week(),
        );
        assert_eq!((days[3].frequent, days[3].coming.len()), (false, 6));
    }

    #[test]
    fn a_once_needs_its_time() {
        let s = Schedule {
            kind: "once".into(),
            ..Schedule::default()
        };
        assert_eq!(
            normalize(s),
            Err(Invalid::new("a once schedule needs its time, at"))
        );
    }

    /// "Local" is the zone of the prompt's own node, never the reader's:
    /// where the node does not say it, no time is offered for it.
    #[test]
    fn a_local_schedule_is_read_in_its_nodes_zone() {
        let mut nine = sched("cron", "0 9 * * *", 0);
        nine.timezone = "Local".into();
        let next = |s: &Schedule| next_send(s, at("2026-06-27T00:00:00Z")).unwrap();
        for (zone, sends) in [
            ("UTC", "2026-06-27T09:00:00Z"),
            ("Europe/Helsinki", "2026-06-27T06:00:00Z"),
        ] {
            let read = as_read_on(&nine, Some(zone)).unwrap();
            assert_eq!((read.timezone.as_str(), next(&read)), (zone, at(sends)));
        }
        assert_eq!(as_read_on(&nine, None), None);
        // One that names its zone, and one the zone changes nothing of.
        let named = sched("cron", "0 9 * * *", 0);
        assert_eq!(as_read_on(&named, Some("Europe/Helsinki")), Some(named));
        let mut every = sched("interval", "", 15);
        every.timezone = "Local".into();
        assert!(as_read_on(&every, None).is_some());
        let mut once = once_at("2026-06-27T09:00:00Z");
        once.timezone = "Local".into();
        assert_eq!(as_read_on(&once, None).unwrap().at, once.at);
    }

    /// CHROTE's TestNextRunComputesIntervalAndCron.
    #[test]
    fn next_send_computes_interval_and_cron() {
        let after = at("2026-06-27T14:29:30Z");
        assert_eq!(
            next_send(&sched("interval", "", 15), after).unwrap(),
            at("2026-06-27T14:44:30Z")
        );
        let cron = sched("cron", "30 14 * * *", 0);
        assert_eq!(next_send(&cron, after).unwrap(), at("2026-06-27T14:30:00Z"));
        assert_eq!(
            next_send(&cron, at("2026-06-27T14:30:00Z")).unwrap(),
            at("2026-06-28T14:30:00Z")
        );
    }

    /// CHROTE's TestValidateScheduleRejectsInvalidIntervalAndCron.
    #[test]
    fn validate_schedule_rejects_invalid_interval_and_cron() {
        let mut bad_duration = sched("interval", "", 0);
        bad_duration.duration = "soon".into();
        for s in [
            sched("interval", "", 0),
            sched("interval", "", -5),
            bad_duration,
            sched("cron", "* * * *", 0),
            sched("cron", "61 * * * *", 0),
            sched("solar", "sunrise", 0),
        ] {
            assert!(
                next_send(&s, at("2026-06-27T14:00:00Z")).is_err(),
                "{s:?} is refused"
            );
        }
    }

    #[test]
    fn cron_reads_its_zone_ranges_steps_and_sunday_as_seven() {
        let mut helsinki = sched("cron", "0 16 * * *", 0);
        helsinki.timezone = "Europe/Helsinki".into();
        // 16:00 in Helsinki in summer is 13:00 UTC.
        assert_eq!(
            next_send(&helsinki, at("2026-06-27T12:00:00Z")).unwrap(),
            at("2026-06-27T13:00:00Z")
        );
        // 2026-06-28 is a Sunday.
        assert_eq!(
            next_send(&sched("cron", "0 9 * * 7", 0), at("2026-06-27T00:00:00Z")).unwrap(),
            at("2026-06-28T09:00:00Z")
        );
        assert_eq!(
            next_send(
                &sched("cron", "*/20 9-10 * * 1-5", 0),
                at("2026-06-29T09:41:00Z")
            )
            .unwrap(),
            at("2026-06-29T10:00:00Z")
        );
        assert!(next_send(&sched("cron", "0 0 31 2 *", 0), at("2026-01-01T00:00:00Z")).is_err());
        let mut nowhere = helsinki.clone();
        nowhere.timezone = "Mars/Olympus".into();
        assert!(normalize(nowhere).is_err());
    }

    #[test]
    fn the_sends_in_a_week_start_at_the_known_next_send_and_stop_at_the_cap() {
        let from = at("2026-06-27T12:00:00Z");
        let until = at("2026-07-04T12:00:00Z");
        // Weekdays at 09:00: Mon 29 to Fri 3, five of them.
        let (sends, short) =
            sends_between(&sched("cron", "0 9 * * 1-5", 0), None, from, until, 100);
        assert_eq!(sends.first(), Some(&at("2026-06-29T09:00:00Z")));
        assert_eq!(sends.len(), 5);
        assert!(!short);
        // An interval counts from the node's next send, not from now.
        let (sends, _) = sends_between(
            &sched("interval", "", 60 * 24),
            Some(at("2026-06-27T18:30:00Z")),
            from,
            until,
            100,
        );
        assert_eq!(sends.first(), Some(&at("2026-06-27T18:30:00Z")));
        assert_eq!(sends.len(), 7);
        // Every minute is cut short and says so.
        let (sends, short) = sends_between(&sched("cron", "* * * * *", 0), None, from, until, 50);
        assert_eq!(sends.len(), 50);
        assert!(short);
        // A schedule that does not read fires never.
        let (sends, _) = sends_between(&sched("cron", "61 * * * *", 0), None, from, until, 50);
        assert!(sends.is_empty());
    }

    #[test]
    fn a_cron_send_falls_on_the_wall_clock_across_a_clock_change() {
        // Europe/Helsinki goes from +3 to +2 on 2026-10-25 at 04:00.
        let mut daily = sched("cron", "30 0 * * *", 0);
        daily.timezone = "Europe/Helsinki".into();
        let (sends, _) = sends_between(
            &daily,
            None,
            at("2026-10-24T12:00:00Z"),
            at("2026-10-27T12:00:00Z"),
            10,
        );
        assert_eq!(
            sends,
            vec![
                at("2026-10-24T21:30:00Z"),
                at("2026-10-25T22:30:00Z"),
                at("2026-10-26T22:30:00Z"),
            ]
        );
    }

    #[test]
    fn an_interval_may_be_a_go_duration() {
        let mut s = sched("interval", "", 0);
        s.duration = "1h30m".into();
        assert_eq!(
            next_send(&s, at("2026-06-27T14:00:00Z")).unwrap(),
            at("2026-06-27T15:30:00Z")
        );
        assert_eq!(go_duration("1.5s"), Some(SignedDuration::from_millis(1500)));
        assert_eq!(go_duration("10"), None);
    }
}
