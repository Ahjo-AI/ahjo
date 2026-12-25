//! What a job is given: what its asker declared, else what its kind held
//! before, else a cautious default.
//!
//! A kind is a project and a program. The estimates are in a file of their
//! own beside the ledger, and each starter adds its job as that ends. While
//! the file is lost or broken nobody has an estimate; the next starter makes
//! it again from the record while its job runs. So it does after a job ended
//! that no starter saw end, and until then the old ones are used. A job that
//! its starter adds and the record has too can count as two of its kind's
//! jobs, and never raises the most they held.

use std::collections::BTreeMap;
use std::fs::{OpenOptions, TryLockError};
use std::os::unix::fs::OpenOptionsExt;
use std::time::Duration;

use ahjo_admission::estimate::{ESTIMATOR, ESTIMATOR_VERSION, Ended, Kind};
use ahjo_admission::{CardNeed, Needs};
use ahjo_host_contract::claims::{AppliedFrom, FigureFrom, GpuNeed};
use ahjo_host_contract::record::{Measured, PRIVATE_FOLDER};
use serde::{Deserialize, Serialize};

use super::program::runs_anything;
use super::{Admission, Asker, Error, files, now_ms, past};

const ESTIMATES: &str = "estimates.json";
/// Held while the file is made again, which reads all of the record.
const MAKING: &str = "estimates.lock";
const VERSION: u32 = 2;

/// WSL memory for a job on the graphics card that nobody knows more of.
const CARD_JOB: u64 = 11 << 30;

/// Windows' memory for a Windows program that nobody knows more of. While
/// builds with cargo.exe ran, Windows was seen to lose up to 5 GiB, read once
/// a minute.
const WINDOWS_PROGRAM: u64 = 8 << 30;

/// By project, then program.
pub(super) type Kinds = BTreeMap<String, BTreeMap<String, Kind>>;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Estimates {
    version: u32,
    /// The record's jobs are in it too, not only those that ended since the
    /// file was lost.
    is_whole: bool,
    /// The ledger's as they were made: with another there, they are stale.
    unseen_end_at: u64,
    /// The parts of the record that could not be read the last time, which
    /// is told once.
    not_read: Vec<String>,
    kinds: Kinds,
}

impl Admission {
    /// What `asker`'s job is given of each, and where each figure came from.
    /// What it may touch is what it said it may, or what it said it holds.
    pub fn needs(&self, asker: &Asker) -> (Needs, AppliedFrom) {
        let declared = &asker.declared;
        let card = declared.gpu.map(|need| match need {
            GpuNeed::Whole => CardNeed::Whole,
            GpuNeed::Memory(memory) => CardNeed::Memory(memory),
        });
        let unknown = match card {
            Some(_) => CARD_JOB.min(self.limits.pool),
            None => self.limits.pool,
        };
        let ceiling = declared.wsl_ceiling.or(declared.wsl_memory);
        let ceiling = ceiling.unwrap_or(unknown);
        let estimate = || {
            let (project, program) = kind_of(&asker.project_folder, &asker.program)?;
            let estimates = self.estimates().filter(|estimates| estimates.is_whole)?;
            estimates.kinds.get(&project)?.get(&program)?.hold(ceiling)
        };
        let of = |is_declared| match is_declared {
            true => FigureFrom::Declared,
            false => FigureFrom::Default,
        };
        let ceiling_from = of(declared.wsl_ceiling.or(declared.wsl_memory).is_some());
        let estimated = || FigureFrom::Estimated {
            estimator: ESTIMATOR.into(),
            version: ESTIMATOR_VERSION,
        };
        let (hold, hold_from) = match declared.wsl_memory {
            Some(hold) => (hold, FigureFrom::Declared),
            None => match estimate() {
                Some(hold) => (hold, estimated()),
                None => (ceiling, ceiling_from.clone()),
            },
        };
        let unknown_of_windows = match asker.is_windows_program() {
            true => WINDOWS_PROGRAM.min(ceiling),
            false => 0,
        };
        let needs = Needs {
            hold,
            ceiling: ceiling.max(hold),
            windows: asker.declared_of_windows().unwrap_or(unknown_of_windows),
            card,
            all_cores: declared.all_cores,
        };
        let from = AppliedFrom {
            wsl_memory: hold_from,
            wsl_ceiling: ceiling_from,
            windows_memory: of(asker.declared_of_windows().is_some()),
            gpu: of(card.is_some()),
        };
        (needs, from)
    }

    /// None where they are lost, broken or of another version.
    fn estimates(&self) -> Option<Estimates> {
        let bytes = std::fs::read(self.folder.join(ESTIMATES)).ok()?;
        let estimates: Estimates = serde_json::from_slice(&bytes).ok()?;
        (estimates.version == VERSION).then_some(estimates)
    }

    /// A job of the kind has ended.
    pub(super) fn has_learned(
        &self,
        (project, program): &(String, String),
        ended: &Ended,
    ) -> Result<(), Error> {
        self.change_estimates(|estimates| {
            let programs = estimates.kinds.entry(project.clone()).or_default();
            programs.entry(program.clone()).or_default().add(ended);
        })
    }

    fn are_estimates_good(&self, unseen_end_at: u64) -> bool {
        self.estimates()
            .is_some_and(|estimates| estimates.is_whole && estimates.unseen_end_at == unseen_end_at)
    }

    /// Makes the estimates again in a thread of its own, if they are stale or
    /// not whole. It is not waited for: it ends with this process at the
    /// latest, and then the next starter does it.
    pub(super) fn make_estimates_beside(&self) {
        let ledger = files::read(&self.folder);
        if ledger.is_ok_and(|ledger| self.are_estimates_good(ledger.unseen_end_at)) {
            return;
        }
        let admission = self.clone();
        let make = move || {
            if let Err(why) = admission.make_estimates() {
                (admission.tell)(&format!("Host's estimates were not made again: {why}"));
            }
        };
        if let Err(why) = std::thread::Builder::new().spawn(make) {
            (self.tell)(&format!("Host's estimates were not made again: {why}"));
        }
    }

    /// Makes the estimates from the record, unless they are good or another
    /// process is making them. After an end that no starter saw it first
    /// waits until the meter has told it ([`Admission::meter_tells_within`]).
    pub fn make_estimates(&self) -> Result<(), Error> {
        let path = self.folder.join(MAKING);
        let failed = |error: std::io::Error| Error::Failed(format!("{}: {error}", path.display()));
        let mut open = OpenOptions::new();
        let open = open.write(true).create(true).truncate(false).mode(0o600);
        let making = open.open(&path).map_err(failed)?;
        match making.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(()),
            Err(TryLockError::Error(error)) => return Err(failed(error)),
        }
        // Read before the record: an end after this leaves them stale.
        let unseen_end_at = files::read(&self.folder)?.unseen_end_at;
        if self.are_estimates_good(unseen_end_at) {
            return Ok(());
        }
        let since = Duration::from_millis(now_ms().saturating_sub(unseen_end_at));
        std::thread::sleep(self.meter_tells_within.saturating_sub(since));
        let past = past::kinds(&self.record).map_err(Error::Failed)?;
        let mut untold = past.not_read.clone();
        self.change_estimates(|estimates| {
            untold.retain(|file| !estimates.not_read.contains(file));
            estimates.not_read = past.not_read;
            for (project, programs) in past.kinds {
                let known = estimates.kinds.entry(project).or_default();
                for (program, kind) in programs {
                    known.entry(program).or_default().merge(kind);
                }
            }
            if past.has_all_jobs {
                estimates.is_whole = true;
                estimates.unseen_end_at = unseen_end_at;
            }
        })?;
        for file in untold {
            (self.tell)(&format!(
                "Host's estimates lack a part of the record that cannot be read: {file}"
            ));
        }
        Ok(())
    }

    fn change_estimates(&self, change: impl FnOnce(&mut Estimates)) -> Result<(), Error> {
        let _lock = files::Lock::take(&self.folder, self.tell)?;
        let mut estimates = self.estimates().unwrap_or(Estimates {
            version: VERSION,
            is_whole: false,
            unseen_end_at: 0,
            not_read: Vec::new(),
            kinds: Kinds::new(),
        });
        change(&mut estimates);
        files::write_beside(&self.folder, ESTIMATES, &estimates)
    }
}

/// A job's project and program; none unless both are known, as a private
/// workspace's project never is, and the program is one that tells what the
/// job holds.
pub(super) fn kind_of(
    folder: &Measured<String>,
    program: &Measured<String>,
) -> Option<(String, String)> {
    let folder = folder.value().filter(|folder| *folder != PRIVATE_FOLDER)?;
    let program = program.value().filter(|name| !runs_anything(name))?;
    Some((project_of(folder), program.clone()))
}

/// The project a folder is of, which for a worktree is where that is from:
/// `/w/x-worktrees/y` and `/w/x/.claude/worktrees/y` are `/w/x`.
pub fn project_of(folder: &str) -> String {
    let (project, _) = folder
        .split_once("/.claude/worktrees/")
        .or_else(|| folder.split_once("-worktrees/"))
        .unwrap_or((folder, ""));
    project.to_owned()
}
