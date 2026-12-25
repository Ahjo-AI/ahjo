//! Makes a broken ledger again, from what is still known: the jobs' scopes
//! that are alive now, the record's lines of them, and what the broken ledger
//! still shows of lines on their way there.
//!
//! The scopes say which jobs have room, the record how much. Where the record
//! does not tell, or it or the broken ledger shows that a change may be
//! missing, a job is taken to have all it could have. So the new ledger does
//! not say that more is free than is, as far as the record and the broken
//! ledger tell: a change that left no trace in either is not known. What only
//! the broken one knew is lost: who waited, who had room and no scope yet, and
//! what the user kept of the graphics card.
//!
//! The lock is held throughout, so a starter that is to confirm or release its
//! job waits, and finds the claim in the new ledger. Killed at any moment, a
//! repair leaves the broken ledger in place or the new one, and the broken one
//! under its second name; it can be asked for again.

use std::collections::{BTreeMap, HashSet};
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use ahjo_admission::{CardNeed, Class, Needs};
use ahjo_host_contract::claims::{
    Asked, AskedOf, ClaimClass, ClaimEvent, ClaimLine, GpuNeed, Room,
};

use super::identity::{self, Group, Process, Standing};
use super::{Admission, Ended, Error, Grant, Here, Ledger, files, ledger};
use crate::meter::cgroup;

/// What a repair came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repaired {
    /// Where the broken ledger is now; none where there was none.
    pub kept: Option<PathBuf>,
    /// The jobs that run, by claim. They have their room.
    pub jobs: Vec<RepairedJob>,
    /// Where jobs were looked for, below the cgroup root.
    pub slice: PathBuf,
    /// How many claims had room, by the record, and have no job now.
    pub ended: usize,
    /// Of how many of these the starter still runs. It may be about to begin
    /// its job or to say how that ended; or the job runs in another slice.
    pub ended_with_starter: usize,
    /// Why nothing of the record was used.
    pub record_not_read: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepairedJob {
    /// The program's name, where the record tells it.
    pub program: Option<String>,
    pub unit: String,
    pub needs: Needs,
    pub figures: Figures,
}

/// Where a job's figures came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Figures {
    Record,
    /// The record may lack a change of them: the job has the most it may.
    MayHaveChanged,
    /// The record does not tell of it.
    NotInRecord,
}

/// What the record tells of a claim of Host's.
#[derive(Default)]
struct Told {
    asked: Option<AskedLine>,
    /// After the last change.
    room: Option<Room>,
    /// A line that cannot be read, or is not in the record, may be of another
    /// change.
    may_have_changed: bool,
    had_room: bool,
    has_ended: bool,
}

struct AskedLine {
    boot: String,
    at: u64,
    asked: Asked,
}

impl Admission {
    /// Puts a new ledger in the place of a broken one, or of one that is not
    /// there. An error over one that can be read, one of another version, one
    /// that the disk did not give, and where the jobs' scopes cannot be seen:
    /// then nothing was changed.
    pub fn repair(&self) -> Result<Repaired, Error> {
        let mut behind = None;
        let repaired = self.repair_locked(&mut behind);
        if let Some(why) = behind {
            (self.tell)(&why);
        }
        repaired
    }

    fn repair_locked(&self, behind: &mut Option<String>) -> Result<Repaired, Error> {
        let _lock = files::Lock::make(&self.folder, self.tell)?;
        let file = self.folder.join(files::LEDGER);
        let broken = match files::read(&self.folder) {
            Ok(_) => {
                let why = format!("{} can be read and is not broken", file.display());
                return Err(Error::NotEmpty(why));
            }
            Err(Error::Broken { .. }) => {
                let bytes = std::fs::read(&file).map_err(|error| Error::Unreadable {
                    file,
                    why: error.to_string(),
                })?;
                Some(String::from_utf8_lossy(&bytes).into_owned())
            }
            Err(Error::NoLedger(_)) => None,
            Err(error) => return Err(error),
        };
        let here = self.here()?;
        let scopes = self.scopes_alive(&here.boot)?;
        let (mut told, record_not_read) = match read_record(&self.record) {
            Ok(told) => (told, None),
            Err(why) => (BTreeMap::new(), Some(why)),
        };
        if let Some(broken) = &broken {
            takes_in_unwritten(&mut told, broken);
        }
        let (mut ledger, jobs) = self.ledger_of(scopes, &told, &here);
        let ended = ledger.ended.len();
        let with_starter = ledger.ended.iter().filter(|ended| ended.starter.pid != 0);
        let ended_with_starter = with_starter.count();
        self.reconcile(&mut ledger, &here);

        let kept = match broken {
            Some(_) => Some(files::keep(&self.folder)?),
            None => None,
        };
        files::write(&self.folder, &ledger)?;
        *behind = self.move_to_record(&mut ledger);
        Ok(Repaired {
            kept,
            jobs,
            slice: self.job_slice.clone(),
            ended,
            ended_with_starter,
            record_not_read,
        })
    }

    /// The scopes of Host's jobs with a process in them, by claim.
    fn scopes_alive(&self, boot: &str) -> Result<BTreeMap<String, Group>, Error> {
        let cannot_tell =
            |why: String| Error::NotEmpty(format!("which jobs run cannot be told ({why})"));
        // What is not there is no sign of an end where nothing is.
        if let Standing::Unknown(why) = identity::gone(&self.cgroups) {
            return Err(cannot_tell(why));
        }
        let slice = self.cgroups.join(&self.job_slice);
        let failed = |error: std::io::Error| cannot_tell(format!("{}: {error}", slice.display()));
        let mut alive = BTreeMap::new();
        let entries = match std::fs::read_dir(&slice) {
            Ok(entries) => entries,
            // It goes with its last job.
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(alive),
            Err(error) => return Err(failed(error)),
        };
        for entry in entries {
            let name = entry.map_err(failed)?.file_name();
            let claim = name.to_str().and_then(claim_of);
            let Some(claim) = claim else { continue };
            let path = self.job_slice.join(&name);
            let inode = match std::fs::metadata(self.cgroups.join(&path)) {
                Ok(found) => found.ino(),
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(error) => return Err(cannot_tell(format!("{}: {error}", path.display()))),
            };
            let group = Group {
                boot_id: boot.to_owned(),
                path,
                inode,
            };
            match group.standing(&self.cgroups, boot) {
                Standing::Holds => drop(alive.insert(claim.to_owned(), group)),
                Standing::Over => {}
                Standing::Unknown(why) => return Err(cannot_tell(why)),
            }
        }
        Ok(alive)
    }

    fn ledger_of(
        &self,
        scopes: BTreeMap<String, Group>,
        told: &BTreeMap<String, Told>,
        here: &Here,
    ) -> (Ledger, Vec<RepairedJob>) {
        let asked_now = |claim: &str| {
            let asked = told.get(claim).and_then(|told| told.asked.as_ref());
            asked.filter(|line| line.boot == here.boot)
        };
        // What was read of the machine before now is of the broken ledger's
        // time: by that no room is given.
        let mut ledger = Ledger {
            ended_at: here.now,
            windows_ended_at: here.now,
            card_ended_at: here.now,
            memory_given_back_at: here.now,
            card_given_back_at: here.now,
            // Who saw which end is not known.
            unseen_end_at: here.at,
            ..Ledger::empty()
        };
        for (claim, told) in told {
            if told.had_room && !told.has_ended && !scopes.contains_key(claim) {
                let starter = asked_now(claim).and_then(|line| {
                    Process::that_asked(&self.proc, &here.boot, line.asked.pid, line.at)
                });
                ledger.ended.push(Ended {
                    claim: claim.clone(),
                    starter: starter.unwrap_or_else(Process::gone),
                });
            }
        }
        let mut found = Vec::new();
        for (claim, group) in scopes {
            let told = told.get(&claim);
            let (needs, figures) = told
                .and_then(Told::needs)
                .unwrap_or_else(|| (self.most_of(&group), Figures::NotInRecord));
            let asked = told.and_then(|told| told.asked.as_ref());
            let class = match asked.and_then(|line| line.asked.class) {
                Some(ClaimClass::User) => Class::User,
                Some(ClaimClass::Agent) | None => Class::Agent,
                Some(ClaimClass::CanWait) => Class::CanWait,
            };
            let program = asked.and_then(|line| line.asked.program.value().cloned());
            found.push((program, figures));
            // The scope holds the room, whoever this is. Its starter lives as
            // long as the job unless it was killed, and says how that ended:
            // so it is not held to a clock that may have been set since.
            let starter = asked_now(&claim)
                .and_then(|line| Process::with_pid(&self.proc, &here.boot, line.asked.pid));
            ledger.granted.push(Grant {
                starter: starter.unwrap_or_else(Process::gone),
                unit: Some(unit_of(&claim)),
                claim,
                class,
                // Later than it was: what it takes of Windows' memory counts
                // as not yet taken for its whole time again.
                granted_at: here.now,
                needs,
                group: Some(group),
            });
        }
        share_card(&mut ledger);
        let jobs =
            std::iter::zip(&ledger.granted, found).map(|(grant, (program, figures))| RepairedJob {
                program,
                unit: unit_of(&grant.claim),
                needs: grant.needs.clone(),
                figures,
            });
        let jobs = jobs.collect();
        (ledger, jobs)
    }

    /// What a job has at most of which only the scope is known.
    fn most_of(&self, group: &Group) -> Needs {
        let file = self.cgroups.join(&group.path).join("memory.max");
        let text = std::fs::read_to_string(file).unwrap_or_default();
        let most = cgroup::ceiling(&text).flatten().unwrap_or(self.limits.pool);
        Needs {
            hold: most,
            ceiling: most,
            windows: u64::MAX,
            card: Some(CardNeed::Whole),
            all_cores: true,
        }
    }
}

/// Settles what the jobs have of the graphics card. What they share is not in
/// the record: it was no less than their parts together, so with that nothing
/// more of it is given until one of them gives some back.
///
/// Of jobs that are on it together none has it whole, whatever is known of
/// one: such a job has a part of an unknown size, beside those of the others.
/// Counted as none, with only the others' shared out, it loses nothing.
fn share_card(ledger: &mut Ledger) {
    let cards = ledger
        .granted
        .iter_mut()
        .filter_map(|grant| grant.needs.card.as_mut());
    let mut cards: Vec<&mut CardNeed> = cards.collect();
    let is_shared = cards.len() > 1;
    let mut shared = 0;
    for card in &mut cards {
        match card {
            CardNeed::Memory(memory) => shared += *memory,
            CardNeed::Whole if is_shared => **card = CardNeed::Memory(0),
            CardNeed::Whole => {}
        }
    }
    ledger.card_shared = shared;
}

impl Told {
    /// None unless the record has the line it was asked in, and that tells
    /// what a line of Host's does.
    fn needs(&self) -> Option<(Needs, Figures)> {
        let applied = &self.asked.as_ref()?.asked.applied;
        let mut needs = Needs {
            hold: applied.wsl_memory?,
            ceiling: applied.wsl_ceiling?,
            windows: applied.windows_memory?,
            card: applied.gpu.map(card),
            all_cores: applied.all_cores,
        };
        if let Some(room) = self.room {
            needs.hold = room.wsl_memory;
            needs.card = room.gpu.map(card);
        }
        if self.may_have_changed {
            // A change moves no more than these two, and no hold above the
            // ceiling.
            needs.hold = needs.hold.max(needs.ceiling);
            needs.card = Some(CardNeed::Whole);
        }
        let figures = match self.may_have_changed {
            true => Figures::MayHaveChanged,
            false => Figures::Record,
        };
        ledger::too_large(&needs)
            .is_none()
            .then_some((needs, figures))
    }
}

fn card(need: GpuNeed) -> CardNeed {
    match need {
        GpuNeed::Whole => CardNeed::Whole,
        GpuNeed::Memory(memory) => CardNeed::Memory(memory),
    }
}

fn unit_of(claim: &str) -> String {
    crate::meter::host_unit(claim)
}

fn claim_of(unit: &str) -> Option<&str> {
    let claim = unit.strip_prefix("host-")?.strip_suffix(".scope")?;
    (!claim.is_empty()).then_some(claim)
}

/// The record's claims of Host's; why, where not all of it could be read.
fn read_record(record: &Path) -> Result<BTreeMap<String, Told>, String> {
    let read = || {
        // One that is none could keep the reader waiting, and the lock.
        if !std::fs::metadata(record)?.is_file() {
            return Err(std::io::Error::other("it is not a file"));
        }
        std::fs::read(record)
    };
    let bytes = read().map_err(|error| format!("{}: {error}", record.display()))?;
    let mut claims: BTreeMap<String, Told> = BTreeMap::new();
    // A crash can have written a line again, after a later one.
    let mut changes = HashSet::new();
    for line in bytes.split(|byte| *byte == b'\n') {
        if line.is_empty() {
            continue;
        }
        let Ok(ClaimLine {
            boot_id: boot,
            claim,
            at,
            event,
            ..
        }) = serde_json::from_slice(line)
        else {
            takes_in_unread(&mut claims, &String::from_utf8_lossy(line));
            continue;
        };
        match event {
            ClaimEvent::Asked(asked) if asked.by == AskedOf::Host => {
                let told = claims.entry(claim).or_default();
                let asked = *asked;
                told.asked.get_or_insert(AskedLine { boot, at, asked });
            }
            ClaimEvent::Granted { unit, .. } if unit.as_deref() == Some(&unit_of(&claim)) => {
                claims.entry(claim).or_default().had_room = true;
            }
            ClaimEvent::Changed { to, .. } if changes.insert(line) => {
                let told = claims.entry(claim).or_default();
                told.room = Some(to);
                told.may_have_changed = false;
            }
            ClaimEvent::Released { .. } => {
                if let Some(told) = claims.get_mut(&claim) {
                    told.has_ended = true;
                }
            }
            _ => {}
        }
    }
    Ok(claims)
}

/// Takes in the lines that the text of a broken ledger still shows on their
/// way to the record, which may lack them.
fn takes_in_unwritten(claims: &mut BTreeMap<String, Told>, broken: &str) {
    // Each begins so, and nothing else in a ledger does.
    let mut lines = broken.split("{\"v\":");
    let before = lines.next().unwrap_or_default();
    if before.contains("\"event\":\"changed\"") {
        any_may_have_changed(claims);
    }
    for line in lines {
        takes_in_unread(claims, line);
    }
}

/// Takes in what a line may have said that does not parse, or that the record
/// may lack. A line of Host's has its claim before its event.
fn takes_in_unread(claims: &mut BTreeMap<String, Told>, line: &str) {
    // The end of one line and the beginning of another can be missing between
    // them, and any line where the disk has given NULs.
    let keys = ["\"v\":", "\"boot_id\":\"", "\"claim\":\"", "\"event\":\""];
    if line.contains('\0') || keys.iter().any(|key| line.matches(key).count() > 1) {
        return any_may_have_changed(claims);
    }
    let word = |key: &str| {
        let (_, rest) = line.split_once(&format!("\"{key}\":\""))?;
        Some(rest.split_once('"')?.0)
    };
    match (word("claim"), word("event")) {
        (_, Some("asked" | "waited" | "refused" | "released")) => {}
        (claim, Some("granted")) => {
            if let Some(told) = claim.and_then(|claim| claims.get_mut(claim)) {
                told.had_room = true;
            }
        }
        (Some(claim), _) => {
            if let Some(told) = claims.get_mut(claim) {
                told.may_have_changed = true;
            }
        }
        (None, _) => any_may_have_changed(claims),
    }
}

fn any_may_have_changed(claims: &mut BTreeMap<String, Told>) {
    for told in claims.values_mut() {
        told.may_have_changed = true;
    }
}
