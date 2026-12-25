//! The brain's folder, read again wherever its files changed.

use std::collections::BTreeSet;
use std::panic::resume_unwind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

use ahjo_core::Error;

use crate::check::{Check, Checked};
use crate::pages::{Files, Pages};
use crate::policy::{self, Policy};
use crate::watch::{Changed, Listener, Watch};

pub struct Folder {
    pub root: PathBuf,
    /// The policy while the folder has no file of one.
    without: String,
    held: Mutex<Held>,
}

struct Held {
    moment: Arc<Moment>,
    watch: Watch,
    /// Whether the whole folder was looked through, with `watch` hearing.
    is_looked: bool,
    /// Where the files were found other than events told.
    missed: BTreeSet<String>,
}

/// The brain as its files stood at one moment.
#[derive(Default)]
pub struct Moment {
    /// The policy file's text, as last seen.
    pub policy_text: String,
    pub policy: Arc<Policy>,
    /// What is wrong with it. `policy` is the last one that read.
    pub policy_fault: Option<String>,
    pub files: Files,
    pub pages: Pages,
}

/// What an earlier run knew of the files, and the policy it read them with.
#[derive(Default)]
pub struct Known {
    pub policy_text: String,
    pub files: Files,
}

impl Folder {
    pub fn new(root: &Path, without: &str, known: Known) -> Folder {
        let moment = match Policy::read(&known.policy_text) {
            Ok(policy) => Moment {
                policy_text: known.policy_text,
                policy: Arc::new(policy),
                files: known.files,
                ..Moment::default()
            },
            Err(_) => Moment::default(),
        };
        Folder {
            root: root.to_owned(),
            without: without.to_owned(),
            held: Mutex::new(Held {
                moment: Arc::new(moment),
                watch: Watch::new(root),
                is_looked: false,
                missed: BTreeSet::new(),
            }),
        }
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The brain as its files stand now.
    pub fn now(&self) -> Result<Arc<Moment>, Error> {
        let mut held = self.held();
        let held = &mut *held;
        let before = held.moment.clone();
        let mut changed = held.watch.changed(&self.root);
        let file = self.root.join(policy::FILE);
        let (text, read) = match std::fs::read_to_string(&file) {
            Ok(text) if text == before.policy_text => (text, None),
            Ok(text) => {
                let read = Policy::read(&text);
                (text, Some(read))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let is_other = before.policy_text != self.without || before.policy_fault.is_some();
                let read = is_other.then(|| Policy::read(&self.without));
                (self.without.clone(), read)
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
        if is_other || !held.is_looked {
            changed = Changed::All;
        }
        let mut named = None;
        let files = match changed {
            Changed::All => {
                held.missed.clear();
                held.is_looked = false;
                // At a start the pages that the index kept have no names yet.
                // Most stand as they were, so the names are worked out while
                // the files are looked at, and what changed is followed.
                let is_named = is_other || before.pages.count() == before.files.count();
                let (files, pages) = thread::scope(|scope| {
                    let naming = (!is_named)
                        .then(|| scope.spawn(|| Pages::of(&before.files, &before.policy)));
                    let files = known.look(&self.root, &policy, Some(&mut held.watch));
                    let pages =
                        naming.map(|one| one.join().unwrap_or_else(|panic| resume_unwind(panic)));
                    (files, pages)
                });
                named = pages;
                let files = files?;
                held.is_looked = true;
                files
            }
            Changed::Only(mut paths) => {
                let missed = std::mem::take(&mut held.missed);
                paths.extend(missed.iter().map(|path| held.watch.unheard(path)));
                match paths.is_empty() {
                    true => known.clone(),
                    false => known.look_at(&self.root, &paths, &policy, &mut held.watch),
                }
            }
        };
        if !is_other
            && text == before.policy_text
            && policy_fault == before.policy_fault
            && files.is_same(&before.files)
            && before.pages.count() == files.count()
        {
            return Ok(before);
        }
        let pages = match is_other {
            true => Pages::of(&files, &policy),
            false => (named.as_ref().unwrap_or(&before.pages)).follow(&files, &policy),
        };
        held.moment = Arc::new(Moment {
            pages,
            policy_text: text,
            policy,
            policy_fault,
            files,
        });
        Ok(held.moment.clone())
    }

    /// Looks through the whole folder for what no event told of. Others get
    /// their answers meanwhile.
    pub fn look(&self) -> Result<(), Error> {
        if !self.held().watch.is_heard() {
            // Each answer does.
            return Ok(());
        }
        let now = self.now()?;
        let found = now.files.look(&self.root, &now.policy, None)?;
        let missed = now.files.differing(&found);
        self.held().missed.extend(missed);
        Ok(())
    }

    /// Runs `wake` after each change, until what it gives is dropped.
    pub fn listen(&self, wake: impl Fn() + Send + 'static) -> Option<Listener> {
        self.held().watch.listen(&self.root, wake)
    }
}

impl Moment {
    /// What is wrong with the copies in `copies` of the files at `paths`,
    /// among the other files as they are; none when those have changed in a
    /// way that the copies must be made again. Copies of what `is_to_be` need
    /// not have files yet.
    pub fn check_copies(
        &self,
        root: &Path,
        copies: &Path,
        paths: &[String],
        is_to_be: bool,
    ) -> Option<Checked> {
        let policy = std::fs::read_to_string(copies.join(policy::FILE)).unwrap_or_default();
        if paths.iter().any(|path| path == policy::FILE)
            && self.policy_fault.is_none()
            && policy != self.policy_text
        {
            return None;
        }
        let files = (self.files).copied(copies, paths, &self.policy, is_to_be)?;
        let pages = self.pages.follow(&files, &self.policy);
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

#[cfg(test)]
mod tests {
    use super::*;

    /// As in a folder of another machine (ahjo-7fjq).
    #[test]
    fn without_events_a_page_that_still_does_not_read_is_no_change() {
        let dir = tempfile::tempdir().unwrap();
        // Long ago, so that a page that reads has a stamp.
        let put = |name: &str, bytes: &[u8]| {
            let path = dir.path().join("notes").join(name);
            std::fs::write(&path, bytes).unwrap();
            let file = std::fs::File::options().write(true).open(path).unwrap();
            let long_ago = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
            file.set_modified(long_ago).unwrap();
        };
        std::fs::create_dir(dir.path().join("notes")).unwrap();
        put("keel.md", b"# Keel\n");
        put("mast.md", b"# Mast \xff\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            put("sail.md", b"# Sail\n");
            let shut = std::fs::Permissions::from_mode(0o000);
            std::fs::set_permissions(dir.path().join("notes/sail.md"), shut).unwrap();
        }
        let folder = Folder::new(dir.path(), "", Known::default());
        folder.held().watch = Watch::default();
        assert!(!folder.held().watch.is_heard());
        let first = folder.now().unwrap();
        let fault = |now: &Moment| now.pages.at("notes/mast.md").unwrap().fault.clone();
        assert!(fault(&first).is_some());
        assert!(Arc::ptr_eq(&first, &folder.now().unwrap()));

        put("mast.md", b"# Mast\n");
        let mended = folder.now().unwrap();
        assert!(!Arc::ptr_eq(&first, &mended));
        assert_eq!(fault(&mended), None);
    }

    #[test]
    fn a_change_that_no_event_told_of_is_found_by_the_next_whole_look() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str| dir.path().join("notes").join(name);
        std::fs::create_dir(dir.path().join("notes")).unwrap();
        std::fs::write(file("keel.md"), "# Keel\n").unwrap();
        std::fs::write(file("mast.md"), "# Mast\n").unwrap();
        let folder = Folder::new(dir.path(), "", Known::default());
        assert_eq!(folder.now().unwrap().pages.count(), 2);
        if !folder.held().watch.is_heard() {
            // Every answer looks through the folder here.
            return;
        }
        std::fs::write(file("keel.md"), "# Another keel\n").unwrap();
        std::fs::write(file("sail.md"), "# Sail\n").unwrap();
        std::fs::remove_file(file("mast.md")).unwrap();
        // The events are lost.
        folder.held().watch.changed(dir.path());
        let titles = || -> Vec<String> {
            let now = folder.now().unwrap();
            let mut titles: Vec<_> = now.pages.iter().map(|page| page.title.clone()).collect();
            titles.sort();
            titles
        };
        assert_eq!(titles(), ["Keel", "Mast"]);
        folder.look().unwrap();
        assert_eq!(titles(), ["Another keel", "Sail"]);
    }
}
