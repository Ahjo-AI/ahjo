//! Host's admission ledger: which jobs have room on this machine and which
//! wait for it, in one file, and the one transaction that changes it. No
//! process is in charge: whoever asks takes the lock, clears away what has
//! ended, and decides for itself with [`ahjo_admission::decide`].
//!
//! `ahjo host run` ([`command`]) asks it, in a state folder it is given: heavy
//! and gpu-lock still admit this machine's jobs. Every path, limit and time
//! is given by the caller, so nothing here knows the machine's own.
//!
//! - **The file** is replaced whole, on the disk before anyone acts on it.
//!   One that is missing, cut short, of another version or that cannot be
//!   true refuses every request; it is never taken for an empty machine. Only
//!   [`Admission::create`] makes one.
//! - **A grant** is planned first: its starter holds it. Once the job's group
//!   exists the starter confirms it ([`Admission::confirm`]), and from then
//!   on the group holds it, whatever becomes of the starter. A grant ends
//!   when its holder is gone, and only then. What cannot be told stays, and
//!   [`Admission::show`] says so.
//! - **The record.** Each line for `claims.jsonl` is in the ledger before it
//!   is in the record, and leaves the ledger after, so a crash loses none
//!   and can write one twice.
//! - **Time** between processes is [`clock_ms`]'s, which nobody sets. Only
//!   the record's lines have the time of day.
//! - **What was read of the machine** is read before the lock is taken, so it
//!   can tell of an earlier ledger than the one decided on. Where that could
//!   give a wrong answer the request keeps its place and looks again at once
//!   ([`Admission::wait`]).
//!
//! - **The starter** ([`Starter`]) does all of this for one job: it asks,
//!   starts the job in a scope of its own once there is room, and stays
//!   beside it until its whole group has ended.
//! - **The readings** ([`Reader`]) are of the pool, WSL, Windows and the
//!   graphics card. The programs it asks are given to it, each with a time.
//! - **What a job needs** ([`Admission::needs`]) is what its asker declared,
//!   else what its kind held before, else a cautious default.
//!
//! `README.md` beside this says which of heavy's and gpu-lock's tests have
//! one here.
//!
//! A process and those that judge it must share a pid namespace and `/proc`.

pub mod command;
mod files;
mod identity;
mod ledger;
mod machine;
mod needs;
mod past;
mod readings;
mod sccache;
mod scope;
mod signals;
mod starter;
mod wait;
mod words;

use std::path::PathBuf;
use std::time::Duration;

use ahjo_admission as engine;
use ahjo_admission::{Answer, CardNeed, Class, Limit, Needs, Shortfall};
use ahjo_host_contract::claims::{
    self, AppliedFrom, Asked, AskedHow, AskedOf, AskingSession, CLAIMS_VERSION, ClaimClass,
    ClaimEvent, ClaimLine, EndedBy, GpuNeed, JobMeasured, Refusal, WaitNumbers, WaitReason,
};
use ahjo_host_contract::record::{Measured, UserRef};

use readings::IsOfNow;

use crate::host::units::{monotonic_us, now_ms};

pub use identity::{Group, Process, Standing};
pub use ledger::{Ended, Grant, LEDGER_VERSION, Ledger, Waiting};
pub use machine::{Program, Programs, Reader};
pub use needs::project_of;
pub use readings::{Ages, Card, Pool, Readings, Taken, Windows};
pub use sccache::Sccache;
pub use scope::{Scope, Scopes, SystemdRun, gate};
pub use signals::Signals;
pub use starter::{CLAIM_VARIABLE, Exit, Job, JobEnd, Peak, STATE_VARIABLE, Starter, own_group};
pub use wait::{Outcome, Reads};

/// Milliseconds on the clock the ledger's times and the readings' are on:
/// `CLOCK_MONOTONIC`, the same for every process until the machine starts
/// again. Setting the time of day does not move it, and it stands still while
/// the machine sleeps.
pub fn clock_ms() -> u64 {
    monotonic_us() / 1000
}

/// Where the ledger is and what it goes by.
#[derive(Clone, Debug)]
pub struct Admission {
    /// The ledger's and its lock's own folder.
    pub folder: PathBuf,
    /// `claims.jsonl`.
    pub record: PathBuf,
    /// The cgroup tree's root, and the slice below it that jobs run in.
    pub cgroups: PathBuf,
    pub job_slice: PathBuf,
    /// The process table (`/proc`).
    pub proc: PathBuf,
    pub limits: engine::Settings,
    pub ages: Ages,
    /// How long after a job's end its line may still be missing in the
    /// record: the meter asks the journal first.
    pub meter_tells_within: Duration,
    /// How often a waiting request reads the machine again while the ledger
    /// says nothing new.
    pub look_every: Duration,
    /// How often it says it still waits: well inside
    /// [`engine::Settings::repeated_within_ms`].
    pub repeat_every: Duration,
    /// Told what whoever asked is to know: why a job waits, how it starts and
    /// ends, and what could not be written, where the answer holds all the
    /// same. It is called with no lock held.
    pub tell: fn(&str),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The ledger or its lock is not there.
    NoLedger(PathBuf),
    Unreadable {
        file: PathBuf,
        why: String,
    },
    /// Written by another build, newer when the number is higher.
    OtherVersion {
        file: PathBuf,
        version: u32,
    },
    /// [`Admission::create`] will not start over what is there.
    NotEmpty(String),
    /// What was asked does not fit the claim: nothing was changed.
    Claim(String),
    /// The machine did not do its part. The change may have been made.
    Failed(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::NoLedger(file) => write!(
                f,
                "Host's ledger is not there ({}), so no job is given room. ahjo host create makes \
                 a new one",
                file.display()
            ),
            Error::Unreadable { file, why } => write!(
                f,
                "Host's ledger cannot be read ({}: {why}), so no job is given room",
                file.display()
            ),
            Error::OtherVersion { file, version } => write!(
                f,
                "Host's ledger is of version {version} and this build knows {LEDGER_VERSION} \
                 ({}), so no job is given room",
                file.display()
            ),
            Error::NotEmpty(why) => write!(f, "No new ledger is made: {why}"),
            Error::Claim(why) | Error::Failed(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for Error {}

/// A request for room, all of it at once.
#[derive(Clone, Debug)]
pub struct Ask {
    /// The claim's id, new for each request.
    pub claim: String,
    pub class: Class,
    pub needs: Needs,
    /// Where the figures in `needs` came from; none where nobody says.
    pub from: Option<AppliedFrom>,
    /// The scope its job is to start in.
    pub unit: Option<String>,
    pub asker: Asker,
}

/// Who asks, for the record: nothing here changes the answer.
#[derive(Clone, Debug)]
pub struct Asker {
    /// The program's name, never its arguments.
    pub program: Measured<String>,
    pub user: UserRef,
    pub project_folder: Measured<String>,
    pub session: Measured<AskingSession>,
    /// The claim its environment names, Host's or not: the job it runs in or
    /// came from.
    pub within: Option<String>,
    /// What kind of work it said the job is.
    pub kind: Option<String>,
    /// What it said it needs, before anything was filled in.
    pub declared: claims::Needs,
}

impl Asker {
    /// For what is told of the job.
    fn program_name(&self) -> &str {
        self.program.value().map_or("The job", String::as_str)
    }
}

/// What is in the ledger, and which of it cannot be told to be over or not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub ledger: Ledger,
    /// The claim, and why. Its room stays taken.
    pub cannot_tell: Vec<(String, String)>,
}

struct Answered {
    answer: Answer,
    /// Why, where the answer is to wait.
    reason: Option<WaitReason>,
    /// The machine never has as much, where the answer is to refuse.
    is_above_machine: bool,
    /// The answer is to wait, by readings of an earlier ledger: other ones
    /// may give another.
    is_to_look_again: bool,
}

/// What a transaction came to, and [`Ledger::freed`] on the disk after it.
struct Done<T> {
    told: T,
    freed: u64,
}

/// The moment of a transaction.
struct Here {
    /// On [`clock_ms`].
    now: u64,
    /// Unix ms, for the record's lines.
    at: u64,
    boot: String,
}

impl Admission {
    /// Makes an empty ledger. Not over one that is there, whatever is in it,
    /// and not while a process runs in the job slice: its room would be given
    /// away.
    pub fn create(&self) -> Result<(), Error> {
        let _lock = files::Lock::make(&self.folder)?;
        if let Some(file) = files::exists(&self.folder)? {
            return Err(Error::NotEmpty(format!("{} is there", file.display())));
        }
        let slice = self.cgroups.join(&self.job_slice);
        match identity::populated(&self.cgroups, &slice) {
            Standing::Over => files::write(&self.folder, &Ledger::empty()),
            Standing::Holds => Err(Error::NotEmpty(format!("jobs run in {}", slice.display()))),
            Standing::Unknown(why) => Err(Error::NotEmpty(format!(
                "whether jobs run cannot be told ({why})"
            ))),
        }
    }

    /// The ledger as it is now, without waiting for the lock.
    pub fn show(&self) -> Result<Shown, Error> {
        let ledger = files::read(&self.folder)?;
        let boot = self.boot()?;
        let granted = ledger
            .granted
            .iter()
            .map(|grant| (&grant.claim, self.standing(grant, &boot)));
        let waiting = ledger
            .waiting
            .iter()
            .map(|asked| (&asked.claim, asked.starter.standing(&self.proc, &boot)));
        let cannot_tell = granted
            .chain(waiting)
            .filter_map(|(claim, standing)| match standing {
                Standing::Unknown(why) => Some((claim.clone(), why)),
                _ => None,
            })
            .collect();
        Ok(Shown {
            ledger,
            cannot_tell,
        })
    }

    /// Asks for room, in this process's name.
    fn ask(&self, ask: Ask, readings: &Readings) -> Result<Done<Answered>, Error> {
        self.transaction(|ledger, here| {
            if ask.claim.is_empty() || ledger.has(&ask.claim) {
                return Err(Error::Claim(format!(
                    "The claim {:?} is not a new one",
                    ask.claim
                )));
            }
            if let Some(why) = ledger::too_large(&ask.needs) {
                return Err(Error::Claim(format!("The claim {} {why}", ask.claim)));
            }
            let starter = Process::this(&self.proc, &here.boot).map_err(Error::Failed)?;
            let asked = self.asked(&ask, starter.pid);
            ledger.unwritten.push(here.line(&ask.claim, asked));
            ledger.waiting.push(Waiting {
                claim: ask.claim,
                class: ask.class,
                asked_at: here.now,
                repeated_at: here.now,
                needs: ask.needs,
                starter,
                unit: ask.unit,
                waited_for: Vec::new(),
            });
            let last = ledger.waiting.len() - 1;
            Ok(self.answer(ledger, last, true, readings, here))
        })
    }

    /// The answer now to a request that waits. While it is to wait, a ledger
    /// that cannot be written (a full disk) is no reason to lose its place:
    /// the next look does the same again.
    fn look(&self, claim: &str, readings: &Readings) -> Result<Done<Answered>, Error> {
        let still_waits = |told: &Answered| matches!(told.answer, Answer::Wait { .. });
        self.transaction_unless(still_waits, |ledger, here| {
            let at = ledger.waiting.iter().position(|asked| asked.claim == claim);
            let at = at.ok_or_else(|| Error::Claim(format!("The claim {claim} does not wait")))?;
            Ok(self.answer(ledger, at, false, readings, here))
        })
    }

    /// The job of a planned grant is in the group at `path` (below the
    /// cgroup root), a process of it already there: from now on that group
    /// holds the grant. Until this has returned without an error the job must
    /// not begin.
    pub fn confirm(&self, claim: &str, path: &std::path::Path) -> Result<(), Error> {
        self.change(|ledger, here| {
            let grant = ledger.granted.iter_mut().find(|grant| grant.claim == claim);
            let grant =
                grant.ok_or_else(|| Error::Claim(format!("The claim {claim} has no room")))?;
            let group = Group::at(&self.cgroups, path, &here.boot)
                .map_err(|why| Error::Claim(format!("The claim {claim} has no group: {why}")))?;
            match &grant.group {
                Some(known) if known.inode == group.inode => {}
                Some(known) => {
                    return Err(Error::Claim(format!(
                        "The claim {claim} has the group {} already",
                        known.path.display()
                    )));
                }
                None => grant.group = Some(group),
            }
            Ok(())
        })
    }

    /// The claim's job is over, and `exit` and `measured` are what its starter
    /// saw of it, none when it never let the job begin. An error while a
    /// process of the job still runs: its room is taken.
    pub fn release(
        &self,
        claim: &str,
        exit: Option<i32>,
        measured: Option<JobMeasured>,
    ) -> Result<(), Error> {
        self.change(|ledger, here| {
            if let Some(at) = ledger.ended.iter().position(|ended| ended.claim == claim) {
                ledger.ended.remove(at);
                let ended_by = match exit {
                    Some(_) => EndedBy::Itself,
                    None => EndedBy::NotStarted,
                };
                let line = here.released(claim, exit, ended_by, measured);
                ledger.unwritten.push(line);
                return Ok(());
            }
            // What is over left `granted` as this transaction began.
            Err(Error::Claim(
                match ledger.granted.iter().find(|grant| grant.claim == claim) {
                    Some(Grant { group: Some(_), .. }) => {
                        format!("The job of the claim {claim} still runs")
                    }
                    Some(_) => format!("The claim {claim} has no job yet"),
                    None => format!("The claim {claim} has no room"),
                },
            ))
        })
    }

    /// Takes back a request that waits, or gives back room no job was started
    /// in. An error once the grant is confirmed.
    pub fn give_up(&self, claim: &str) -> Result<(), Error> {
        self.change(|ledger, here| give_back(ledger, here, claim))
    }

    /// Ends a request that waits for a graphics card that fails.
    fn refuse_card(&self, claim: &str) -> Result<(), Error> {
        self.change(|ledger, here| {
            ledger.waiting.retain(|waiting| waiting.claim != claim);
            ledger.freed += 1;
            let refused = ClaimEvent::Refused {
                why: Refusal::Failed,
                limit: Some(WaitReason::GpuSilent),
                numbers: None,
            };
            ledger.unwritten.push(here.line(claim, refused));
            Ok(())
        })
    }

    /// [`Admission::give_up`] for a claim this process may have made: never
    /// another's of the same id.
    fn take_back(&self, claim: &str) -> Result<(), Error> {
        self.change(|ledger, here| {
            let this = Process::this(&self.proc, &here.boot).map_err(Error::Failed)?;
            let waiting = ledger.waiting.iter().map(|w| (&w.claim, &w.starter));
            let granted = ledger.granted.iter().map(|g| (&g.claim, &g.starter));
            let mut all = waiting.chain(granted);
            match all.any(|(id, starter)| id == claim && *starter == this) {
                true => give_back(ledger, here, claim),
                false => Ok(()),
            }
        })
    }

    /// The grant of the job that a process in the group at `own` (below the
    /// cgroup root) is part of.
    fn around(&self, own: &std::path::Path) -> Result<Option<Grant>, Error> {
        let boot = self.boot()?;
        let grants = files::read(&self.folder)?.granted.into_iter();
        let mut around = grants.filter(|grant| {
            let is_inside = |group: &Group| own.starts_with(&group.path);
            grant.group.as_ref().is_some_and(is_inside)
                && self.standing(grant, &boot) == Standing::Holds
        });
        Ok(around.next())
    }

    /// Keeps the card, or some of its memory, for the user; none gives it
    /// back. Jobs that use it go on.
    pub fn reserve_card(&self, card: Option<CardNeed>) -> Result<(), Error> {
        if card.is_some_and(ledger::is_too_large) {
            return Err(Error::Claim("No graphics card has that much".into()));
        }
        self.change(|ledger, _| {
            if ledger.card_reserved != card {
                ledger.card_reserved = card;
                ledger.freed += 1;
            }
            Ok(())
        })
    }

    fn change(
        &self,
        change: impl FnOnce(&mut Ledger, &Here) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.transaction(change).map(|done| done.told)
    }

    fn transaction<T>(
        &self,
        change: impl FnOnce(&mut Ledger, &Here) -> Result<T, Error>,
    ) -> Result<Done<T>, Error> {
        self.transaction_unless(|_| false, change)
    }

    /// The one way the ledger is changed. Where `may_stay_unwritten` says so
    /// of what `change` came to, a ledger that cannot be written is told and
    /// is no error.
    fn transaction_unless<T>(
        &self,
        may_stay_unwritten: impl FnOnce(&T) -> bool,
        change: impl FnOnce(&mut Ledger, &Here) -> Result<T, Error>,
    ) -> Result<Done<T>, Error> {
        let mut unwritten = None;
        let done = self.locked(may_stay_unwritten, change, &mut unwritten);
        // The lock is let go: whoever reads this may be slow.
        if let Some(why) = unwritten {
            (self.tell)(&why);
        }
        done
    }

    /// With the lock held, reads the ledger, ends what is over, does
    /// `change`, writes it if anything changed, and moves the new lines to
    /// the record. An error of `change` leaves it as it was.
    fn locked<T>(
        &self,
        may_stay_unwritten: impl FnOnce(&T) -> bool,
        change: impl FnOnce(&mut Ledger, &Here) -> Result<T, Error>,
        unwritten: &mut Option<String>,
    ) -> Result<Done<T>, Error> {
        let _lock = files::Lock::take(&self.folder)?;
        let before = files::read(&self.folder)?;
        let here = Here {
            now: clock_ms(),
            at: now_ms(),
            boot: self.boot()?,
        };
        let mut ledger = before.clone();
        self.reconcile(&mut ledger, &here);
        let told = change(&mut ledger, &here)?;
        if ledger != before
            && let Err(error) = files::write(&self.folder, &ledger)
        {
            if !may_stay_unwritten(&told) {
                return Err(error);
            }
            *unwritten = Some(format!(
                "Host's ledger was not written, and is tried again: {error}"
            ));
            return Ok(Done {
                told,
                freed: before.freed,
            });
        }
        if !ledger.unwritten.is_empty() {
            let recorded = files::append(&self.record, &ledger.unwritten)
                .map_err(|error| format!("{}: {error}", self.record.display()))
                .and_then(|()| {
                    ledger.unwritten.clear();
                    files::write(&self.folder, &ledger).map_err(|error| error.to_string())
                });
            if let Err(why) = recorded {
                *unwritten = Some(format!(
                    "Host's record is behind, and is tried again at the next change: {why}"
                ));
            }
        }
        Ok(Done {
            told,
            freed: ledger.freed,
        })
    }

    /// Ends every claim whose holder is gone. Its room is free at once; how
    /// the job ended is its starter's to say while that lives.
    fn reconcile(&self, ledger: &mut Ledger, here: &Here) {
        let is_over =
            |starter: &Process| starter.standing(&self.proc, &here.boot) == Standing::Over;
        let over: Vec<Grant> = ledger
            .granted
            .extract_if(.., |grant| {
                self.standing(grant, &here.boot) == Standing::Over
            })
            .collect();
        for grant in &over {
            ledger.has_ended(grant, here.now);
        }
        ledger.ended.extend(over.into_iter().map(|grant| Ended {
            claim: grant.claim,
            starter: grant.starter,
        }));
        for ended in ledger.ended.extract_if(.., |ended| is_over(&ended.starter)) {
            let line = here.released(&ended.claim, None, EndedBy::Unknown, None);
            ledger.unwritten.push(line);
            ledger.unseen_end_at = here.at;
        }
        for left in ledger.waiting.extract_if(.., |left| is_over(&left.starter)) {
            let line = here.line(&left.claim, refused(Refusal::AskerGone, None));
            ledger.unwritten.push(line);
            ledger.freed += 1;
        }
    }

    fn standing(&self, grant: &Grant, boot: &str) -> Standing {
        match &grant.group {
            Some(group) => group.standing(&self.cgroups, boot),
            None => grant.starter.standing(&self.proc, boot),
        }
    }

    /// Decides the request at `at` in the waiting ones, and puts it where the
    /// answer says. `is_new`: it has just been put among them.
    fn answer(
        &self,
        ledger: &mut Ledger,
        at: usize,
        is_new: bool,
        readings: &Readings,
        here: &Here,
    ) -> Answered {
        let now = here.now;
        let is_of_now = readings.is_of_now(ledger, &self.ages, now);
        let (readings, told) = readings.at(now, &self.ages, ledger);
        let request = ledger.waiting[at].for_decision();
        let decide = |limits: &engine::Settings| {
            engine::decide(&ledger.for_decision(), &readings, limits, &request, now)
        };
        let mut answer = decide(&self.limits);
        // One that has not waited its time is refused only for what the
        // machine has at all.
        let is_above_machine = matches!(answer, Answer::Refuse(_)) && {
            let never_old = engine::Settings {
                front_after_ms: u64::MAX,
                ..self.limits.clone()
            };
            matches!(decide(&never_old), Answer::Refuse(_))
        };
        let is_to_look_again = match answer {
            Answer::Grant { card_shared } => {
                let mut cards = ledger.granted.iter().map(|grant| grant.needs.card);
                let sets_shared = card_shared.is_some() && !cards.any(|card| card.is_some());
                (sets_shared && !is_of_now.card)
                    || self.passes_one_at_the_front(ledger, &request, is_of_now, now)
            }
            Answer::Wait { .. } => !is_of_now.covers(&request.needs),
            Answer::Refuse(_) => !is_above_machine && !is_of_now.covers(&request.needs),
        };
        if is_to_look_again {
            let short = match answer {
                Answer::Wait { short, .. } | Answer::Refuse(short) => short,
                Answer::Grant { .. } => Shortfall {
                    limit: Limit::Card,
                    needed: 0,
                    available: None,
                },
            };
            answer = Answer::Wait {
                short,
                behind_another: false,
            };
        }
        let mut waits_for = None;
        match answer {
            Answer::Grant { card_shared } => {
                let asked = ledger.waiting.remove(at);
                if let Some(shared) = card_shared {
                    ledger.card_shared = shared;
                }
                let event = ClaimEvent::Granted {
                    unit: asked.unit.clone(),
                    readings: told,
                };
                ledger.unwritten.push(here.line(&asked.claim, event));
                ledger.granted.push(Grant {
                    claim: asked.claim,
                    class: asked.class,
                    granted_at: now,
                    needs: asked.needs,
                    starter: asked.starter,
                    unit: asked.unit,
                    group: None,
                });
            }
            Answer::Wait {
                short,
                behind_another,
            } => {
                let reason = reason(&short, ledger, request.needs.card);
                waits_for = Some(reason);
                let asked = &mut ledger.waiting[at];
                let repeat_every = self.repeat_every.as_millis() as u64;
                if now.saturating_sub(asked.repeated_at) >= repeat_every {
                    asked.repeated_at = now;
                }
                // What an earlier ledger's readings say is no reason to tell.
                let is_told = asked.waited_for.contains(&(reason, behind_another));
                if !is_to_look_again && !is_told {
                    asked.waited_for.push((reason, behind_another));
                    let event = ClaimEvent::Waited {
                        reason,
                        numbers: numbers(&short),
                        readings: told,
                        behind_another,
                    };
                    ledger.unwritten.push(here.line(&request.id, event));
                }
            }
            Answer::Refuse(short) => {
                let why = match is_above_machine {
                    true => Refusal::AboveMachineLimit,
                    false => Refusal::DoesNotFitAlone,
                };
                let reason = reason(&short, ledger, request.needs.card);
                let event = refused(why, Some((reason, &short)));
                ledger.waiting.remove(at);
                ledger.unwritten.push(here.line(&request.id, event));
                // Nobody has waited behind one that is refused as it asks.
                if !is_new {
                    ledger.freed += 1;
                }
            }
        }
        Answered {
            answer,
            reason: waits_for,
            is_above_machine,
            is_to_look_again,
        }
    }

    /// Whether room for `request` may be room kept for one that came to the
    /// front before it: by readings of an earlier ledger that one can seem
    /// not to fit alone, and then none is kept.
    fn passes_one_at_the_front(
        &self,
        ledger: &Ledger,
        request: &engine::Request,
        is_of_now: IsOfNow,
        now: u64,
    ) -> bool {
        let limits = &self.limits;
        let is_old = |asked_at: u64| now.saturating_sub(asked_at) >= limits.front_after_ms;
        let rank = |class, asked_at, id| (class, !is_old(asked_at), asked_at, id);
        let own = rank(request.class, request.asked_at, request.id.as_str());
        ledger.waiting.iter().any(|other| {
            is_old(other.asked_at)
                && now.saturating_sub(other.repeated_at) <= limits.repeated_within_ms
                && rank(other.class, other.asked_at, other.claim.as_str()) < own
                && !is_of_now.covers(&other.needs)
        })
    }

    fn asked(&self, ask: &Ask, pid: u32) -> ClaimEvent {
        let limits = &self.limits;
        ClaimEvent::Asked(Box::new(Asked {
            by: AskedOf::Host,
            how: AskedHow::Run,
            pid,
            program: ask.asker.program.clone(),
            user: ask.asker.user.clone(),
            project_folder: ask.asker.project_folder.clone(),
            session: ask.asker.session.clone(),
            within: ask.asker.within.clone(),
            priority: None,
            class: Some(match ask.class {
                Class::User => ClaimClass::User,
                Class::Agent => ClaimClass::Agent,
                Class::CanWait => ClaimClass::CanWait,
            }),
            kind: ask.asker.kind.clone(),
            declared: ask.asker.declared.clone(),
            applied: claims::Needs {
                wsl_memory: Some(ask.needs.hold),
                wsl_ceiling: Some(ask.needs.ceiling),
                windows_memory: Some(ask.needs.windows),
                gpu: ask.needs.card.map(|card| match card {
                    CardNeed::Whole => GpuNeed::Whole,
                    CardNeed::Memory(memory) => GpuNeed::Memory(memory),
                }),
                all_cores: ask.needs.all_cores,
            },
            applied_from: ask.from.clone(),
            settings: claims::Settings::Host {
                pool: limits.pool,
                wsl_total: limits.wsl_total,
                wsl_floor: limits.wsl_floor,
                windows_floor: limits.windows_floor,
                windows_ramp_ms: limits.windows_ramp_ms,
                all_core_jobs: limits.all_core_jobs as u32,
                gpu_headroom: limits.card_headroom,
                front_after_ms: limits.front_after_ms,
                repeated_within_ms: limits.repeated_within_ms,
            },
        }))
    }

    fn boot(&self) -> Result<String, Error> {
        let file = self.proc.join("sys/kernel/random/boot_id");
        match std::fs::read_to_string(&file) {
            Ok(boot) if !boot.trim().is_empty() => Ok(boot.trim().to_owned()),
            Ok(_) => Err(Error::Failed(format!("{} is empty", file.display()))),
            Err(error) => Err(Error::Failed(format!("{}: {error}", file.display()))),
        }
    }
}

impl Here {
    fn line(&self, claim: &str, event: ClaimEvent) -> ClaimLine {
        ClaimLine {
            v: CLAIMS_VERSION,
            boot_id: self.boot.clone(),
            claim: claim.to_owned(),
            at: self.at,
            lost: 0,
            event,
        }
    }

    fn released(
        &self,
        claim: &str,
        exit: Option<i32>,
        ended_by: EndedBy,
        measured: Option<JobMeasured>,
    ) -> ClaimLine {
        let released = ClaimEvent::Released {
            exit,
            ended_by: Some(ended_by),
            measured,
        };
        self.line(claim, released)
    }
}

/// Takes the claim's request or planned grant out of the ledger.
fn give_back(ledger: &mut Ledger, here: &Here, claim: &str) -> Result<(), Error> {
    if let Some(at) = ledger.waiting.iter().position(|w| w.claim == claim) {
        ledger.waiting.remove(at);
        let line = here.line(claim, refused(Refusal::AskerGaveUp, None));
        ledger.unwritten.push(line);
        ledger.freed += 1;
        return Ok(());
    }
    let mut granted = ledger.granted.iter();
    let at = granted.position(|grant| grant.claim == claim && grant.group.is_none());
    let at = at.ok_or_else(|| Error::Claim(format!("The claim {claim} has nothing to give up")))?;
    let grant = ledger.granted.remove(at);
    ledger.has_ended(&grant, here.now);
    let line = here.released(claim, None, EndedBy::NotStarted, None);
    ledger.unwritten.push(line);
    Ok(())
}

fn refused(why: Refusal, short: Option<(WaitReason, &Shortfall)>) -> ClaimEvent {
    ClaimEvent::Refused {
        why,
        limit: short.map(|(limit, _)| limit),
        numbers: short.and_then(|(_, short)| numbers(short)),
    }
}

fn numbers(short: &Shortfall) -> Option<WaitNumbers> {
    Some(WaitNumbers {
        needed: short.needed,
        available: i64::try_from(short.available?).unwrap_or(i64::MAX),
        floor: None,
    })
}

/// The limit a request does not fit under, in the record's words.
fn reason(short: &Shortfall, ledger: &Ledger, card: Option<CardNeed>) -> WaitReason {
    let is_read = short.available.is_some();
    match (short.limit, is_read) {
        (Limit::Pool, true) => WaitReason::Pool,
        (Limit::Pool, false) => WaitReason::PoolSilent,
        (Limit::WslFloor, true) => WaitReason::WslFloor,
        (Limit::WslFloor, false) => WaitReason::WslSilent,
        (Limit::WindowsFloor, true) => WaitReason::WindowsFloor,
        (Limit::WindowsFloor, false) => WaitReason::WindowsSilent,
        (Limit::Cores, _) => WaitReason::Cores,
        (Limit::Card, false) => WaitReason::GpuSilent,
        (Limit::Card, true) => {
            let mut granted = ledger.granted.iter().map(|grant| grant.needs.card);
            if ledger.card_reserved == Some(CardNeed::Whole) {
                WaitReason::GpuReservation
            } else if card == Some(CardNeed::Whole)
                || granted.any(|card| card == Some(CardNeed::Whole))
            {
                WaitReason::GpuBusy
            } else {
                WaitReason::GpuMemory
            }
        }
    }
}
