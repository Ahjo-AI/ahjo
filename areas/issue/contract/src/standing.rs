//! How a piece of work stands: one rule over a Bead, its family and the
//! sessions and runs on it, read by the node's commands and by the Issues
//! page alike. It only says; nothing here restarts, sends or assigns.

use std::collections::HashMap;

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

use crate::{Item, ProjectView, Snapshot};

/// How long a lead that stopped still counts as on it: what Athena gives a
/// session that named its next step.
const QUIET: SignedDuration = SignedDuration::from_hours(2);

/// The label the desk keeps on a Bead while an ask on it is open, before
/// the ask's id (`ask-AH153`).
const ASK_LABEL: &str = "ask-";
/// The label the desk keeps on a Bead while its Completion notice is open.
const NOTICE_LABEL: &str = "notice-";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stand {
    /// A run is running on it, or its lead works or stopped under 2 hours ago.
    Moving,
    /// On the user, on named issues or until a date.
    Waits,
    /// Needs a look: nothing moves it and nothing it waits on is named.
    Look,
    /// An epic whose open children carry it.
    ThroughChildren,
    NotStarted,
    PutOff,
    Done,
    /// The sessions or runs it rests on could not be read.
    NotKnown,
}

/// Why a piece of work needs a look.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// Its lead has been quiet for 2 hours with no wait named.
    Stopped,
    NobodyOnIt,
    /// It was started, and put back to open.
    PutBack,
    /// Blocked on nothing named.
    NamesNoCondition,
    /// Everything that blocked it is closed.
    CanGoOn,
    /// The date it was put off to has passed.
    Due,
    /// It says it waits on the user, and nothing asks them.
    NoOpenAsk,
    RunBlocked,
    /// Its lead's session works on another issue.
    LeadElsewhere,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Standing {
    // Every tool that answers an issue carries this schema, so it names the
    // two as words and leaves out what each may be.
    /// moving, waits, look (needs a look), through_children, not_started, put_off, done or not_known.
    #[schemars(with = "String")]
    pub stand: Stand,
    /// Why it needs a look.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<String>")]
    pub reason: Option<Reason>,
    /// What it rests on: who works on it, what it waits for, since when.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
}

impl Standing {
    fn new(stand: Stand, why: impl Into<String>) -> Standing {
        Standing {
            stand,
            reason: None,
            why: why.into(),
        }
    }

    fn look(reason: Reason, why: impl Into<String>) -> Standing {
        Standing {
            reason: Some(reason),
            ..Standing::new(Stand::Look, why)
        }
    }

    /// Whether it waits on the user: an open ask or a run's gate.
    pub fn is_on_user(&self) -> bool {
        self.stand == Stand::Waits && self.why.split(", ").any(|on| on.starts_with("on you: "))
    }

    /// The few words a person reads for it, without its why.
    pub fn words(&self) -> &'static str {
        match (self.stand, self.reason) {
            (Stand::Moving, _) => "moving",
            (Stand::Waits, _) => "waits",
            (Stand::ThroughChildren, _) => "through its children",
            (Stand::NotStarted, _) => "not started",
            (Stand::PutOff, _) => "put off",
            (Stand::Done, _) => "done",
            (Stand::NotKnown, _) => "not known",
            (Stand::Look, None) => "needs a look",
            (Stand::Look, Some(reason)) => match reason {
                Reason::Stopped => "stopped",
                Reason::NobodyOnIt => "nobody on it",
                Reason::PutBack => "started and put back",
                Reason::NamesNoCondition => "names no condition",
                Reason::CanGoOn => "can go on",
                Reason::Due => "due",
                Reason::NoOpenAsk => "no open ask",
                Reason::RunBlocked => "run blocked",
                Reason::LeadElsewhere => "lead is on something else",
            },
        }
    }
}

/// What the rule needs of a live session.
#[derive(Debug, Clone, Default)]
pub struct Worker {
    pub name: String,
    /// The issue its mark names, by canonical reference.
    pub issue: Option<String>,
    pub working: bool,
    /// When its screen last changed.
    pub last_output: Option<Timestamp>,
}

/// What the rule needs of a run that has not ended.
#[derive(Debug, Clone, Default)]
pub struct OpenRun {
    /// What a person calls it: the relay and the run's number.
    pub name: String,
    /// The issue it is for, by canonical reference.
    pub issue: String,
    /// `running`, `waiting_user` or `blocked`.
    pub status: String,
}

/// What is live beside the issues; none for a part that could not be read.
#[derive(Debug, Clone, Default)]
pub struct Live {
    pub sessions: Option<Vec<Worker>>,
    pub runs: Option<Vec<OpenRun>>,
}

/// Every Bead the rule may look up, over one moment of sessions and runs.
pub struct Board<'a> {
    items: HashMap<&'a str, &'a Item>,
    /// The label of a Bead that waits on the user.
    waits_on_user: &'a str,
    live: &'a Live,
    now: Timestamp,
}

/// What sessions say of one issue.
enum Lead {
    Moving(String),
    Quiet(Reason, String),
}

impl<'a> Board<'a> {
    pub fn new(snapshot: &'a Snapshot, live: &'a Live, now: Timestamp) -> Board<'a> {
        let beads = snapshot.projects.iter().flat_map(|project| match project {
            ProjectView::Beads(store) => store.items.as_deref().unwrap_or_default(),
            ProjectView::Github(_) => &[],
        });
        Board::of(beads, snapshot.waits_on_user(), live, now)
    }

    pub fn of(
        beads: impl IntoIterator<Item = &'a Item>,
        waits_on_user: &'a str,
        live: &'a Live,
        now: Timestamp,
    ) -> Board<'a> {
        let mut items = HashMap::new();
        for item in beads {
            items.insert(item.reference.as_str(), item);
            // A blocker in another store is kept as its bare id.
            items.insert(item.id.as_str(), item);
        }
        Board {
            items,
            waits_on_user,
            live,
            now,
        }
    }

    /// How `item` stands. When several fit, the first in this order wins:
    /// done; put off; for a blocked one, what its blockers say, whoever
    /// works on parts of it; then moving, waits, needs a look, through its
    /// children, not started.
    pub fn standing(&self, item: &Item) -> Standing {
        match item.status.as_str() {
            "closed" => return Standing::new(Stand::Done, ""),
            "deferred" => {
                return match self.until(item) {
                    Some((at, true)) => Standing::look(Reason::Due, format!("since {}", day(at))),
                    Some((at, false)) => Standing::new(Stand::PutOff, format!("until {}", day(at))),
                    None => Standing::new(Stand::PutOff, ""),
                };
            }
            "blocked" => return self.blocked(item),
            _ => {}
        }
        let started = item.status != "open";
        let run = |status: &str| self.run(item, status);
        if let Some(run) = run("running") {
            return Standing::new(Stand::Moving, run);
        }
        let lead = self.lead(item, started);
        if let Some(Lead::Moving(who)) = lead {
            return Standing::new(Stand::Moving, who);
        }
        if let Some(waits) = self.waits(item) {
            return Standing::new(Stand::Waits, waits);
        }
        // Someone not seen may be moving it.
        let unread = self.unread();
        if self.asks_nobody(item) {
            return match unread.is_empty() {
                true => Standing::look(Reason::NoOpenAsk, ""),
                false => Standing::new(Stand::NotKnown, unread),
            };
        }
        if let Some(run) = run("blocked") {
            return match self.live.sessions {
                Some(_) => Standing::look(Reason::RunBlocked, run),
                None => Standing::new(Stand::NotKnown, unread),
            };
        }
        let open_children = self.open(&item.family.children).len();
        if item.kind.as_deref() == Some("epic") && open_children > 0 {
            return Standing::new(Stand::ThroughChildren, format!("{open_children} open"));
        }
        if !started && item.started.is_none() {
            return Standing::new(Stand::NotStarted, "");
        }
        if !unread.is_empty() {
            return Standing::new(Stand::NotKnown, unread);
        }
        if !started {
            return Standing::look(Reason::PutBack, "");
        }
        match lead {
            Some(Lead::Quiet(reason, why)) => Standing::look(reason, why),
            _ => Standing::look(Reason::NobodyOnIt, ""),
        }
    }

    /// An ask, a gate or a date still ahead holds it even when its blockers
    /// are closed.
    fn blocked(&self, item: &Item) -> Standing {
        if let Some(waits) = self.waits(item) {
            return Standing::new(Stand::Waits, waits);
        }
        if !item.family.blockers.is_empty() {
            let last = item.family.blockers.iter().filter_map(|b| self.item(b));
            let last = last
                .filter_map(|b| b.closed.as_deref())
                .filter_map(time)
                .max();
            return Standing::look(
                Reason::CanGoOn,
                last.map(|at| format!("since {}", day(at)))
                    .unwrap_or_default(),
            );
        }
        if let Some((at, true)) = self.until(item) {
            return Standing::look(Reason::Due, format!("since {}", day(at)));
        }
        if self.asks_nobody(item) {
            return Standing::look(Reason::NoOpenAsk, "");
        }
        Standing::look(Reason::NamesNoCondition, "")
    }

    /// What `item` waits on, in words: the user, open blockers, a date.
    fn waits(&self, item: &Item) -> Option<String> {
        let mut on: Vec<String> = asks(item).map(|ask| format!("on you: {ask}")).collect();
        on.extend(
            self.run(item, "waiting_user")
                .map(|run| format!("on you: {run}")),
        );
        for blocker in self.open(&item.family.blockers) {
            let note = match self.item(blocker) {
                None => "",
                Some(b) if item.family.children.contains(&b.reference) => " (its own child)",
                Some(b) if self.nobody_has(b) => " (nobody has it)",
                Some(_) => "",
            };
            on.push(format!("on {}{note}", id(blocker)));
        }
        if let Some((at, false)) = self.until(item) {
            on.push(format!("until {}", day(at)));
        }
        (!on.is_empty()).then(|| on.join(", "))
    }

    /// A blocker nothing will close by itself: not started, not assigned,
    /// waiting on nothing, and no session or run on it.
    fn nobody_has(&self, item: &Item) -> bool {
        let Some(sessions) = &self.live.sessions else {
            return false;
        };
        item.status == "open"
            && item.assignees.is_empty()
            && self.live.runs.is_some()
            && self.open(&item.family.blockers).is_empty()
            && asks(item).next().is_none()
            && !self.runs(item).any(|_| true)
            && !sessions
                .iter()
                .any(|s| s.issue.as_deref() == Some(&item.reference))
    }

    /// It says it waits on the user, and no ask on it is open.
    fn asks_nobody(&self, item: &Item) -> bool {
        item.labels.iter().any(|l| l == self.waits_on_user) && asks(item).next().is_none()
    }

    /// Who leads `item` and whether they move it: the session its assignee
    /// names, else the one live session marked with it. Work not started
    /// counts only a session marked with it, for an assignee may be on
    /// anything. None when nobody is found.
    fn lead(&self, item: &Item, started: bool) -> Option<Lead> {
        let sessions = self.live.sessions.as_ref()?;
        let named = item.assignees.first().map(|a| assigned_session(a));
        let assigned = sessions.iter().find(|s| Some(s.name.as_str()) == named);
        let marked: Vec<&Worker> = sessions
            .iter()
            .filter(|s| s.issue.as_deref() == Some(&item.reference))
            .collect();
        if let Some(lead) = assigned {
            match lead.issue.as_deref() {
                Some(other) if !self.same_work(item, other) => {
                    // Its mark says what it works on now; whoever is marked
                    // with this one took it over. With nobody, it may have
                    // moved on just now.
                    if marked.is_empty() {
                        let touched = time(&item.updated);
                        return Some(if started && self.recent(touched) {
                            Lead::Moving(lead.name.clone())
                        } else {
                            let why = format!("{} is on {}", lead.name, id(other));
                            Lead::Quiet(Reason::LeadElsewhere, why)
                        });
                    }
                }
                None if !started => {}
                _ => return Some(self.pace(lead)),
            }
        }
        if let [only] = marked.as_slice() {
            return Some(self.pace(only));
        }
        if let Some(moving) = marked
            .iter()
            .find(|s| matches!(self.pace(s), Lead::Moving(_)))
        {
            return Some(Lead::Moving(moving.name.clone()));
        }
        let names: Vec<&str> = marked.iter().map(|s| s.name.as_str()).collect();
        let why = match (names.is_empty(), named) {
            (false, _) => format!("started for it and quiet: {}", names.join(", ")),
            (true, Some(gone)) => format!("{gone} has no live session"),
            (true, None) => String::new(),
        };
        Some(Lead::Quiet(Reason::NobodyOnIt, why))
    }

    fn pace(&self, session: &Worker) -> Lead {
        if session.working || self.recent(session.last_output) {
            return Lead::Moving(session.name.clone());
        }
        Lead::Quiet(
            Reason::Stopped,
            match session.last_output {
                Some(at) => format!("{} quiet since {}", session.name, moment(at)),
                None => format!("{} is quiet", session.name),
            },
        )
    }

    fn recent(&self, at: Option<Timestamp>) -> bool {
        at.is_some_and(|at| self.now.duration_since(at) < QUIET)
    }

    /// Whether a session marked with `marked` works on `item` too: it is the
    /// same issue, or one is above the other in the family.
    fn same_work(&self, item: &Item, marked: &str) -> bool {
        marked == item.reference
            || self.above(item).any(|up| up == marked)
            || self
                .item(marked)
                .is_some_and(|m| self.above(m).any(|up| up == item.reference))
    }

    /// The references of what `item` is under, nearest first.
    fn above(&self, item: &'a Item) -> impl Iterator<Item = &'a str> {
        // Bounded: bd refuses a loop of parents, a store edited by hand may hold one.
        std::iter::successors(item.family.parent.as_deref(), |up| {
            self.item(up)?.family.parent.as_deref()
        })
        .take(16)
    }

    fn item(&self, reference: &str) -> Option<&'a Item> {
        self.items.get(reference).copied()
    }

    /// Those of `references` not closed; one no store here holds counts as
    /// open, for nothing says it is closed.
    fn open<'b>(&self, references: &'b [String]) -> Vec<&'b str> {
        references
            .iter()
            .map(String::as_str)
            .filter(|r| self.item(r).is_none_or(|i| i.status != "closed"))
            .collect()
    }

    fn runs(&self, item: &Item) -> impl Iterator<Item = &OpenRun> {
        let runs = self.live.runs.iter().flatten();
        runs.filter(move |run| run.issue == item.reference || run.issue == item.id)
    }

    fn run(&self, item: &Item, status: &str) -> Option<String> {
        let run = self.runs(item).find(|run| run.status == status);
        run.map(|run| format!("run {}", run.name))
    }

    /// The date it waits for, and whether that has passed.
    fn until(&self, item: &Item) -> Option<(Timestamp, bool)> {
        let at = time(item.until.as_deref()?)?;
        Some((at, at <= self.now))
    }

    fn unread(&self) -> String {
        let mut parts = Vec::new();
        if self.live.sessions.is_none() {
            parts.push("sessions");
        }
        if self.live.runs.is_none() {
            parts.push("runs");
        }
        if parts.is_empty() {
            return String::new();
        }
        format!("{} could not be read", parts.join(" and "))
    }
}

/// The session an assignee names: one is written `<session> · <harness> · …`.
pub fn assigned_session(assignee: &str) -> &str {
    assignee.split(" · ").next().unwrap_or(assignee).trim()
}

/// The open asks on `item`, by the desk's ids.
pub fn asks(item: &Item) -> impl Iterator<Item = &str> {
    item.labels.iter().filter_map(|l| l.strip_prefix(ASK_LABEL))
}

/// The open Completion notice on an issue with these labels, by the desk's
/// id.
pub fn notice(labels: &[String]) -> Option<&str> {
    labels.iter().find_map(|l| l.strip_prefix(NOTICE_LABEL))
}

/// A reference's shortest name: a Bead's id.
fn id(reference: &str) -> &str {
    reference.rsplit('#').next().unwrap_or(reference)
}

fn time(written: &str) -> Option<Timestamp> {
    written.parse().ok()
}

fn day(at: Timestamp) -> String {
    at.strftime("%Y-%m-%d").to_string()
}

fn moment(at: Timestamp) -> String {
    at.strftime("%Y-%m-%d %H:%M UTC").to_string()
}

#[cfg(test)]
mod tests;
