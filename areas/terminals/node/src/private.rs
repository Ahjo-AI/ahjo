//! Which sessions are in a private workspace. A report the user files does
//! not ask (ADR 0008). `[terminals] private_workspaces` names the list, and
//! [`ahjo_node_kit::private`] reads it and says which folders it holds; a
//! session whose folder is not known yet is private while any root is
//! named. This keeps the last reading, to tell when it changed.

use std::path::Path;
use std::sync::Mutex;

use ahjo_node_kit::private::{PrivateList, PrivateRoots, Standing};

pub struct PrivateWorkspaces {
    list: PrivateList,
    last: Mutex<Last>,
}

#[derive(Default)]
struct Last {
    /// The roots as last answered by.
    roots: Option<PrivateRoots>,
    /// They have changed since [`PrivateWorkspaces::has_changed`] was asked.
    is_changed: bool,
}

impl PrivateWorkspaces {
    pub fn new(list: PrivateList) -> Self {
        Self {
            list,
            last: Mutex::default(),
        }
    }

    /// The roots as the list names them now: one reading for all that is
    /// asked about one session.
    pub fn now(&self) -> PrivateRoots {
        let roots = self.list.read();
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if last.roots.as_ref() != Some(&roots) {
            if let Some(why) = roots.unread() {
                eprintln!("ahjo: every session counts as private: {why}");
            }
            last.is_changed |= last.roots.replace(roots.clone()).is_some();
        }
        roots
    }

    /// Whether the list has changed since this was last asked, so what was
    /// said of sessions by it may no longer hold.
    pub fn has_changed(&self) -> bool {
        self.now();
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut last.is_changed)
    }
}

/// Whether a session in `folder` (`None` while not known) is to be treated
/// as private.
pub fn holds(roots: &PrivateRoots, folder: Option<&str>) -> bool {
    roots.standing(folder.map(Path::new)) != Standing::NotPrivate
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn list(dir: &Path, json: &str) -> PrivateWorkspaces {
        let file = dir.join("private-workspaces.json");
        std::fs::write(&file, json).unwrap();
        at(file, Some("/home/u".into()))
    }

    fn at(list: PathBuf, home: Option<PathBuf>) -> PrivateWorkspaces {
        PrivateWorkspaces::new(PrivateList {
            list: Some(list),
            home,
        })
    }

    #[test]
    fn a_folder_at_or_below_a_root_is_private_and_a_neighbour_is_not() {
        let dir = ahjo_testkit::fresh_dir("ahjo-private-roots");
        let private = list(
            &dir,
            r#"{"about":"x","roots":[{"path":"~/tavern","optIn":"t"},{"path":"/retreat","why":"y"}]}"#,
        );
        assert!(holds(&private.now(), Some("/retreat")));
        assert!(holds(&private.now(), Some("/retreat/notes/deep")));
        assert!(holds(&private.now(), Some("/home/u/tavern/x")));
        assert!(!holds(&private.now(), Some("/retreatment")));
        assert!(!holds(&private.now(), Some("/srv/ahjo")));
        assert!(!holds(&private.now(), Some("/home/u")));
        // Not known yet: private while any root is named.
        assert!(holds(&private.now(), None));
    }

    #[test]
    fn a_missing_or_broken_list_hides_every_session() {
        let dir = ahjo_testkit::fresh_dir("ahjo-private-missing");
        let missing = at(dir.join("none.json"), None);
        assert!(holds(&missing.now(), Some("/srv/ahjo")));
        assert!(holds(&missing.now(), None));
        let broken = list(&dir, "{\"roots\": [");
        assert!(holds(&broken.now(), Some("/srv/ahjo")));
    }

    #[test]
    fn a_root_in_a_home_with_no_home_known_hides_every_session() {
        let dir = ahjo_testkit::fresh_dir("ahjo-private-no-home");
        let file = dir.join("private-workspaces.json");
        std::fs::write(&file, r#"{"roots":[{"path":"~/tavern"}]}"#).unwrap();
        let private = at(file, None);
        assert!(holds(&private.now(), Some("/srv/ahjo")));
    }

    #[test]
    fn the_list_is_read_again_when_it_changes() {
        let dir = ahjo_testkit::fresh_dir("ahjo-private-changes");
        let private = list(&dir, r#"{"roots":[]}"#);
        assert!(!holds(&private.now(), Some("/retreat")));
        assert!(!holds(&private.now(), None));
        assert!(!private.has_changed(), "the first reading is no change");
        let file = dir.join("private-workspaces.json");
        std::fs::write(&file, r#"{"roots":[{"path":"/retreat"}]}"#).unwrap();
        assert!(holds(&private.now(), Some("/retreat")));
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
        assert!(!holds(&private.now(), Some("/srv/ahjo")));
        let allow = |mode| {
            let file = dir.join("private-workspaces.json");
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        allow(0o000);
        assert!(holds(&private.now(), Some("/srv/ahjo")));
        assert!(private.has_changed());
        allow(0o600);
        assert!(!holds(&private.now(), Some("/srv/ahjo")));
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
        assert!(holds(&private.now(), Some(&resolved.display().to_string())));
    }
}
