//! What the ledger file holds, and whether what was read can be true.

use std::collections::HashSet;

use ahjo_admission as engine;
use ahjo_admission::{CardNeed, Class, Needs};
use ahjo_host_contract::claims::{ClaimLine, WaitReason};
use serde::{Deserialize, Serialize};

use super::identity::{Group, Process};

/// The version of the file's shape. Any change of it is a new version, an
/// added field too: a build that does not know a field would write the file
/// back without it, so it refuses the file.
pub const LEDGER_VERSION: u32 = 4;

/// More than any machine has, in bytes (a pebibyte), and more claims than
/// one could hold: below them no sum the decision makes overflows.
const MOST_BYTES: u64 = 1 << 50;
const MOST_CLAIMS: usize = 4096;
/// More changes than a ledger lives to see.
const MOST_FREED: u64 = 1 << 60;

/// Its times are [`super::clock_ms`]'s, but `unseen_end_at` and those of the
/// lines in `unwritten`, which are Unix time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ledger {
    pub version: u32,
    /// Raised by each change that may let a waiting request start: what the
    /// waiting processes watch, so that nobody wakes for a repeat.
    pub freed: u64,
    /// When a grant last ended, one that was given Windows memory, and one
    /// that used the graphics card. What
    /// was read of the machine before then still counts that job's memory as
    /// used, while nothing here says whose it is.
    pub ended_at: u64,
    pub windows_ended_at: u64,
    pub card_ended_at: u64,
    pub granted: Vec<Grant>,
    /// In the order they asked.
    pub waiting: Vec<Waiting>,
    /// Claims whose job is gone and whose starter is still to say how it
    /// ended. They hold no room.
    pub ended: Vec<Ended>,
    /// When, in Unix time, a claim was last found to be over whose starter
    /// was gone too: what its job held is in no estimate until they are made
    /// again from the record.
    pub unseen_end_at: u64,
    /// What the user keeps of the graphics card.
    pub card_reserved: Option<CardNeed>,
    /// [`engine::Ledger::card_shared`].
    pub card_shared: u64,
    /// Lines on their way to `claims.jsonl`, kept until they are in it.
    pub unwritten: Vec<ClaimLine>,
}

/// A claim that has room: planned while `group` is none, and then held by
/// its starter; confirmed after, and held by the group.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub claim: String,
    pub class: Class,
    /// On [`super::clock_ms`]; the record has the time of day.
    pub granted_at: u64,
    pub needs: Needs,
    pub starter: Process,
    /// The scope its job is to start in.
    pub unit: Option<String>,
    pub group: Option<Group>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Waiting {
    pub claim: String,
    pub class: Class,
    /// On [`super::clock_ms`], as is `repeated_at`; the record has the time
    /// of day.
    pub asked_at: u64,
    /// When its process last said it still waits.
    pub repeated_at: u64,
    pub needs: Needs,
    pub starter: Process,
    /// The scope its job is to start in.
    pub unit: Option<String>,
    /// Each reason told so far, and whether it was behind another request.
    pub waited_for: Vec<(WaitReason, bool)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ended {
    pub claim: String,
    pub starter: Process,
}

impl Ledger {
    pub(super) fn empty() -> Ledger {
        Ledger {
            version: LEDGER_VERSION,
            freed: 0,
            ended_at: 0,
            windows_ended_at: 0,
            card_ended_at: 0,
            granted: Vec::new(),
            waiting: Vec::new(),
            ended: Vec::new(),
            unseen_end_at: 0,
            card_reserved: None,
            card_shared: 0,
            unwritten: Vec::new(),
        }
    }

    fn claims(&self) -> impl Iterator<Item = &str> {
        let granted = self.granted.iter().map(|grant| &grant.claim);
        let waiting = self.waiting.iter().map(|waiting| &waiting.claim);
        let ended = self.ended.iter().map(|ended| &ended.claim);
        granted.chain(waiting).chain(ended).map(String::as_str)
    }

    pub(super) fn has(&self, claim: &str) -> bool {
        self.claims().any(|known| known == claim)
    }

    /// `grant`, just taken out of `granted`, holds nothing from `now` on.
    pub(super) fn has_ended(&mut self, grant: &Grant, now: u64) {
        self.freed += 1;
        self.ended_at = now;
        if grant.needs.windows > 0 {
            self.windows_ended_at = now;
        }
        if grant.needs.card.is_some() {
            self.card_ended_at = now;
        }
    }

    /// Why this can be no ledger Host wrote. Only what must hold whatever
    /// the machine's limits are now: they may have been lowered under jobs
    /// that run.
    pub(super) fn impossible(&self) -> Option<String> {
        let mut seen = HashSet::new();
        if let Some(twice) = self.claims().find(|claim| !seen.insert(*claim)) {
            return Some(format!("the claim {twice} is in it twice"));
        }
        if seen.len() > MOST_CLAIMS {
            return Some(format!("it has {} claims", seen.len()));
        }
        if self.freed > MOST_FREED {
            return Some(format!("room came free {} times", self.freed));
        }
        let granted = self
            .granted
            .iter()
            .map(|grant| (&grant.claim, &grant.needs));
        let waiting = self
            .waiting
            .iter()
            .map(|asked| (&asked.claim, &asked.needs));
        for (claim, needs) in granted.chain(waiting) {
            if let Some(why) = too_large(needs) {
                return Some(format!("the claim {claim} {why}"));
            }
        }
        if self.card_shared > MOST_BYTES || self.card_reserved.is_some_and(is_too_large) {
            return Some("no graphics card has what it says of it".into());
        }
        let cards: Vec<CardNeed> = self
            .granted
            .iter()
            .filter_map(|grant| grant.needs.card)
            .collect();
        if cards.contains(&CardNeed::Whole) && cards.len() > 1 {
            return Some("one job has the whole graphics card and another a part".into());
        }
        let memory: u64 = cards.iter().map(|card| memory_of(*card)).sum();
        if memory > self.card_shared {
            return Some(format!(
                "jobs have {memory} bytes of the graphics card, of {} there were",
                self.card_shared
            ));
        }
        None
    }

    /// The ledger as the decision takes it.
    pub(super) fn for_decision(&self) -> engine::Ledger {
        engine::Ledger {
            granted: self
                .granted
                .iter()
                .map(|grant| engine::Granted {
                    id: grant.claim.clone(),
                    granted_at: grant.granted_at,
                    needs: grant.needs.clone(),
                })
                .collect(),
            waiting: self.waiting.iter().map(Waiting::for_decision).collect(),
            card_reserved: self.card_reserved,
            card_shared: self.card_shared,
        }
    }
}

impl Waiting {
    pub(super) fn for_decision(&self) -> engine::Request {
        engine::Request {
            id: self.claim.clone(),
            class: self.class,
            asked_at: self.asked_at,
            repeated_at: self.repeated_at,
            needs: self.needs.clone(),
        }
    }
}

fn memory_of(card: CardNeed) -> u64 {
    match card {
        CardNeed::Whole => 0,
        CardNeed::Memory(memory) => memory,
    }
}

pub(super) fn is_too_large(card: CardNeed) -> bool {
    memory_of(card) > MOST_BYTES
}

/// Why `needs` are no needs of a job. Windows memory is not bounded here:
/// the decision adds it up without overflow.
pub(super) fn too_large(needs: &Needs) -> Option<String> {
    let most = needs.hold.max(needs.ceiling);
    let most = most.max(needs.card.map_or(0, memory_of));
    (most > MOST_BYTES).then(|| format!("asks for {most} bytes, more than any machine has"))
}
