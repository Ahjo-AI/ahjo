//! Private workspaces: the one reader of the list that names them, and the
//! one rule for whether a folder is in one. An area names the list in its
//! own config section (`private_workspaces`), such as the one Context
//! Citadel's transcript readers share:
//!
//! ```json
//! {"roots": [{"path": "~/tavern"}, {"path": "/retreat"}]}
//! ```
//!
//! A leading `~/` is the node's own user's home. A folder is private when it
//! is a root or below one, compared name by name, and never looked at on
//! disk. A root that is a link stands for the folder it leads to as well,
//! since a folder read from the machine has its links resolved.
//!
//! With no list named nothing is private. A list named that is missing or
//! does not read, or that names a root no folder could be under (`tavern`,
//! `~`, or `~/` with no home known), tells nothing apart, so every folder
//! counts as private until it reads again (ahjo-vrj8).
//!
//! Nothing is kept between readings: a list that may no longer be read, or
//! a root's link that now leads elsewhere, holds from the next one.

use std::path::{Path, PathBuf};

use serde::Deserialize;

#[derive(Deserialize)]
struct List {
    roots: Vec<Root>,
}

#[derive(Deserialize)]
struct Root {
    path: String,
}

/// Where the list of private workspaces is, none when not named, and the
/// home a `~/` in it is read under.
#[derive(Clone, Debug, Default)]
pub struct PrivateList {
    pub list: Option<PathBuf>,
    pub home: Option<PathBuf>,
}

impl PrivateList {
    /// What the list says now. Only it and the roots themselves are looked
    /// at, never anything under one.
    pub fn read(&self) -> PrivateRoots {
        PrivateRoots(self.roots().map(with_real))
    }

    fn roots(&self) -> Result<Vec<PathBuf>, String> {
        let Some(list) = &self.list else {
            return Ok(vec![]);
        };
        let text = std::fs::read_to_string(list).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => format!("{} is missing", list.display()),
            _ => format!("{}: {e}", list.display()),
        })?;
        // serde's words may quote what it read, a root among it: only where.
        let parsed: List = serde_json::from_str(&text).map_err(|e| {
            format!(
                "{} is no list of private workspaces (line {}, column {})",
                list.display(),
                e.line(),
                e.column()
            )
        })?;
        (parsed.roots.into_iter().enumerate())
            .map(|(at, root)| match root.path.strip_prefix("~/") {
                Some(rest) => (self.home.as_ref())
                    .map(|home| home.join(rest.trim_start_matches('/')))
                    .ok_or_else(|| format!("{} names ~ and no home is known", list.display())),
                None => Some(PathBuf::from(root.path))
                    .filter(|root| root.has_root())
                    .ok_or_else(|| {
                        format!(
                            "{}: root {} is no whole path (/... or ~/...)",
                            list.display(),
                            at + 1
                        )
                    }),
            })
            .collect()
    }
}

/// `roots` and, before each that is a link, its real path.
fn with_real(roots: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut both = Vec::with_capacity(roots.len() * 2);
    for root in roots {
        if let Ok(real) = std::fs::canonicalize(&root)
            && real != root
        {
            both.push(real);
        }
        both.push(root);
    }
    both
}

/// Whether a folder is in a private workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    Private,
    NotPrivate,
    /// The list does not read, or the folder is not known while the list
    /// names any root. It is to be treated as private.
    NotKnown,
}

/// One reading of the list: the roots, each also as its real path, or why
/// they are not known. The reason names the list's file, never a root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrivateRoots(Result<Vec<PathBuf>, String>);

/// Not read, so everything is private.
impl Default for PrivateRoots {
    fn default() -> PrivateRoots {
        PrivateRoots(Err("no list of private workspaces was given".into()))
    }
}

impl PrivateRoots {
    /// Just `roots`, as a list that names them reads.
    pub fn named(roots: Vec<PathBuf>) -> PrivateRoots {
        PrivateRoots(Ok(with_real(roots)))
    }

    /// The roots, or why they are not known.
    pub fn known(&self) -> Result<&[PathBuf], &str> {
        self.0.as_deref().map_err(String::as_str)
    }

    /// Why the roots are not known, when they are not.
    pub fn unread(&self) -> Option<&str> {
        self.known().err()
    }

    /// Whether nothing is private: no list is named, or it names no root.
    pub fn is_empty(&self) -> bool {
        self.known().is_ok_and(<[PathBuf]>::is_empty)
    }

    /// Where `folder` stands (`None` while it is not known).
    pub fn standing(&self, folder: Option<&Path>) -> Standing {
        match (self.known(), folder) {
            (Err(_), _) => Standing::NotKnown,
            (Ok([]), None) => Standing::NotPrivate,
            (Ok(_), None) => Standing::NotKnown,
            (Ok(roots), Some(folder)) => match roots.iter().any(|root| folder.starts_with(root)) {
                true => Standing::Private,
                false => Standing::NotPrivate,
            },
        }
    }

    /// Whether `folder` is to be treated as private: it is, or that is not
    /// known.
    pub fn holds(&self, folder: &Path) -> bool {
        self.standing(Some(folder)) != Standing::NotPrivate
    }

    /// Whether `name`, a unit's or a session's, has the folder name of a root
    /// as one of its words, or may, while the roots are not known.
    pub fn in_name(&self, name: &str) -> bool {
        let words: Vec<&str> = name.split(['@', '-', '_', '.']).collect();
        self.known().map_or(true, |roots| {
            (roots.iter())
                .filter_map(|root| root.file_name()?.to_str())
                .any(|folder| words.contains(&folder))
        })
    }

    /// Whether `folder` is, or may be, above a private root. It is not
    /// private itself, but may be all that was found of something inside.
    pub fn may_be_below(&self, folder: &Path) -> bool {
        (self.known()).map_or(true, |roots| roots.iter().any(|r| r.starts_with(folder)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(label: &str) -> tempfile::TempDir {
        tempfile::Builder::new().prefix(label).tempdir().unwrap()
    }

    fn list(dir: &Path, json: &str) -> PrivateList {
        let list = dir.join("private-workspaces.json");
        std::fs::write(&list, json).unwrap();
        PrivateList {
            list: Some(list),
            home: Some("/home/u".into()),
        }
    }

    #[test]
    fn a_folder_at_or_below_a_root_is_private_and_a_neighbour_is_not() {
        let dir = dir("roots");
        let json = r#"{"about":"x","roots":[{"path":"~/tavern","optIn":"t"},{"path":"/retreat"}]}"#;
        let roots = list(dir.path(), json).read();
        for folder in ["/retreat", "/retreat/notes/deep", "/home/u/tavern/x"] {
            let standing = roots.standing(Some(Path::new(folder)));
            assert_eq!(standing, Standing::Private, "{folder}");
        }
        for folder in ["/retreatment", "/srv/ahjo", "/home/u", "/"] {
            let standing = roots.standing(Some(Path::new(folder)));
            assert_eq!(standing, Standing::NotPrivate, "{folder}");
        }
        assert_eq!(roots.standing(None), Standing::NotKnown);
        let doubled = list(dir.path(), r#"{"roots":[{"path":"~//tavern"}]}"#).read();
        assert!(doubled.holds(Path::new("/home/u/tavern/x")));
        // Above a root, by whole names.
        for (folder, above) in [
            ("/home/u", true),
            ("/", true),
            ("/retreat", true),
            ("/home/u/tav", false),
            ("/srv", false),
        ] {
            assert_eq!(roots.may_be_below(Path::new(folder)), above, "{folder}");
        }
    }

    #[test]
    fn a_name_with_a_roots_folder_as_a_word_is_told() {
        let roots = PrivateRoots::named(vec!["/home/u/tavern".into(), "/".into()]);
        for name in ["tavern", "tavern-books", "desk@tavern", "a_tavern.b"] {
            assert!(roots.in_name(name), "{name}");
        }
        for name in ["taverns", "Lead", "home", ""] {
            assert!(!roots.in_name(name), "{name}");
        }
        assert!(PrivateRoots::default().in_name("lead"));
    }

    #[test]
    fn no_list_or_no_root_makes_nothing_private() {
        let dir = dir("none");
        for list in [PrivateList::default(), list(dir.path(), r#"{"roots": []}"#)] {
            let roots = list.read();
            assert!(roots.is_empty());
            assert_eq!(roots.standing(None), Standing::NotPrivate);
            assert!(!roots.holds(Path::new("/retreat")));
            assert!(!roots.may_be_below(Path::new("/")));
        }
    }

    /// Everything is private, and why names no root.
    #[test]
    fn a_list_that_does_not_read_makes_everything_private() {
        let dir = dir("unread");
        let missing = PrivateList {
            list: Some(dir.path().join("none.json")),
            home: None,
        };
        let homeless = PrivateList {
            home: None,
            ..list(dir.path(), r#"{"roots": [{"path": "~/tavern"}]}"#)
        };
        let homeless = homeless.read();
        let mut read = vec![missing.read(), homeless, PrivateRoots::default()];
        for json in [
            r#"{"roots": [{"path": "/retreat"}"#,
            r#"{"roots": [{"path": ["/retreat"]}]}"#,
            r#"{"roots": [{"path": 7, "x": "/retreat"}]}"#,
            r#"["/retreat"]"#,
            "",
            // Roots no folder is under, also beside one that is whole.
            r#"{"roots": [{"path": "retreat"}]}"#,
            r#"{"roots": [{"path": "/srv/open"}, {"path": "./tavern"}]}"#,
            r#"{"roots": [{"path": "~"}]}"#,
            r#"{"roots": [{"path": "~u/tavern"}]}"#,
            r#"{"roots": [{"path": ""}]}"#,
        ] {
            read.push(list(dir.path(), json).read());
        }
        // A folder in the list's place.
        read.push(
            PrivateList {
                list: Some(dir.path().into()),
                home: None,
            }
            .read(),
        );
        for roots in read {
            let why = roots.unread().expect("it does not read");
            assert!(!why.contains("retreat") && !why.contains("tavern"), "{why}");
            assert!(!roots.is_empty());
            for folder in [None, Some(Path::new("/srv/ahjo"))] {
                assert_eq!(roots.standing(folder), Standing::NotKnown);
            }
            assert!(roots.holds(Path::new("/srv/ahjo")));
            assert!(roots.may_be_below(Path::new("/srv/ahjo")));
        }
    }

    #[test]
    fn a_list_changed_while_running_holds_from_the_next_reading() {
        let dir = dir("changed");
        let list = list(dir.path(), r#"{"roots": []}"#);
        let file = list.list.clone().unwrap();
        let retreat = Path::new("/retreat");
        assert!(!list.read().holds(retreat));
        // As a rewrite within the clock's tick leaves it: the same time.
        let written = std::fs::metadata(&file).unwrap().modified().unwrap();
        std::fs::write(&file, r#"{"roots": [{"path": "/retreat"}]}"#).unwrap();
        let file_now = std::fs::File::options().write(true).open(&file).unwrap();
        file_now.set_modified(written).unwrap();
        assert!(list.read().holds(retreat));
        std::fs::remove_file(&file).unwrap();
        assert!(list.read().holds(Path::new("/srv/ahjo")));
    }

    #[cfg(unix)]
    #[test]
    fn a_list_that_may_no_longer_be_read_makes_everything_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = dir("revoked");
        let list = list(dir.path(), r#"{"roots": []}"#);
        let allow = |mode| {
            let mode = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(list.list.as_ref().unwrap(), mode).unwrap();
        };
        let open = Path::new("/srv/ahjo");
        assert!(!list.read().holds(open));
        allow(0o000);
        // Root reads it all the same.
        if std::fs::read(list.list.as_ref().unwrap()).is_err() {
            assert!(list.read().holds(open));
        }
        allow(0o600);
        assert!(!list.read().holds(open));
    }

    #[cfg(unix)]
    #[test]
    fn a_root_that_is_a_link_holds_the_folder_it_leads_to_now() {
        let dir = dir("links");
        let at = dir.path().canonicalize().unwrap();
        for folder in ["first", "second"] {
            std::fs::create_dir(at.join(folder)).unwrap();
        }
        let link = at.join("link");
        let json = format!(r#"{{"roots": [{{"path": {link:?}}}]}}"#);
        let list = list(&at, &json);
        let private = |folder: &str| list.read().holds(&at.join(folder).join("x"));
        // Not there yet: known by its own name alone.
        assert!(private("link") && !private("first"));
        std::os::unix::fs::symlink(at.join("first"), &link).unwrap();
        assert!(private("link") && private("first") && !private("second"));
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(at.join("second"), &link).unwrap();
        assert!(private("link") && private("second") && !private("first"));
    }
}
