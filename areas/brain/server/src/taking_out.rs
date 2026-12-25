//! What `brain take-out` leaves on the disk while it works, so that one that
//! is cut off is known and finished: `brain status` names it, and the next
//! run goes on from it. The command works beside the server, in the folders
//! that the instance's file names, and no request to the server starts it.

use std::collections::BTreeMap;
use std::fs::{File, TryLockError};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use ahjo_brain_engine::taking_out as engine;
pub use ahjo_brain_engine::taking_out::{Found, Named, Original, Why, at};
use ahjo_core::Error;
use ahjo_node_kit::{Config, whole_file};
use serde::{Deserialize, Serialize};

use crate::settings::{Backup, Places};

const NOTE: &str = "taking-out.json";
const LOCK: &str = "taking-out.lock";

/// What is done next. What came before is done, and doing it again is no harm.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Page,
    Files,
    Index,
    Backup,
}

/// An original that is being taken out.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Noted {
    pub original: Original,
    pub step: Step,
    /// The folder of originals that the settings named when it began.
    pub sources: PathBuf,
    /// The other pages that named one of its files then.
    pub known: Vec<String>,
    /// The hashes of the files that were deleted, which the backup is to lose
    /// also when the same file has been put in again.
    pub gone: Vec<String>,
    /// An earlier run may have deleted something of it, though `step` is the
    /// first: its page was found anew.
    pub is_begun: bool,
}

impl Noted {
    /// What is done of it, in a sentence without its end.
    pub fn so_far(&self) -> &'static str {
        match self.step {
            Step::Page => "Its page and its files may still be here",
            Step::Files => "Its page is deleted, and its files may still be here",
            Step::Index => {
                "Its page and its files are deleted, and the search index may still hold it"
            }
            Step::Backup => "It is gone from the brain, and the backup may still hold it",
        }
    }
}

/// The one run of the command on a brain, until dropped.
pub struct TakingOut {
    places: ahjo_brain_engine::Places,
    note: PathBuf,
    /// The program that takes a file out of the brain's backup.
    program: Option<PathBuf>,
    _lock: File,
}

impl TakingOut {
    /// `data` is the server's own folder. Refuses while another run works.
    pub fn begin(config: &Config, data: &Path) -> Result<TakingOut, Error> {
        let program = Backup::read(config)?;
        let places = Places::read(config, data)?;
        let failed = |error: std::io::Error| {
            Error::new(
                "internal",
                format!("{}: {error}", data.join(LOCK).display()),
            )
        };
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(data.join(LOCK))
            .map_err(failed)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                let message = "another brain take-out is at work; wait until it has ended";
                return Err(Error::new("busy", message));
            }
            Err(TryLockError::Error(error)) => return Err(failed(error)),
        }
        Ok(TakingOut {
            places: places.of_engine(),
            note: data.join(NOTE),
            program,
            _lock: lock,
        })
    }

    pub fn has_backup(&self) -> bool {
        self.program.is_some()
    }

    /// The one that was cut off, if any.
    pub fn noted(&self) -> Result<Option<Noted>, Error> {
        noted(&self.note).map_err(|why| Error::new("internal", why))
    }

    pub fn sources(&self) -> &Path {
        &self.places.sources
    }

    /// Where its page is now that nothing is at its path, and whether nothing
    /// of it could be deleted as the pages stand.
    pub fn moved(&self, noted: &Noted) -> Result<Option<(String, bool)>, Error> {
        engine::moved(&self.places, &noted.original, &noted.known)
    }

    /// What still holds the original, but for the files that `stay`.
    pub fn remains(
        &self,
        original: &Original,
        stay: &BTreeMap<String, Vec<String>>,
    ) -> Result<Vec<String>, Error> {
        engine::remains(&self.places, original, stay)
    }

    /// The original that `name` means. Nothing is changed.
    pub fn find(&self, name: &str) -> Result<Found, Error> {
        engine::find(&self.places, name)
    }

    /// Writes down what is done next, before it is done.
    pub fn note(&self, noted: &Noted) -> Result<(), Error> {
        let failed = |error: std::io::Error| {
            let message = format!("{}: {error}", self.note.display());
            Error::new("internal", message)
        };
        let text = serde_json::to_vec_pretty(noted)
            .map_err(|error| Error::new("internal", error.to_string()))?;
        whole_file::replace(&self.note, None, |file| file.write_all(&text)).map_err(failed)?;
        // A page must not be gone while nothing says that its files go too.
        #[cfg(unix)]
        if let Some(folder) = self.note.parent() {
            (File::open(folder).and_then(|folder| folder.sync_all())).map_err(failed)?;
        }
        Ok(())
    }

    /// Nothing is left to do.
    pub fn forget(&self) -> Result<(), Error> {
        std::fs::remove_file(&self.note).map_err(|error| {
            let message = format!("{}: {error}", self.note.display());
            Error::new("internal", message)
        })
    }

    /// Whether the page is as it was when it was found; none when it is gone.
    pub fn is_unchanged(&self, page: &Named) -> Result<Option<bool>, Error> {
        engine::is_unchanged(&self.places, page)
    }

    /// Deletes the files that no page names, and says which stay for which
    /// pages.
    pub fn delete_files(&self, hashes: &[String]) -> Result<BTreeMap<String, Vec<String>>, Error> {
        engine::delete_files(&self.places, hashes)
    }

    pub fn empty_index(
        &self,
        original: &Original,
        stay: &BTreeMap<String, Vec<String>>,
    ) -> Result<(), Error> {
        engine::empty_index(&self.places, original, stay)
    }

    /// Has the instance's program take these files out of the backup. What it
    /// says goes to this terminal.
    pub fn empty_backup(&self, hashes: &[String]) -> Result<(), Error> {
        let Some(program) = &self.program else {
            return Ok(());
        };
        let failed = |why: String| {
            let message = format!("the backup may still hold it: {} {why}", program.display());
            Error::new("backup_failed", message)
        };
        let ended = Command::new(program)
            .arg("--sources")
            .arg(&self.places.sources)
            .args(hashes)
            .stdin(Stdio::null())
            .status()
            .map_err(|error| failed(format!("did not run: {error}")))?;
        match ended.success() {
            true => Ok(()),
            false => Err(failed(format!("failed ({ended})"))),
        }
    }
}

fn noted(note: &Path) -> Result<Option<Noted>, String> {
    let text = match std::fs::read(note) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("{}: {error}", note.display())),
    };
    (serde_json::from_slice(&text).map(Some))
        .map_err(|error| format!("{} does not read: {error}", note.display()))
}

/// What the user is told while an original is not wholly taken out.
pub(crate) fn fault(data: &Path) -> Option<String> {
    let noted = match noted(&data.join(NOTE)) {
        Ok(noted) => noted?,
        Err(why) => {
            return Some(format!(
                "An original is not wholly taken out, and nobody can tell which: {why}."
            ));
        }
    };
    let name = &noted.original.name;
    let left = noted.so_far();
    Some(format!(
        "Taking out {name} is not finished. {left}. To finish it, run brain take-out {name} in a \
         terminal."
    ))
}
