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
    /// The program that takes it out of the backup, once the settings named
    /// one: from then on the backup is owed.
    pub backup: Option<PathBuf>,
    /// Which file the search index was when the user was asked.
    pub index: String,
    /// The pages that came to name its files when its own was not at its path
    /// any more: one may be that page, by another name.
    pub renamed: Vec<String>,
}

impl Noted {
    /// What is done of it, in a sentence without its end.
    pub fn so_far(&self) -> String {
        let renamed = self.renamed.join(" or ");
        match (self.step, renamed.is_empty()) {
            (Step::Page, _) => "Its page and its files may still be here".into(),
            (Step::Files, true) => "Its page is deleted, and its files may still be here".into(),
            (Step::Index, true) => {
                "Its page and its files are deleted, and the search index may still hold it".into()
            }
            (Step::Backup, true) => {
                "It is gone from the brain, and the backup may still hold it".into()
            }
            (step, false) => {
                let rest = match step {
                    Step::Index => "the search index may still hold the rest",
                    Step::Backup => "the backup may still hold the rest",
                    _ => "its files may still be here",
                };
                format!("Its page may now be {renamed}, which stays, and {rest}")
            }
        }
    }
}

/// The one run of the command on a brain, until dropped.
pub struct TakingOut {
    places: ahjo_brain_engine::Places,
    note: PathBuf,
    /// The program that takes a file out of the brain's backup.
    program: Option<PathBuf>,
    /// Where the user names it.
    setting: String,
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
            setting: Backup::setting(config),
            _lock: lock,
        })
    }

    /// The program that takes a file out of the brain's backup, if one is named.
    pub fn backup(&self) -> Option<&Path> {
        self.program.as_deref()
    }

    /// Where the user names that program.
    pub fn setting(&self) -> &str {
        &self.setting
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

    /// The pages that came to name its files since the user was asked.
    pub fn named_since(&self, noted: &Noted) -> Result<Vec<String>, Error> {
        engine::named_since(&self.places, &noted.original, &noted.known)
    }

    /// Where the older versions of the pages are, as a person says it.
    pub fn elsewhere(&self) -> &'static str {
        engine::elsewhere(&self.places)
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
        let found = engine::find(&self.places, name)?;
        match found.is_stored {
            true => Ok(found),
            false => Err(self.not_stored(&found)),
        }
    }

    /// With how to take it out of the backup, which may be all that holds it.
    fn not_stored(&self, found: &Found) -> Error {
        let hashes = &found.original.hashes;
        let mut message = format!(
            "the original {}… is not in the folder of originals, {}",
            &hashes[0][..12],
            self.places.sources.display()
        );
        let is_stored =
            |hash: &String| (found.files.iter()).any(|(name, _)| name.starts_with(hash.as_str()));
        let mut left = (hashes.iter())
            .filter(|hash| !is_stored(hash) && !found.stay.contains_key(*hash))
            .map(String::as_str)
            .peekable();
        if left.peek().is_some() {
            message.push_str(&match &self.program {
                Some(program) => {
                    let begin = [program, Path::new("--sources"), &self.places.sources];
                    let words: Vec<String> = (begin.iter())
                        .map(|word| shell_word(&word.display().to_string()))
                        .chain(left.map(str::to_owned))
                        .collect();
                    format!(
                        "\nIf only the backup holds it, this takes it out there for good, and does \
                         not ask first:\n  {}",
                        words.join(" ")
                    )
                }
                None => format!(
                    "\nWhether a backup holds it cannot be told: no program that takes files out \
                     of one is named ({})",
                    self.setting
                ),
            });
        }
        Error::new("refused", message)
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

    pub fn index(&self) -> Result<String, Error> {
        engine::index(&self.places)
    }

    /// Fails once when the search index is another file than when this began,
    /// and takes the new one for its index from then on.
    pub fn is_same_index(&self, noted: &mut Noted) -> Result<(), Error> {
        let now = self.index()?;
        if now == noted.index {
            return Ok(());
        }
        noted.index = now;
        self.note(noted)?;
        let message = format!(
            "the search index in {} was made anew since this began. If the earlier one was moved \
             or copied, it still holds the original: delete it yourself, then run this again",
            self.places.index.display()
        );
        Err(Error::new("index_failed", message))
    }

    pub fn empty_index(
        &self,
        original: &Original,
        stay: &BTreeMap<String, Vec<String>>,
    ) -> Result<(), Error> {
        engine::empty_index(&self.places, original, stay)
    }

    /// Has the instance's program take these files out of the backup, and
    /// gives what it says of that: nobody here can look into the backup.
    pub fn empty_backup(&self, noted: &Noted) -> Result<String, Error> {
        let failed = |why: String| {
            let message = format!("the backup may still hold it: {why}");
            Error::new("backup_failed", message)
        };
        let Some(program) = &self.program else {
            let was = (noted.backup.iter()).map(|was| format!(", which was {}", was.display()));
            return Err(failed(format!(
                "its program is not named any more. Set {}{}",
                self.setting,
                was.collect::<String>()
            )));
        };
        let name = program.display();
        let ended = Command::new(program)
            .arg("--sources")
            .arg(&self.places.sources)
            .args(&noted.gone)
            .stdin(Stdio::null())
            .output()
            .map_err(|error| failed(format!("its program {name} did not run: {error}")))?;
        let [said, faults] =
            [&ended.stdout, &ended.stderr].map(|said| String::from_utf8_lossy(said));
        let (said, faults) = (said.trim(), faults.trim());
        match (ended.status.success(), said.is_empty()) {
            (true, false) => Ok(said.to_owned()),
            (true, true) => Err(failed(format!(
                "its program {name} ended without saying what it did"
            ))),
            (false, _) => {
                let all = [said, faults].join("\n");
                Err(failed(format!(
                    "its program {name} failed ({}) and says:\n{}",
                    ended.status,
                    indented(all.trim())
                )))
            }
        }
    }
}

/// Each line two spaces in, as what belongs to the line before.
pub fn indented(text: &str) -> String {
    (text.lines().map(|line| format!("  {line}")))
        .collect::<Vec<_>>()
        .join("\n")
}

/// `word` as a shell reads it back whole.
fn shell_word(word: &str) -> String {
    let is_plain = |letter: char| letter.is_ascii_alphanumeric() || "/._-+:@%".contains(letter);
    match word.chars().all(is_plain) {
        true => word.to_owned(),
        false => format!("'{}'", word.replace('\'', r"'\''")),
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
