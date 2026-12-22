//! Private workspaces: folders whose sessions' screens stay out of what is
//! filed from them, such as a report (ahjo-dgkg). The node reads the list
//! `[terminals] private_workspaces` names, such as the one Context
//! Citadel's transcript readers share, not a copy of it, and reads it
//! again whenever it changes:
//!
//! ```json
//! {"roots": [{"path": "~/tavern"}, {"path": "/retreat"}]}
//! ```
//!
//! A leading `~/` is the node's own user's home; with none known, every
//! session is private. A session is private when
//! its folder is a root or below one, and when its folder is not known yet
//! while any root is named. With no list named no session is private; a
//! list named that is missing or does not read makes every session
//! private until it reads again, so a broken list hides screens rather
//! than shows them.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use serde::Deserialize;

#[derive(Deserialize)]
struct List {
    roots: Vec<Root>,
}

#[derive(Deserialize)]
struct Root {
    path: String,
}

#[derive(Clone, Debug, PartialEq)]
enum Roots {
    Named(Vec<PathBuf>),
    Unreadable,
}

pub struct PrivateWorkspaces {
    list: PathBuf,
    home: Option<PathBuf>,
    /// The roots as last read, by the list's modification time.
    read: Mutex<Option<(SystemTime, Roots)>>,
    /// The list does not open, and that was said.
    said_unopened: AtomicBool,
    /// The roots as last answered by, and whether they have changed since
    /// [`Self::has_changed`] was asked.
    answered: Mutex<(Option<Roots>, bool)>,
}

impl PrivateWorkspaces {
    pub fn new(list: PathBuf, home: Option<PathBuf>) -> Self {
        Self {
            list,
            home,
            read: Mutex::new(None),
            said_unopened: AtomicBool::new(false),
            answered: Mutex::default(),
        }
    }

    /// Whether a session in `folder` (`None` while not known) is in a
    /// private workspace.
    pub fn holds(&self, folder: Option<&str>) -> bool {
        match (self.roots(), folder) {
            (Roots::Unreadable, _) => true,
            (Roots::Named(roots), None) => !roots.is_empty(),
            (Roots::Named(roots), Some(folder)) => {
                roots.iter().any(|root| Path::new(folder).starts_with(root))
            }
        }
    }

    /// Whether the list has changed since this was last asked, so what was
    /// said of sessions by it may no longer hold.
    pub fn has_changed(&self) -> bool {
        self.roots();
        let mut answered = self.answered.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut answered.1)
    }

    fn roots(&self) -> Roots {
        let roots = self.read_roots();
        let mut answered = self.answered.lock().unwrap_or_else(|e| e.into_inner());
        if answered.0.as_ref() != Some(&roots) {
            let first = answered.0.replace(roots.clone()).is_none();
            answered.1 |= !first;
        }
        roots
    }

    fn read_roots(&self) -> Roots {
        // Opened each time: a list that may no longer be read keeps its
        // modification time (ahjo-q7o8).
        let file = match std::fs::File::open(&self.list) {
            Ok(file) => file,
            Err(e) => {
                if !self.said_unopened.swap(true, Ordering::Relaxed) {
                    eprintln!(
                        "ahjo: every session counts as private: {}: {e}",
                        self.list.display()
                    );
                }
                return Roots::Unreadable;
            }
        };
        self.said_unopened.store(false, Ordering::Relaxed);
        let stamp = file.metadata().and_then(|meta| meta.modified()).ok();
        let mut read = self.read.lock().unwrap_or_else(|e| e.into_inner());
        if let (Some(stamp), Some((at, roots))) = (stamp, read.as_ref())
            && *at == stamp
        {
            return roots.clone();
        }
        let roots = self.read_list(file);
        if let Some(stamp) = stamp {
            *read = Some((stamp, roots.clone()));
        }
        roots
    }

    /// Each root as written, and where it leads when that differs: tmux
    /// names a session's folder with links resolved.
    fn read_list(&self, file: std::fs::File) -> Roots {
        let list = serde_json::from_reader::<_, List>(std::io::BufReader::new(file));
        let list = match list {
            Ok(list) => list,
            Err(e) => {
                eprintln!(
                    "ahjo: every session counts as private: {}: {e}",
                    self.list.display()
                );
                return Roots::Unreadable;
            }
        };
        let mut roots = Vec::new();
        for root in list.roots {
            let path = match (root.path.strip_prefix("~/"), &self.home) {
                (Some(rest), Some(home)) => home.join(rest),
                (Some(_), None) => {
                    eprintln!(
                        "ahjo: every session counts as private: no home for {}",
                        root.path
                    );
                    return Roots::Unreadable;
                }
                (None, _) => PathBuf::from(&root.path),
            };
            if let Ok(resolved) = path.canonicalize()
                && resolved != path
            {
                roots.push(resolved);
            }
            roots.push(path);
        }
        Roots::Named(roots)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(dir: &Path, json: &str) -> PrivateWorkspaces {
        let file = dir.join("private-workspaces.json");
        std::fs::write(&file, json).unwrap();
        PrivateWorkspaces::new(file, Some(PathBuf::from("/home/u")))
    }

    #[test]
    fn a_folder_at_or_below_a_root_is_private_and_a_neighbour_is_not() {
        let dir = ahjo_testkit::fresh_dir("ahjo-private-roots");
        let private = list(
            &dir,
            r#"{"about":"x","roots":[{"path":"~/tavern","optIn":"t"},{"path":"/retreat","why":"y"}]}"#,
        );
        assert!(private.holds(Some("/retreat")));
        assert!(private.holds(Some("/retreat/notes/deep")));
        assert!(private.holds(Some("/home/u/tavern/x")));
        assert!(!private.holds(Some("/retreatment")));
        assert!(!private.holds(Some("/srv/ahjo")));
        assert!(!private.holds(Some("/home/u")));
        // Not known yet: private while any root is named.
        assert!(private.holds(None));
    }

    #[test]
    fn a_missing_or_broken_list_hides_every_session() {
        let dir = ahjo_testkit::fresh_dir("ahjo-private-missing");
        let missing = PrivateWorkspaces::new(dir.join("none.json"), None);
        assert!(missing.holds(Some("/srv/ahjo")));
        assert!(missing.holds(None));
        let broken = list(&dir, "{\"roots\": [");
        assert!(broken.holds(Some("/srv/ahjo")));
    }

    #[test]
    fn a_root_in_a_home_with_no_home_known_hides_every_session() {
        let dir = ahjo_testkit::fresh_dir("ahjo-private-no-home");
        let file = dir.join("private-workspaces.json");
        std::fs::write(&file, r#"{"roots":[{"path":"~/tavern"}]}"#).unwrap();
        let private = PrivateWorkspaces::new(file, None);
        assert!(private.holds(Some("/srv/ahjo")));
    }

    #[test]
    fn the_list_is_read_again_when_it_changes() {
        let dir = ahjo_testkit::fresh_dir("ahjo-private-changes");
        let private = list(&dir, r#"{"roots":[]}"#);
        assert!(!private.holds(Some("/retreat")));
        assert!(!private.holds(None));
        assert!(!private.has_changed(), "the first reading is no change");
        // A later write, with a later modification time.
        let file = dir.join("private-workspaces.json");
        std::fs::write(&file, r#"{"roots":[{"path":"/retreat"}]}"#).unwrap();
        let later = SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(later)
            .unwrap();
        assert!(private.holds(Some("/retreat")));
        assert!(private.has_changed());
        assert!(!private.has_changed(), "a change is told once");
        std::fs::remove_file(&file).unwrap();
        assert!(private.has_changed(), "a list gone is a change");
    }

    #[cfg(unix)]
    #[test]
    fn a_list_that_may_no_longer_be_read_hides_every_session() {
        use std::os::unix::fs::PermissionsExt;
        let dir = ahjo_testkit::fresh_dir("ahjo-private-revoked");
        let private = list(&dir, r#"{"roots":[]}"#);
        assert!(!private.holds(Some("/srv/ahjo")));
        let allow = |mode| {
            let file = dir.join("private-workspaces.json");
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        allow(0o000);
        assert!(private.holds(Some("/srv/ahjo")));
        assert!(private.has_changed());
        allow(0o600);
        assert!(!private.holds(Some("/srv/ahjo")));
    }

    #[cfg(unix)]
    #[test]
    fn a_root_reached_through_a_link_holds_the_folder_it_leads_to() {
        let dir = ahjo_testkit::fresh_dir("ahjo-private-link");
        let real = dir.join("real");
        std::fs::create_dir_all(&real).unwrap();
        std::os::unix::fs::symlink(&real, dir.join("link")).unwrap();
        let json = format!(r#"{{"roots":[{{"path":{:?}}}]}}"#, dir.join("link"));
        let private = list(&dir, &json);
        let resolved = real.canonicalize().unwrap().join("x");
        assert!(private.holds(Some(&resolved.display().to_string())));
    }
}
