//! What a job is given: what its asker declared, else what its kind held
//! before, else a cautious default.
//!
//! A kind is a project and a program. The estimates are in a file of their
//! own beside the ledger, and each starter adds its job as that ends. While
//! the file is lost or broken nobody has an estimate; the next starter makes
//! it again from the record while its job runs. A job counted by both, or by
//! two that made the file at once, counts once.

use std::collections::BTreeMap;
use std::fs::{OpenOptions, TryLockError};
use std::os::unix::fs::OpenOptionsExt;

use ahjo_admission::estimate::{Ended, Kind};
use ahjo_admission::{CardNeed, Needs};
use ahjo_host_contract::claims::GpuNeed;
use ahjo_host_contract::record::Measured;
use serde::{Deserialize, Serialize};

use super::{Admission, Asker, Error, files, past};

const ESTIMATES: &str = "estimates.json";
/// Held while the file is made again, which reads all of the record.
const MAKING: &str = "estimates.lock";
const VERSION: u32 = 1;

/// WSL memory for a job on the graphics card that nobody knows more of.
const CARD_JOB: u64 = 11 << 30;

/// By project, then program.
pub(super) type Kinds = BTreeMap<String, BTreeMap<String, Kind>>;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Estimates {
    version: u32,
    /// The record's jobs are in it too, not only those that ended since the
    /// file was lost.
    is_whole: bool,
    kinds: Kinds,
}

impl Admission {
    /// What `asker`'s job is given of each. What it may touch is what it said
    /// it may, or what it said it holds.
    pub fn needs(&self, asker: &Asker) -> Needs {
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
        let hold = declared.wsl_memory.or_else(estimate);
        let hold = hold.unwrap_or(unknown.min(ceiling));
        Needs {
            hold,
            ceiling: ceiling.max(hold),
            windows: declared.windows_memory.unwrap_or(0),
            card,
            all_cores: declared.all_cores,
        }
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

    /// Makes the estimates again in a thread of its own, if they are not
    /// whole. It is not waited for: it ends with this process at the latest,
    /// and then the next starter does it.
    pub(super) fn make_estimates_beside(&self) {
        if self.estimates().is_some_and(|estimates| estimates.is_whole) {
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

    /// Makes the estimates from the record, unless they are whole or another
    /// process is making them.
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
        if self.estimates().is_some_and(|estimates| estimates.is_whole) {
            return Ok(());
        }
        let (kinds, not_read) = past::kinds(&self.record).map_err(Error::Failed)?;
        for file in not_read {
            (self.tell)(&format!(
                "Host's estimates lack a part of the record that cannot be read: {file}"
            ));
        }
        self.change_estimates(|estimates| {
            for (project, programs) in kinds {
                let known = estimates.kinds.entry(project).or_default();
                for (program, kind) in programs {
                    known.entry(program).or_default().merge(kind);
                }
            }
            estimates.is_whole = true;
        })
    }

    fn change_estimates(&self, change: impl FnOnce(&mut Estimates)) -> Result<(), Error> {
        let _lock = files::Lock::take(&self.folder)?;
        let mut estimates = self.estimates().unwrap_or(Estimates {
            version: VERSION,
            is_whole: false,
            kinds: Kinds::new(),
        });
        change(&mut estimates);
        files::write_beside(&self.folder, ESTIMATES, &estimates)
    }
}

/// A job's project and program; none unless both are known.
pub(super) fn kind_of(
    folder: &Measured<String>,
    program: &Measured<String>,
) -> Option<(String, String)> {
    Some((project_of(folder.value()?), program.value()?.clone()))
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
