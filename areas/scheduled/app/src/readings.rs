//! What the page has read from each node for the week it shows, and what
//! it is to read next. The page tells it what happened (shown or hidden,
//! the window coming forward or going back, a node's link, a node's
//! change event, the week moving, now moving, a write's answer) and
//! delivers each read's answer with the stamp its read was asked with; it
//! answers with the reads to ask for and keeps the week's operations
//! gathered for drawing.
//!
//! Prompts and timers keep different rules. A node tells the page when
//! its prompts change: they are read when the page is shown and on each
//! change event, and events that come while a read is on its way make one
//! read after it, whose answer is the one taken. Timers send no event:
//! they are read as the page is shown, as the week moves and on Refresh,
//! and once more when a start they listed as coming has passed by
//! [`GRACE`], so the journal has recorded it. Now moves only while the
//! page is shown in the active window; coming forward moves it at once.
//!
//! Only the answer to a source's latest read is taken: one for a week no
//! longer shown, overtaken by a newer read, or asked before the node went
//! out of reach is dropped, whenever it lands. A node out of reach shows
//! nothing as current.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

use ahjo_app_kit::widgets::calendar::Days;
use ahjo_host_contract::commands::{TimerList, TimersListed};
use ahjo_host_contract::{HostTimer, HostTimerScope};
use ahjo_scheduled_contract::ScheduledPrompt;
use ahjo_scheduled_contract::commands::{ListedPrompt, ScheduledListed};
use jiff::Timestamp;

use crate::ops::{self, Kind, Ops, Read};

/// How long after a timer's next start it is read again: systemd's next
/// already holds its randomized delay, so this is only the moment the
/// journal takes to record the start.
pub const GRACE: Duration = Duration::from_secs(10);

/// Which of a node's sources a read is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Prompts,
    Timers,
}

/// Which read an answer is to; only a read asked for makes one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stamp {
    node: String,
    source: Source,
    n: u64,
}

impl Stamp {
    /// The node the read is asked of.
    pub fn node(&self) -> &str {
        &self.node
    }
}

/// A read to ask a node for; its answer comes back to
/// [`Readings::finish`] with its stamp.
#[derive(Debug)]
pub enum Ask {
    /// The node's prompts, in full: `scheduled_list`.
    Prompts(Stamp),
    /// The node's timers in the week shown, by the calendar's days: the
    /// node is told the calendar's zone. A node that does not serve
    /// timers answers with none.
    Timers(Stamp, TimerList),
}

/// A node's answer to a read, or why there was none.
pub enum Answer {
    Prompts(Result<ScheduledListed, String>),
    /// `None`: the node does not serve timers (its area is off or
    /// absent), which is no error.
    Timers(Result<Option<TimersListed>, String>),
}

/// One node's prompts as last read.
#[derive(Default)]
struct Prompts {
    list: Option<Vec<ScheduledPrompt>>,
    /// The zone the node reads a schedule's `Local` in, where it says so.
    zone: Option<String>,
    error: Option<String>,
    reading: bool,
    /// A change event came while the current read was on its way.
    reread: bool,
    asked: u64,
}

/// One node's timers in the week shown, as last read.
#[derive(Default)]
struct Timers {
    list: Option<Vec<HostTimer>>,
    error: Option<String>,
    /// What the node could read only in part, as it said.
    notes: Vec<String>,
    /// The managers none of whose timers the node could read; None where
    /// it is too old to say which its notes are of.
    unread: Option<Vec<HostTimerScope>>,
    reading: bool,
    asked: u64,
    /// The latest start that had passed and was read again for, Unix ms:
    /// a start still listed as passed is not read for twice.
    reread_for: u64,
}

/// Something a node could not read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// What is missing, in a line.
    pub words: String,
    /// What the node or its systemd said of it, as it came.
    pub detail: Vec<String>,
}

/// How much of a kind the nodes could read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coverage {
    Whole,
    /// Every one there is is listed; something of when they go is not.
    Listed,
    /// Some may be missing: none shown is not none there.
    Partial,
    /// A node has not answered yet.
    Unread,
}

pub struct Readings {
    days: Days,
    now: Timestamp,
    shown: bool,
    active: bool,
    prompts: BTreeMap<String, Prompts>,
    timers: BTreeMap<String, Timers>,
    ops: Rc<Ops>,
}

impl Readings {
    /// Nothing read yet, for `days`; hidden, in a window that is back.
    pub fn new(days: Days, now: Timestamp) -> Readings {
        Readings {
            days,
            now,
            shown: false,
            active: false,
            prompts: BTreeMap::new(),
            timers: BTreeMap::new(),
            ops: Rc::default(),
        }
    }

    /// The page shown or hidden, in a window that is `active` or back;
    /// shown, every live node is read. Opened, it shows the week that
    /// holds now in the calendar's zone, wherever it was left.
    pub fn show(
        &mut self,
        shown: bool,
        active: bool,
        nodes: &[String],
        now: Timestamp,
    ) -> Vec<Ask> {
        let ticking = self.ticking();
        if shown && !self.shown {
            self.days = Days::week_of(now, self.days.zone.clone());
            self.now = now;
            self.gather();
        }
        self.shown = shown;
        self.active = active;
        let mut asks = if shown { self.refresh(nodes) } else { vec![] };
        asks.extend(self.clock(ticking, nodes, now));
        asks
    }

    /// The window came forward or went back.
    pub fn activate(&mut self, active: bool, nodes: &[String], now: Timestamp) -> Vec<Ask> {
        let ticking = self.ticking();
        self.active = active;
        self.clock(ticking, nodes, now)
    }

    /// Whether the page is shown.
    pub fn shown(&self) -> bool {
        self.shown
    }

    /// Whether now moves: the page is shown in the active window. The
    /// page's clock calls [`Self::tick`] while it does, and nothing runs
    /// otherwise.
    pub fn ticking(&self) -> bool {
        self.shown && self.active
    }

    /// Now has moved by the page's clock. Nothing happens unless it moves.
    pub fn tick(&mut self, nodes: &[String], now: Timestamp) -> Vec<Ask> {
        if !self.ticking() {
            return vec![];
        }
        self.now_moved(nodes, now)
    }

    /// A node's link opened or left Open. Out of reach (lost, refused,
    /// connecting, no longer followed), the node shows nothing as current
    /// and answers already on their way are dropped; in reach while the
    /// page shows, it is read at once (one that came while the page was
    /// hidden is read when it is shown).
    pub fn link(&mut self, node: &str, open: bool, now: Timestamp) -> Vec<Ask> {
        if !open {
            if let Some(p) = self.prompts.get_mut(node) {
                *p = Prompts {
                    asked: p.asked + 1,
                    ..Prompts::default()
                };
            }
            if let Some(t) = self.timers.get_mut(node) {
                *t = Timers {
                    asked: t.asked + 1,
                    ..Timers::default()
                };
            }
            self.now = now;
            self.gather();
            return vec![];
        }
        if !self.shown {
            return vec![];
        }
        let mut asks = self.read_prompts(node);
        asks.push(self.read_timers(node));
        asks
    }

    /// The node said its prompts changed, which it says only while the page
    /// or its panel shows.
    pub fn changed(&mut self, node: &str) -> Vec<Ask> {
        self.read_prompts(node)
    }

    /// Every prompt read, with its node.
    pub fn every_prompt(&self) -> impl Iterator<Item = (&str, &ScheduledPrompt)> {
        self.prompts.iter().flat_map(|(node, p)| {
            let list = p.list.iter().flatten();
            list.map(move |prompt| (node.as_str(), prompt))
        })
    }

    /// Why the prompts could not be read, for each node that failed.
    pub fn unread_prompts(&self) -> impl Iterator<Item = (&str, &str)> {
        (self.prompts.iter()).filter_map(|(node, p)| Some((node.as_str(), p.error.as_deref()?)))
    }

    /// The week shown is now `days`: every live node is read for it.
    pub fn week(&mut self, days: Days, nodes: &[String], now: Timestamp) -> Vec<Ask> {
        self.days = days;
        self.now = now;
        self.gather();
        self.refresh(nodes)
    }

    /// Reads every live node's prompts and timers (Refresh).
    pub fn refresh(&mut self, nodes: &[String]) -> Vec<Ask> {
        let mut asks = vec![];
        for node in nodes {
            asks.extend(self.read_prompts(node));
            asks.push(self.read_timers(node));
        }
        asks
    }

    /// Reads a node's prompts, once: asked while a read is on its way, it
    /// is read once more after that read answers.
    pub fn read_prompts(&mut self, node: &str) -> Vec<Ask> {
        let p = self.prompts.entry(node.to_string()).or_default();
        if p.reading {
            p.reread = true;
            return vec![];
        }
        p.reading = true;
        p.asked += 1;
        vec![Ask::Prompts(Stamp {
            node: node.to_string(),
            source: Source::Prompts,
            n: p.asked,
        })]
    }

    /// A prompt the node answered a write with replaces its row, or joins
    /// the list, and the node's prompts are read again.
    pub fn put(&mut self, node: &str, prompt: ScheduledPrompt, now: Timestamp) -> Vec<Ask> {
        let list = self
            .prompts
            .entry(node.to_string())
            .or_default()
            .list
            .get_or_insert_default();
        match list.iter_mut().find(|p| p.id == prompt.id) {
            Some(row) => *row = prompt,
            None => list.push(prompt),
        }
        self.now = now;
        self.gather();
        self.read_prompts(node)
    }

    /// A prompt the node deleted leaves the list, and the node's prompts
    /// are read again.
    pub fn remove(&mut self, node: &str, id: &str, now: Timestamp) -> Vec<Ask> {
        if let Some(list) = self.prompts.get_mut(node).and_then(|p| p.list.as_mut()) {
            list.retain(|p| p.id != id);
        }
        self.now = now;
        self.gather();
        self.read_prompts(node)
    }

    /// A node's answer to the read `stamp` was asked with. Taken only when
    /// it is that source's latest read; a failed read keeps what was read
    /// before, with why it is not newer.
    pub fn finish(&mut self, stamp: &Stamp, answer: Answer, now: Timestamp) -> Vec<Ask> {
        match (stamp.source, answer) {
            (Source::Prompts, Answer::Prompts(answer)) => {
                let Some(p) = self
                    .prompts
                    .get_mut(&stamp.node)
                    .filter(|p| p.asked == stamp.n)
                else {
                    return vec![];
                };
                p.reading = false;
                if std::mem::take(&mut p.reread) {
                    return self.read_prompts(&stamp.node);
                }
                match answer.and_then(full) {
                    Ok((zone, list)) => {
                        p.zone = zone;
                        p.list = Some(list);
                        p.error = None;
                    }
                    Err(e) => p.error = Some(e),
                }
            }
            (Source::Timers, Answer::Timers(answer)) => {
                let Some(t) = self
                    .timers
                    .get_mut(&stamp.node)
                    .filter(|t| t.asked == stamp.n)
                else {
                    return vec![];
                };
                t.reading = false;
                match answer {
                    Ok(Some(listed)) => {
                        t.list = Some(listed.timers);
                        t.notes = listed.errors;
                        t.unread = listed.unread;
                        t.error = None;
                    }
                    Ok(None) => {
                        t.list = Some(vec![]);
                        t.notes = vec![];
                        t.unread = None;
                        t.error = None;
                    }
                    Err(e) => t.error = Some(e),
                }
            }
            (source, _) => unreachable!("an answer of another source than its {source:?} read"),
        }
        self.now = now;
        self.gather();
        vec![]
    }

    /// Every operation in the week shown, as last gathered: when an answer
    /// lands, a node is forgotten, the week moves or now does.
    pub fn ops(&self) -> Rc<Ops> {
        self.ops.clone()
    }

    pub fn days(&self) -> &Days {
        &self.days
    }

    pub fn prompt(&self, node: &str, id: &str) -> Option<&ScheduledPrompt> {
        self.prompts
            .get(node)?
            .list
            .as_ref()?
            .iter()
            .find(|p| p.id == id)
    }

    /// The zone `node` reads a schedule's `Local` in, where it says so.
    pub fn node_zone(&self, node: &str) -> Option<&str> {
        self.prompts.get(node)?.zone.as_deref()
    }

    fn zones(&self) -> BTreeMap<&str, &str> {
        self.prompts
            .iter()
            .filter_map(|(node, p)| Some((node.as_str(), p.zone.as_deref()?)))
            .collect()
    }

    pub fn timer(&self, node: &str, unit: &str) -> Option<&HostTimer> {
        self.timers
            .get(node)?
            .list
            .as_ref()?
            .iter()
            .find(|t| t.unit == unit)
    }

    /// A read is on its way: what is shown may still grow.
    pub fn reading(&self) -> bool {
        self.prompts.values().any(|p| p.reading) || self.timers.values().any(|t| t.reading)
    }

    /// A node's first read has not answered yet.
    pub fn first_reading(&self) -> bool {
        self.prompts.values().any(|p| p.reading && p.list.is_none())
            || self.timers.values().any(|t| t.reading && t.list.is_none())
    }

    /// How much of `kind` was read, across the nodes in reach.
    pub fn coverage(&self, kind: Kind) -> Coverage {
        let of = |t: &Timers| match (&t.error, &t.unread) {
            (Some(_), _) => Coverage::Partial,
            _ if t.reading && t.list.is_none() => Coverage::Unread,
            (None, Some(unread)) if !unread.is_empty() => Coverage::Partial,
            (None, Some(_)) if !t.notes.is_empty() => Coverage::Listed,
            (None, None) if !t.notes.is_empty() => Coverage::Partial,
            _ => Coverage::Whole,
        };
        let each: Vec<Coverage> = match kind {
            Kind::Timer => self.timers.values().map(of).collect(),
            Kind::Prompt => (self.prompts.values())
                .map(|p| match p.error {
                    Some(_) => Coverage::Partial,
                    None if p.reading && p.list.is_none() => Coverage::Unread,
                    None => Coverage::Whole,
                })
                .collect(),
        };
        [Coverage::Partial, Coverage::Unread, Coverage::Listed]
            .into_iter()
            .find(|c| each.contains(c))
            .unwrap_or(Coverage::Whole)
    }

    /// What could not be read, one for each node's prompts and timers: the
    /// rest is shown.
    pub fn problems(&self) -> Vec<Problem> {
        let several = self.prompts.len() > 1;
        let on = |node: &str| {
            if several {
                format!(" on {node}")
            } else {
                String::new()
            }
        };
        let mut out = vec![];
        for (node, p) in &self.prompts {
            if let Some(e) = &p.error {
                out.push(Problem {
                    words: format!("Scheduled prompts could not be read{}.", on(node)),
                    detail: vec![e.clone()],
                });
            }
        }
        for (node, t) in &self.timers {
            let detail: Vec<String> = t.error.iter().chain(&t.notes).cloned().collect();
            if detail.is_empty() {
                continue;
            }
            let has = |scope| t.unread.iter().flatten().any(|s| *s == scope);
            let which = if t.error.is_some() {
                "Timers"
            } else {
                match (has(HostTimerScope::User), has(HostTimerScope::System)) {
                    (true, true) => "The user's and the system's timers",
                    (true, false) => "The user's timers",
                    (false, true) => "The system's timers",
                    (false, false) if t.unread.is_none() => "Some timers",
                    (false, false) => "Some of what timers do",
                }
            };
            out.push(Problem {
                words: format!("{which} could not be read{}.", on(node)),
                detail,
            });
        }
        out
    }

    /// Coming forward, now moves at once.
    fn clock(&mut self, was_ticking: bool, nodes: &[String], now: Timestamp) -> Vec<Ask> {
        if self.ticking() && !was_ticking {
            self.now_moved(nodes, now)
        } else {
            vec![]
        }
    }

    /// Now has moved: the operations are gathered again, and a node whose
    /// timer has started since it was read is read again. Moved out of
    /// the week shown while that week held it (Sunday night into Monday),
    /// the week shown follows it, so today stays in view.
    fn now_moved(&mut self, nodes: &[String], now: Timestamp) -> Vec<Ask> {
        let (from, until) = self.days.span();
        let held = |t: Timestamp| from <= t && t < until;
        if held(self.now) && !held(now) {
            let days = Days::week_of(now, self.days.zone.clone());
            return self.week(days, nodes, now);
        }
        self.now = now;
        self.gather();
        self.reread_passed()
    }

    /// While the week shown holds now, reads a node's timers again, once,
    /// when a start they listed as coming has passed by [`GRACE`]: the start
    /// is then in the journal and the next one is systemd's to say. A start
    /// still listed as passed after that read is not read for again.
    fn reread_passed(&mut self) -> Vec<Ask> {
        let (from, until) = self.days.span();
        if self.now < from || self.now >= until {
            return vec![];
        }
        let due = self.now.as_millisecond().max(0) as u64;
        let grace = GRACE.as_millis() as u64;
        let mut passed = vec![];
        for (node, t) in &mut self.timers {
            if t.reading {
                continue;
            }
            let latest = t
                .list
                .iter()
                .flatten()
                .filter_map(|timer| timer.next)
                .filter(|next| next + grace <= due)
                .max();
            if let Some(latest) = latest.filter(|latest| *latest > t.reread_for) {
                t.reread_for = latest;
                passed.push(node.clone());
            }
        }
        passed.iter().map(|node| self.read_timers(node)).collect()
    }

    /// Reads a node's timers in the week shown; an answer to an earlier
    /// read is dropped from now on.
    fn read_timers(&mut self, node: &str) -> Ask {
        let (from, until) = self.days.span();
        let ms = |t: Timestamp| t.as_millisecond().max(0) as u64;
        let t = self.timers.entry(node.to_string()).or_default();
        t.reading = true;
        t.asked += 1;
        Ask::Timers(
            Stamp {
                node: node.to_string(),
                source: Source::Timers,
                n: t.asked,
            },
            TimerList {
                from: Some(ms(from)),
                until: Some(ms(until)),
                // A zone without a name (none in practice: the calendar's
                // is looked up by its name) leaves the node's own.
                zone: self.days.zone.iana_name().map(str::to_string),
            },
        )
    }

    /// The operations as gathered with `prompt` in place of `node`'s
    /// prompt of its id: what the week would show were it saved.
    pub fn gathered_with(&self, node: &str, prompt: &ScheduledPrompt) -> Ops {
        let mut read = Read {
            zones: self.zones(),
            ..Read::default()
        };
        for (n, p) in &self.prompts {
            for each in p.list.iter().flatten() {
                let swapped = n == node && each.id == prompt.id;
                read.prompts
                    .push((n.as_str(), if swapped { prompt } else { each }));
            }
        }
        for (n, t) in &self.timers {
            for timer in t.list.iter().flatten() {
                read.timers.push((n.as_str(), timer));
            }
        }
        Ops::gather(&read, ops::Window::new(self.days.clone(), self.now))
    }

    fn gather(&mut self) {
        let mut read = Read {
            zones: self.zones(),
            ..Read::default()
        };
        for (node, p) in &self.prompts {
            for prompt in p.list.iter().flatten() {
                read.prompts.push((node.as_str(), prompt));
            }
        }
        for (node, t) in &self.timers {
            for timer in t.list.iter().flatten() {
                read.timers.push((node.as_str(), timer));
            }
        }
        let window = ops::Window::new(self.days.clone(), self.now);
        self.ops = Rc::new(Ops::gather(&read, window));
    }
}

/// The zone a node reads `Local` in, and the prompts it listed in full; listed without their text, they
/// cannot be shown.
fn full(listed: ScheduledListed) -> Result<(Option<String>, Vec<ScheduledPrompt>), String> {
    let zone = listed.local_zone;
    let prompts: Result<_, String> = listed
        .scheduled_prompts
        .into_iter()
        .map(|listed| match listed {
            ListedPrompt::Full(prompt) => Ok(*prompt),
            ListedPrompt::Summary(_) => {
                Err("The node listed its prompts without their text.".to_string())
            }
        })
        .collect();
    Ok((zone, prompts?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_core::NodeId;

    const NODE: &str = "n";

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    /// The week of 2026-11-30, in UTC.
    fn this_week() -> Days {
        Days::new(jiff::civil::date(2026, 11, 30), 7, jiff::tz::TimeZone::UTC)
    }

    /// Thursday noon in that week.
    fn noon() -> Timestamp {
        at("2026-12-03T12:00:00Z")
    }

    fn nodes() -> Vec<String> {
        vec![NODE.to_string()]
    }

    fn ms(t: Timestamp) -> u64 {
        t.as_millisecond() as u64
    }

    /// The node's answer listing a daily prompt for each id.
    fn prompts(ids: &[&str]) -> Answer {
        let scheduled_prompts = ids
            .iter()
            .map(|id| {
                let prompt: ScheduledPrompt = serde_json::from_str(&format!(
                    r#"{{"id":"{id}","name":"{id}","prompt":"Say what you did","targets":[{{"session_name":"ops"}}],
                    "schedule":{{"type":"cron","expression":"0 9 * * *","timezone":"UTC"}},
                    "enabled":true,"paused":false,"next_send":"2026-12-04T09:00:00Z",
                    "created_at":"2026-11-01T00:00:00Z","updated_at":"2026-11-01T00:00:00Z"}}"#
                ))
                .unwrap();
                ListedPrompt::Full(Box::new(prompt))
            })
            .collect();
        Answer::Prompts(Ok(ScheduledListed {
            node: NodeId(NODE.into()),
            local_zone: Some("Asia/Tokyo".into()),
            scheduled_prompts,
        }))
    }

    fn timer(unit: &str, next: Option<Timestamp>) -> HostTimer {
        HostTimer {
            unit: unit.into(),
            scope: HostTimerScope::User,
            state: None,
            transient: false,
            service: unit.replace(".timer", ".service"),
            description: unit.into(),
            triggers: vec!["OnCalendar=hourly".into()],
            next: next.map(ms),
            last: None,
            days: vec![],
            commands: vec![],
            journal_error: None,
        }
    }

    /// The node's answer listing `timers`, and what it could not read.
    fn listed(timers: Vec<HostTimer>, errors: &[&str]) -> Answer {
        Answer::Timers(Ok(Some(TimersListed {
            node: NODE.into(),
            from: 0,
            until: 0,
            timers,
            errors: errors.iter().map(|e| e.to_string()).collect(),
            unread: None,
        })))
    }

    /// The node's timers: each unit with its next start.
    fn timers(units: &[(&str, Option<Timestamp>)]) -> Answer {
        listed(
            units
                .iter()
                .map(|(unit, next)| timer(unit, *next))
                .collect(),
            &[],
        )
    }

    /// The reads asked for, prompts' and timers' stamps.
    fn split(asks: Vec<Ask>) -> (Vec<Stamp>, Vec<Stamp>) {
        let (mut prompts, mut timers) = (vec![], vec![]);
        for ask in asks {
            match ask {
                Ask::Prompts(stamp) => prompts.push(stamp),
                Ask::Timers(stamp, _) => timers.push(stamp),
            }
        }
        (prompts, timers)
    }

    /// The one read of each source asked for.
    fn both(asks: Vec<Ask>) -> (Stamp, Stamp) {
        let (mut p, mut t) = split(asks);
        assert_eq!((p.len(), t.len()), (1, 1), "one read of each");
        (p.remove(0), t.remove(0))
    }

    /// The one read of the timers asked for, and nothing else.
    fn timers_only(asks: Vec<Ask>) -> Stamp {
        let (p, mut t) = split(asks);
        assert!(p.is_empty() && t.len() == 1, "one read of the timers");
        t.remove(0)
    }

    /// The operations on the week as gathered, by id.
    fn week_of(r: &Readings) -> Vec<String> {
        let mut ids: Vec<String> = r
            .ops()
            .operations
            .iter()
            .map(|o| o.key.id.clone())
            .collect();
        ids.sort();
        ids
    }

    /// Shown in the active window at `now`, the node's first reads
    /// answered with `next` as the timer's start.
    fn shown_with(next: Timestamp, now: Timestamp) -> Readings {
        let mut r = Readings::new(this_week(), now);
        let (p, t) = both(r.show(true, true, &nodes(), now));
        r.finish(&p, prompts(&["standup"]), now);
        r.finish(&t, timers(&[("backup.timer", Some(next))]), now);
        r
    }

    #[test]
    fn an_answer_for_a_week_no_longer_shown_does_not_fill_the_week_shown() {
        let mut r = Readings::new(this_week(), noon());
        let (_, first) = both(r.show(true, false, &nodes(), noon()));
        let last_week = this_week().shifted(-1);
        let asked = r.week(last_week.clone(), &nodes(), noon());
        let Some(Ask::Timers(for_last, list)) = asked.into_iter().last() else {
            panic!("last week's timers read");
        };
        assert_eq!(
            list.from,
            Some(ms(last_week.span().0)),
            "asked for last week"
        );
        let for_this = timers_only(r.week(this_week(), &nodes(), noon()));

        // This week's answer comes first, then last week's, then the
        // first read's, which an older week's would look like.
        r.finish(&for_this, timers(&[("this.timer", Some(noon()))]), noon());
        r.finish(&for_last, timers(&[("last.timer", Some(noon()))]), noon());
        r.finish(&first, timers(&[("first.timer", Some(noon()))]), noon());
        assert_eq!(week_of(&r), ["this.timer"]);
        assert!(r.timer(NODE, "last.timer").is_none());
    }

    #[test]
    fn a_node_out_of_reach_keeps_nothing_and_its_late_answers_are_dropped() {
        let mut r = shown_with(at("2026-12-03T13:00:00Z"), noon());
        assert_eq!(week_of(&r), ["backup.timer", "standup"]);

        // Refresh, then the link leaves Open with both reads on their way.
        let (p, t) = both(r.refresh(&nodes()));
        assert!(r.link(NODE, false, noon()).is_empty());
        assert!(week_of(&r).is_empty(), "nothing shown as current");
        r.finish(&p, prompts(&["late"]), noon());
        r.finish(&t, timers(&[("late.timer", Some(noon()))]), noon());
        assert!(week_of(&r).is_empty(), "the late answers are dropped");
        assert!(r.problems().is_empty() && !r.first_reading());

        // Back in reach: read again; the old answers, landing after the
        // new ones, leave them.
        let (p2, t2) = both(r.link(NODE, true, noon()));
        r.finish(&p2, prompts(&["again"]), noon());
        r.finish(&t2, timers(&[("again.timer", Some(noon()))]), noon());
        r.finish(&p, prompts(&["late"]), noon());
        r.finish(&t, timers(&[("late.timer", Some(noon()))]), noon());
        assert_eq!(week_of(&r), ["again", "again.timer"]);
    }

    #[test]
    fn change_events_while_a_read_is_on_its_way_make_one_read_after_it() {
        let mut r = Readings::new(this_week(), noon());
        let (p, _) = both(r.show(true, false, &nodes(), noon()));
        for _ in 0..3 {
            assert!(r.changed(NODE).is_empty(), "coalesced");
        }
        // The answer on its way may predate the changes: it is not taken,
        // and one read after it is.
        let (mut again, t) = split(r.finish(&p, prompts(&["before"]), noon()));
        assert!(t.is_empty(), "a change event reads no timers");
        assert_eq!(again.len(), 1);
        assert!(r.prompt(NODE, "before").is_none());
        assert!(
            r.finish(&again.remove(0), prompts(&["after"]), noon())
                .is_empty()
        );
        assert_eq!(week_of(&r), ["after"]);

        // Hidden, it is told of changes only for the panel, which reads the
        // prompts alone; shown again, all is read.
        r.show(false, false, &nodes(), noon());
        let (p, t) = split(r.changed(NODE));
        assert_eq!((p.len(), t.len()), (1, 0));
        r.finish(&p[0], prompts(&["beside"]), noon());
        both(r.show(true, false, &nodes(), noon()));
    }

    #[test]
    fn a_passed_start_is_read_for_once_after_the_grace() {
        let start = at("2026-12-03T12:01:00Z");
        let grace = jiff::SignedDuration::try_from(GRACE).unwrap();
        let mut r = shown_with(start, noon());

        assert!(
            r.tick(&nodes(), start).is_empty(),
            "not passed by the grace"
        );
        let inside = start + grace - jiff::SignedDuration::from_millis(1);
        assert!(
            r.tick(&nodes(), inside).is_empty(),
            "still within the grace"
        );
        let t = timers_only(r.tick(&nodes(), start + grace));
        assert!(
            r.tick(&nodes(), start + grace * 2).is_empty(),
            "not again while its read is on its way"
        );

        // systemd still lists the same start as passed: not read for again.
        r.finish(&t, timers(&[("backup.timer", Some(start))]), start + grace);
        for minutes in 1..5 {
            let later = start + jiff::SignedDuration::from_mins(minutes);
            assert!(r.tick(&nodes(), later).is_empty(), "read for once");
        }

        // A later start that passes is read for, once.
        let (_, mut refreshed) = split(r.refresh(&nodes()));
        let refreshed = refreshed.remove(0);
        let next = at("2026-12-03T12:10:00Z");
        r.finish(&refreshed, timers(&[("backup.timer", Some(next))]), next);
        timers_only(r.tick(&nodes(), next + grace));
        assert!(r.tick(&nodes(), next + grace * 3).is_empty());
    }

    #[test]
    fn a_passed_start_in_a_week_not_holding_now_is_not_read_for() {
        let start = at("2026-11-26T12:00:00Z");
        let mut r = Readings::new(this_week(), noon());
        r.show(true, true, &nodes(), noon());
        // The prompts' read is on its way: only the timers are asked.
        let t = timers_only(r.week(this_week().shifted(-1), &nodes(), noon()));
        r.finish(&t, timers(&[("backup.timer", Some(start))]), noon());
        assert!(
            r.tick(&nodes(), noon() + jiff::SignedDuration::from_mins(1))
                .is_empty()
        );
    }

    #[test]
    fn nothing_is_read_while_the_window_is_back_and_coming_forward_reads_at_once() {
        // Always overdue: each read lists a start that has long passed.
        let overdue = |now: Timestamp| now - jiff::SignedDuration::from_mins(2);
        let mut r = Readings::new(this_week(), noon());
        let (p, t) = both(r.show(true, true, &nodes(), noon()));
        r.finish(&p, prompts(&[]), noon());
        r.finish(
            &t,
            timers(&[("backup.timer", Some(overdue(noon())))]),
            noon(),
        );
        let mut now = noon() + jiff::SignedDuration::from_secs(30);
        let t = timers_only(r.tick(&nodes(), now));
        r.finish(&t, timers(&[("backup.timer", Some(overdue(now)))]), now);

        // The window goes back: ticks, were any to come, read nothing.
        assert!(r.activate(false, &nodes(), now).is_empty());
        assert!(!r.ticking());
        for _ in 0..4 {
            now += jiff::SignedDuration::from_secs(30);
            assert!(
                r.tick(&nodes(), now).is_empty(),
                "no read while the window is back"
            );
        }
        // Coming forward, now moves at once.
        now += jiff::SignedDuration::from_secs(30);
        let t = timers_only(r.activate(true, &nodes(), now));
        assert!(r.ticking());
        assert!(
            r.activate(true, &nodes(), now).is_empty(),
            "already forward"
        );
        r.finish(&t, timers(&[("backup.timer", Some(overdue(now)))]), now);

        // Hidden in the active window: nothing moves either.
        r.show(false, true, &nodes(), now);
        assert!(!r.ticking());
        assert!(
            r.tick(&nodes(), now + jiff::SignedDuration::from_mins(5))
                .is_empty()
        );
    }

    /// Auckland, where Monday's first minutes are still Sunday in UTC: a
    /// week taken in UTC would be the one before.
    fn auckland(first: jiff::civil::Date) -> Days {
        Days::new(
            first,
            7,
            jiff::tz::TimeZone::get("Pacific/Auckland").unwrap(),
        )
    }

    /// The first day of the week shown, and of the week a timers' read
    /// in `asks` asks for.
    fn first_read(r: &Readings, asks: &[Ask]) -> (jiff::civil::Date, Option<u64>) {
        let from = asks.iter().find_map(|a| match a {
            Ask::Timers(_, list) => list.from,
            Ask::Prompts(_) => None,
        });
        (r.days().first, from)
    }

    #[test]
    fn opened_it_shows_the_week_holding_now_in_its_zone() {
        use jiff::civil::date;
        let sunday_night = at("2026-12-06T10:59:00Z"); // 23:59 in Auckland
        let monday = at("2026-12-06T11:01:00Z"); // 00:01 on Monday there
        let this_week = auckland(date(2026, 11, 30));
        let next_week = auckland(date(2026, 12, 7));

        // Made long ago, opened on Sunday night: that week.
        let mut r = Readings::new(auckland(date(2026, 11, 2)), sunday_night);
        let asks = r.show(true, true, &nodes(), sunday_night);
        assert_eq!(
            first_read(&r, &asks),
            (this_week.first, Some(ms(this_week.span().0)))
        );

        // Left on a week two back and hidden; opened again after midnight,
        // it is the new week, though in UTC it is still Sunday.
        r.week(this_week.shifted(-2), &nodes(), sunday_night);
        r.show(false, true, &nodes(), sunday_night);
        let asks = r.show(true, true, &nodes(), monday);
        assert_eq!(
            first_read(&r, &asks),
            (next_week.first, Some(ms(next_week.span().0)))
        );
        assert_eq!(r.days().day_of(monday), Some(0), "today is Monday");

        // Shown already, it stays where the user took it.
        r.week(next_week.shifted(1), &nodes(), monday);
        r.show(true, false, &nodes(), monday);
        assert_eq!(r.days().first, date(2026, 12, 14));
    }

    #[test]
    fn shown_across_midnight_into_monday_the_week_follows_now() {
        use jiff::civil::date;
        let sunday_night = at("2026-12-06T10:59:30Z");
        let midnight = at("2026-12-06T11:00:00Z");
        let this_week = auckland(date(2026, 11, 30));
        let next_week = auckland(date(2026, 12, 7));

        let mut r = Readings::new(this_week.clone(), sunday_night);
        both(r.show(true, true, &nodes(), sunday_night));
        assert!(r.tick(&nodes(), sunday_night).is_empty());
        assert_eq!(r.days().first, this_week.first);
        // The tick at midnight moves the week and reads its timers.
        let asks = r.tick(&nodes(), midnight);
        assert_eq!(
            first_read(&r, &asks),
            (next_week.first, Some(ms(next_week.span().0)))
        );

        // The window back over the night: coming forward on Monday, the
        // week is Monday's.
        let mut r = Readings::new(this_week.clone(), sunday_night);
        both(r.show(true, true, &nodes(), sunday_night));
        r.activate(false, &nodes(), sunday_night);
        let monday = at("2026-12-06T19:00:00Z");
        let asks = r.activate(true, &nodes(), monday);
        assert_eq!(
            first_read(&r, &asks),
            (next_week.first, Some(ms(next_week.span().0)))
        );

        // A week the user went to is left alone as now passes midnight.
        let mut r = Readings::new(this_week.clone(), sunday_night);
        both(r.show(true, true, &nodes(), sunday_night));
        r.week(this_week.shifted(-1), &nodes(), sunday_night);
        r.tick(&nodes(), midnight);
        assert_eq!(r.days().first, date(2026, 11, 23));
    }

    #[test]
    fn what_could_not_be_read_is_said_and_the_rest_is_kept() {
        let mut r = Readings::new(this_week(), noon());
        let (p, t) = both(r.show(true, false, &nodes(), noon()));
        r.finish(&p, prompts(&["standup"]), noon());
        r.finish(
            &t,
            listed(
                vec![timer("backup.timer", Some(noon()))],
                &["system: no bus"],
            ),
            noon(),
        );
        assert_eq!(week_of(&r), ["backup.timer", "standup"]);
        let said = |r: &Readings| -> Vec<(String, Vec<String>)> {
            r.problems()
                .into_iter()
                .map(|p| (p.words, p.detail))
                .collect()
        };
        let one = |words: &str, detail: &[&str]| {
            let detail = detail.iter().map(|d| d.to_string()).collect::<Vec<_>>();
            (words.to_string(), detail)
        };
        assert_eq!(
            said(&r),
            [one("Some timers could not be read.", &["system: no bus"])]
        );

        // A failed read keeps what was read before, with why.
        let (p, t) = both(r.refresh(&nodes()));
        r.finish(&p, Answer::Prompts(Err("gone".into())), noon());
        r.finish(&t, Answer::Timers(Err("down".into())), noon());
        assert_eq!(week_of(&r), ["backup.timer", "standup"]);
        assert_eq!(
            said(&r),
            [
                one("Scheduled prompts could not be read.", &["gone"]),
                one("Timers could not be read.", &["down", "system: no bus"]),
            ]
        );

        // A node without timers has none, and no problem.
        let (_, t) = both(r.refresh(&nodes()));
        r.finish(&t, Answer::Timers(Ok(None)), noon());
        assert_eq!(week_of(&r), ["standup"]);
        assert_eq!(
            said(&r),
            [one("Scheduled prompts could not be read.", &["gone"])]
        );
        assert_eq!(r.coverage(Kind::Prompt), Coverage::Partial);
    }

    /// No timers listed is none there only when both managers were read:
    /// what was not read is named, and a read that works again says none
    /// of it (ahjo-30ci).
    #[test]
    fn timers_that_could_not_be_read_are_not_taken_for_none() {
        use HostTimerScope::{System, User};
        let mut r = Readings::new(this_week(), noon());
        let (p, _) = both(r.show(true, false, &nodes(), noon()));
        r.finish(&p, prompts(&[]), noon());
        let first = r.coverage(Kind::Timer);
        assert_eq!(first, Coverage::Unread, "none said before the node answers");
        assert_eq!(r.node_zone(NODE), Some("Asia/Tokyo"));
        let mut read = |unread: Option<Vec<HostTimerScope>>, notes: &[&str], names: &[&str]| {
            let (p, t) = both(r.refresh(&nodes()));
            r.finish(&p, prompts(&[]), noon());
            let rows = names.iter().map(|n| timer(n, Some(noon()))).collect();
            let Answer::Timers(Ok(Some(mut answer))) = listed(rows, notes) else {
                unreachable!()
            };
            answer.unread = unread;
            r.finish(&t, Answer::Timers(Ok(Some(answer))), noon());
            let words: Vec<String> = r.problems().into_iter().map(|p| p.words).collect();
            (r.coverage(Kind::Timer), words.join(" "), week_of(&r).len())
        };
        let whole = (Coverage::Whole, String::new(), 0);
        assert_eq!(read(Some(vec![]), &[], &[]), whole);
        assert_eq!(
            read(Some(vec![User, System]), &["no bus", "no bus"], &[]),
            (
                Coverage::Partial,
                "The user's and the system's timers could not be read.".into(),
                0
            )
        );
        assert_eq!(
            read(Some(vec![System]), &["no bus"], &["backup.timer"]),
            (
                Coverage::Partial,
                "The system's timers could not be read.".into(),
                1
            )
        );
        // Every timer is listed; when one goes next is what is missing.
        assert_eq!(
            read(
                Some(vec![]),
                &["backup.timer: no calendar"],
                &["backup.timer"]
            ),
            (
                Coverage::Listed,
                "Some of what timers do could not be read.".into(),
                1
            )
        );
        assert_eq!(read(Some(vec![]), &[], &[]), whole, "read again, whole");
    }

    /// A node's full listing on the wire, one prompt as before and one
    /// whose Friday send was moved to Saturday afternoon and whose Sunday
    /// send is skipped, read into the week: each coming send at the time
    /// it goes, with the time its schedule gave it, and its next send the
    /// first that goes. Changes that do not suit their schedule show no
    /// coming send and say why.
    #[test]
    fn a_full_listing_with_changed_sends_reads_into_the_week_as_they_go() {
        let prompt = |id: &str, schedule: &str, changed: &str| {
            format!(
                r#"{{"id":"{id}","name":"{id}","prompt":"Say what you did","targets":[{{"session_name":"ops"}}],
                "schedule":{schedule},{changed}
                "enabled":true,"paused":false,"next_send":"2026-12-04T09:00:00Z",
                "created_at":"2026-11-01T00:00:00Z","updated_at":"2026-11-01T00:00:00Z"}}"#
            )
        };
        let daily = r#"{"type":"cron","expression":"0 9 * * *","timezone":"UTC"}"#;
        let changes = r#""changed_sends":[
            {"nominal":"2026-12-04T09:00:00Z","change":{"move_to":"2026-12-05T15:00:00Z"}},
            {"nominal":"2026-12-06T09:00:00Z","change":"skip"}],"#;
        let wire = format!(
            r#"{{"node":"{NODE}","scheduled_prompts":[{},{},{}]}}"#,
            prompt("plain", daily, ""),
            prompt("changed", daily, changes),
            prompt(
                "unsuited",
                r#"{"type":"interval","every_minutes":1440,"timezone":"UTC"}"#,
                changes
            ),
        );
        let listed: ScheduledListed = serde_json::from_str(&wire).unwrap();
        let mut r = Readings::new(this_week(), noon());
        let (p, _) = both(r.show(true, false, &nodes(), noon()));
        r.finish(&p, Answer::Prompts(Ok(listed)), noon());
        let ops = r.ops();
        let coming = |id: &str| -> Vec<(Option<Timestamp>, Timestamp)> {
            ops.occurrences
                .iter()
                .filter(|o| o.key.id == id && o.start >= noon())
                .map(|o| (o.nominal, o.start))
                .collect()
        };
        let pair = |nominal: &str, effective: &str| (Some(at(nominal)), at(effective));
        assert_eq!(
            coming("plain"),
            [
                pair("2026-12-04T09:00:00Z", "2026-12-04T09:00:00Z"),
                pair("2026-12-05T09:00:00Z", "2026-12-05T09:00:00Z"),
                pair("2026-12-06T09:00:00Z", "2026-12-06T09:00:00Z"),
            ]
        );
        assert_eq!(
            coming("changed"),
            [
                pair("2026-12-05T09:00:00Z", "2026-12-05T09:00:00Z"),
                pair("2026-12-04T09:00:00Z", "2026-12-05T15:00:00Z"),
            ]
        );
        let next = |id: &str| ops.operations.iter().find(|o| o.key.id == id).unwrap();
        assert_eq!(next("plain").next, Some(at("2026-12-04T09:00:00Z")));
        assert_eq!(next("changed").next, Some(at("2026-12-05T09:00:00Z")));
        assert_eq!(next("changed").state, ops::State::Coming);
        let unsuited = next("unsuited");
        assert!(coming("unsuited").is_empty());
        assert_eq!(unsuited.state, ops::State::NeedsUser);
        assert!(
            unsuited.status.starts_with("Its changed sends do not read"),
            "{}",
            unsuited.status
        );
        assert_eq!(unsuited.next, None);
    }
}
