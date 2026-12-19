//! The brain's folder, read again wherever its files changed.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use ahjo_core::Error;

use crate::check::{Check, Checked};
use crate::pages::{Files, Pages};
use crate::policy::{self, Policy};

pub struct Folder {
    pub root: PathBuf,
    now: Mutex<Arc<Moment>>,
}

/// The brain as its files stood at one moment.
#[derive(Default)]
pub struct Moment {
    /// The policy file's text, as last seen.
    policy_text: String,
    pub policy: Arc<Policy>,
    /// What is wrong with it. `policy` is the last one that read.
    policy_fault: Option<String>,
    pub files: Files,
    pub pages: Pages,
}

impl Folder {
    pub fn new(root: &Path) -> Folder {
        Folder {
            root: root.to_owned(),
            now: Mutex::default(),
        }
    }

    /// The brain as its files stand now.
    pub fn now(&self) -> Result<Arc<Moment>, Error> {
        let mut held = self.now.lock().unwrap_or_else(PoisonError::into_inner);
        let before = held.clone();
        let file = self.root.join(policy::FILE);
        let (text, read) = match std::fs::read_to_string(&file) {
            Ok(text) if text == before.policy_text => (text, None),
            Ok(text) => {
                let read = Policy::read(&text);
                (text, Some(read))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let is_gone = !before.policy_text.is_empty() || before.policy_fault.is_some();
                (String::new(), is_gone.then(|| Ok(Policy::default())))
            }
            Err(error) => (String::new(), Some(Err(error.to_string()))),
        };
        let (policy, policy_fault, is_other) = match read {
            None => (before.policy.clone(), before.policy_fault.clone(), false),
            Some(Ok(policy)) => (Arc::new(policy), None, true),
            Some(Err(fault)) => (before.policy.clone(), Some(fault), false),
        };
        let nothing = Files::default();
        let known = if is_other { &nothing } else { &before.files };
        let (files, is_changed) = known.follow(&self.root, &policy)?;
        if !is_changed
            && !is_other
            && text == before.policy_text
            && policy_fault == before.policy_fault
        {
            return Ok(before);
        }
        let now = Arc::new(Moment {
            pages: Pages::of(&files, &policy),
            policy_text: text,
            policy,
            policy_fault,
            files,
        });
        *held = now.clone();
        Ok(now)
    }
}

impl Moment {
    /// What is wrong with the copies in `copies` of the files at `paths`,
    /// among the other files as they are; none when those have changed in a
    /// way that the copies must be made again.
    pub fn check_copies(&self, root: &Path, copies: &Path, paths: &[String]) -> Option<Checked> {
        let policy = std::fs::read_to_string(copies.join(policy::FILE)).unwrap_or_default();
        if paths.iter().any(|path| path == policy::FILE)
            && self.policy_fault.is_none()
            && policy != self.policy_text
        {
            return None;
        }
        let files = self.files.copied(copies, paths, &self.policy)?;
        let pages = Pages::of(&files, &self.policy);
        let check = Check {
            copies: Some(copies),
            files: &files,
            pages: &pages,
            ..self.check(root)
        };
        Some(check.run(Some(paths)))
    }

    pub fn check<'a>(&'a self, root: &'a Path) -> Check<'a> {
        Check {
            root,
            copies: None,
            policy: &self.policy,
            policy_fault: self.policy_fault.as_deref(),
            files: &self.files,
            pages: &self.pages,
        }
    }
}
