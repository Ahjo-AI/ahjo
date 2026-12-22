//! Backing the desk up, and saying when the backups its settings expect do
//! not come.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ahjo_core::Error;
use ahjo_desk_contract::{DeskBackedUp, DeskBackup, NotBackedUp};
use ahjo_desk_engine::{Backed, Copies, Source, Store};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::blocking;
use crate::media::Media;
use crate::settings::BackupSection;

/// The file in the data folder that says how the last one went.
const RECORD: &str = "backup.json";

pub(crate) struct Backups {
    pub store: Arc<Store>,
    pub copies: Arc<Copies>,
    /// The server's id.
    pub id: String,
    /// What its instance is called.
    pub instance: String,
    /// The instance's file.
    pub file: PathBuf,
    /// The backups its settings expect.
    pub expected: Option<BackupSection>,
    record: PathBuf,
    last: Mutex<Last>,
    /// One at a time.
    turn: Mutex<()>,
}

/// How the last backup to the folder in the settings went.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Last {
    folder: PathBuf,
    /// When the last whole one was made.
    at: Option<Timestamp>,
    /// How many files that one lacks.
    lacks: usize,
    /// Why none came of the last try.
    failed: Option<String>,
}

/// Tells the work that nobody waits for it any more.
struct Waited(Arc<AtomicBool>);

impl Drop for Waited {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl Backups {
    pub fn open(
        store: Arc<Store>,
        copies: Arc<Copies>,
        id: String,
        file: &Path,
        data: &Path,
        expected: Option<BackupSection>,
    ) -> Backups {
        let record = data.join(RECORD);
        let last: Last = (fs::read(&record).ok())
            .and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default();
        // One to another folder says nothing of this one.
        let is_this = |expected: &BackupSection| expected.folder == last.folder;
        let last = match &expected {
            Some(expected) if !is_this(expected) => Last {
                folder: expected.folder.clone(),
                ..Last::default()
            },
            _ => last,
        };
        let instance = file.file_stem().unwrap_or_default().to_string_lossy();
        Backups {
            store,
            copies,
            id,
            instance: instance.into_owned(),
            file: file.to_owned(),
            expected,
            record,
            last: Mutex::new(last),
            turn: Mutex::default(),
        }
    }

    /// Makes one, and stops when nobody waits for it any more, as when the
    /// server ends.
    pub async fn make(self: Arc<Self>, asked: DeskBackup) -> Result<DeskBackedUp, Error> {
        let is_over = Arc::new(AtomicBool::new(false));
        let _waited = Waited(is_over.clone());
        blocking(move || self.make_now(asked, &is_over)).await
    }

    fn make_now(&self, asked: DeskBackup, is_over: &AtomicBool) -> Result<DeskBackedUp, Error> {
        let expected = self.expected.as_ref().map(|expected| &expected.folder);
        let folder = match (asked.folder.map(PathBuf::from), expected) {
            (Some(folder), _) if !folder.is_absolute() => {
                let why = format!(
                    "{} is a folder on the desk's own machine: give its whole path",
                    folder.display()
                );
                return Err(Error::new("bad_folder", why));
            }
            (Some(folder), _) => folder,
            (None, Some(folder)) => folder.clone(),
            (None, None) => {
                let why = "Name the folder to back up to, or set [desk.backup] folder";
                return Err(Error::new("bad_folder", why));
            }
        };
        let _turn = self.turn.lock().unwrap_or_else(PoisonError::into_inner);
        let counts = expected == Some(&folder);
        if counts {
            // Until it ends: the server may be killed meanwhile.
            let last = Last {
                failed: Some("it did not finish".into()),
                ..self.last()
            };
            self.keep(&last)?;
        }
        let made = self.back_up(&folder, is_over);
        if counts {
            let last = match &made {
                Ok(backed) => Last {
                    folder: folder.clone(),
                    at: backed.at.parse().ok(),
                    lacks: backed.lacks.len(),
                    failed: None,
                },
                Err(error) => Last {
                    failed: Some(error.message.clone()),
                    ..self.last()
                },
            };
            *self.last.lock().unwrap_or_else(PoisonError::into_inner) = last.clone();
            self.keep(&last)?;
        }
        let backed = made?;
        Media::clear_unnamed(&self.store, &self.copies);
        let lacks = backed.lacks.into_iter().map(|lack| NotBackedUp {
            ask: lack.ask,
            name: lack.name,
            why: lack.why,
        });
        Ok(DeskBackedUp {
            folder: folder.to_string_lossy().into_owned(),
            at: backed.at,
            files: backed.files,
            copied: backed.copied,
            lacks: lacks.collect(),
        })
    }

    fn back_up(&self, folder: &Path, is_over: &AtomicBool) -> Result<Backed, Error> {
        let settings = fs::read_to_string(&self.file).map_err(|error| {
            Error::new("store_failed", format!("{}: {error}", self.file.display()))
        })?;
        let source = Source {
            id: self.id.clone(),
            instance: self.instance.clone(),
            settings,
        };
        self.store.back_up(&self.copies, &source, folder, is_over)
    }

    fn last(&self) -> Last {
        let last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        last.clone()
    }

    fn keep(&self, last: &Last) -> Result<(), Error> {
        let failed = |error: String| Error::new("store_failed", error);
        let text = serde_json::to_vec(last).map_err(|error| failed(error.to_string()))?;
        fs::write(&self.record, text)
            .map_err(|error| failed(format!("{}: {error}", self.record.display())))
    }

    /// What needs the user, a line each.
    pub fn needs(&self) -> Vec<String> {
        match &self.expected {
            Some(expected) => needs(expected, &self.last(), Timestamp::now()),
            None => Vec::new(),
        }
    }
}

fn needs(expected: &BackupSection, last: &Last, now: Timestamp) -> Vec<String> {
    let folder = expected.folder.display();
    let mut needs = Vec::new();
    if let Some(why) = &last.failed {
        needs.push(format!("The last backup to {folder} failed: {why}"));
    }
    match last.at {
        None => needs.push(format!(
            "There is no backup in {folder} yet: run desk backup"
        )),
        Some(at) if now.duration_since(at).as_secs() > i64::from(expected.hours) * 3600 => {
            let hours = expected.hours;
            needs.push(format!(
                "The last whole backup to {folder} is from {at}, more than {hours} hours ago"
            ));
        }
        Some(_) if last.lacks > 0 => needs.push(format!(
            "The last backup to {folder} lacks {} files: desk backup names them",
            last.lacks
        )),
        Some(_) => {}
    }
    needs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_backup_that_failed_is_overdue_or_lacks_files_is_said() {
        let expected = BackupSection {
            folder: "/b".into(),
            hours: 48,
        };
        let at: Timestamp = "2026-01-01T00:00:00Z".parse().unwrap();
        let after = |hours: i64| at + jiff::SignedDuration::from_hours(hours);
        let last = Last {
            folder: "/b".into(),
            at: Some(at),
            ..Last::default()
        };
        let said = |last: &Last, now| needs(&expected, last, now).join("\n");
        assert_eq!(said(&last, after(48)), "");
        assert!(said(&last, after(49)).contains("more than 48 hours ago"));
        assert!(said(&Last::default(), at).contains("There is no backup in /b yet"));
        let lacks = Last {
            lacks: 2,
            ..last.clone()
        };
        assert!(said(&lacks, at).contains("lacks 2 files"));
        let failed = Last {
            failed: Some("the disk is full".into()),
            ..last
        };
        assert!(said(&failed, at).contains("failed: the disk is full"));
    }
}
