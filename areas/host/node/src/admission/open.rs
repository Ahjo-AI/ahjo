//! Puts Host in charge of a machine's room, and ends that. Host is in charge
//! where the state folder has its settings: whoever else gives out room looks
//! for that one file. So it is there last and gone last, and a process that is
//! killed in between leaves a folder that refuses jobs or one nobody asks in,
//! and never two that give out the same room. Either can be asked for again.

use std::path::PathBuf;

use super::identity::{self, Standing};
use super::{Admission, Error, Ledger, files};

/// The settings' file in the state folder.
pub(super) const SETTINGS: &str = "settings.toml";

impl Admission {
    /// Makes the ledger, and then puts `settings` in place, whose text this
    /// was made of.
    pub fn open(&self, settings: &str) -> Result<(), Error> {
        let _lock = files::Lock::make(&self.folder, self.tell)?;
        if let Some(file) = files::exists(&self.folder, SETTINGS)? {
            return Err(Error::NotEmpty(format!("{} is there", file.display())));
        }
        // One made just before by a process that was killed then.
        match files::read(&self.folder) {
            Ok(ledger) if why_in_use(&ledger).is_none() => {}
            _ => self.create_locked()?,
        }
        files::put_new(&self.folder, SETTINGS, settings.as_bytes())
    }

    /// Puts the ledger aside, and then the settings: where they are now.
    /// Nothing is changed while the ledger tells of anything that would be
    /// lost, or where that cannot be told.
    pub fn close(&self) -> Result<Vec<PathBuf>, Error> {
        if files::exists(&self.folder, files::LEDGER)?.is_some() {
            // Ends what is over, and writes the lines that wait to the record.
            self.change(|_, _| Ok(()))?;
        }
        let _lock = files::Lock::take(&self.folder, self.tell)?;
        let in_use = match files::read(&self.folder) {
            Ok(ledger) => why_in_use(&ledger),
            // Put aside just before by a process that was killed then.
            Err(Error::NoLedger(_)) => None,
            Err(error) => return Err(error),
        };
        let slice = self.cgroups.join(&self.job_slice);
        let in_use = in_use.or_else(|| match identity::populated(&self.cgroups, &slice) {
            Standing::Over => None,
            Standing::Holds => Some(format!("jobs run in {}", slice.display())),
            Standing::Unknown(why) => Some(format!("whether jobs run cannot be told ({why})")),
        });
        if let Some(why) = in_use {
            return Err(Error::InUse(why));
        }
        let at = self.here()?.at;
        let mut aside = Vec::new();
        for file in [files::LEDGER, SETTINGS] {
            aside.extend(files::put_aside(&self.folder, file, at)?);
        }
        Ok(aside)
    }
}

/// What in a ledger would be lost with it.
fn why_in_use(ledger: &Ledger) -> Option<String> {
    let counted = |n: usize, one: &str, more: &str| match n {
        0 => None,
        1 => Some(format!("1 {one}")),
        n => Some(format!("{n} {more}")),
    };
    counted(ledger.granted.len(), "job has room", "jobs have room")
        .or_else(|| counted(ledger.waiting.len(), "request waits", "requests wait"))
        .or_else(|| {
            let (one, more) = (
                "job has ended and is not in the record yet",
                "jobs have ended and are not in the record yet",
            );
            counted(ledger.ended.len(), one, more)
        })
        .or_else(|| {
            let (one, more) = (
                "line is not in the record yet",
                "lines are not in the record yet",
            );
            counted(ledger.unwritten.len(), one, more)
        })
        .or_else(|| {
            let is_kept = ledger.card_reserved.is_some();
            is_kept.then(|| {
                "the user keeps the graphics card. ahjo host reserve --none gives it back".into()
            })
        })
}
