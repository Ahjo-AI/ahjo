//! The folders the software reading never lists, probes or names: the
//! roots of the shared list of private workspaces (`[host]
//! private_workspaces`), as the processes read it. A `PATH` entry in one
//! is dropped before anything runs, a link into one is never followed,
//! and a program's words that name one say `[private]` in its place.
//!
//! A list that is missing or does not read fails closed: every path is
//! taken as private, so nothing is probed and every path in a program's
//! words or the boot check's is said as `[private]`.

use std::{
    collections::VecDeque,
    ffi::OsString,
    path::{Component, Path, PathBuf},
};

/// What the reading stays out of.
#[derive(Clone, Debug)]
pub(crate) struct Private {
    roots: Vec<PathBuf>,
    /// Why the list did not read: then every path is private.
    unread: Option<String>,
}

/// Why a path has no real path to give.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Unreal {
    /// It is, or leads into, a private folder.
    Private,
    /// It does not exist, or cannot be read.
    Missing,
}

/// What a private path is replaced with in a program's words.
const SAID: &str = "[private]";
/// The most links followed in one path, as Linux allows.
const LINKS: usize = 40;

impl Private {
    /// The roots `list` names, a leading `~/` under `home`, each also as
    /// its real path when it is a link; or, when the list does not read,
    /// every path. Only the list and the roots themselves are looked at.
    pub(crate) fn read(list: &Path, home: Option<&Path>) -> Private {
        match crate::host::processes::private::roots(list, home) {
            Ok(listed) => {
                let mut roots = Vec::with_capacity(listed.len() * 2);
                for root in listed {
                    if let Ok(real) = std::fs::canonicalize(&root)
                        && real != root
                    {
                        roots.push(real);
                    }
                    roots.push(root);
                }
                Private {
                    roots,
                    unread: None,
                }
            }
            Err(why) => Private {
                roots: vec![],
                unread: Some(why),
            },
        }
    }

    /// Why the list did not read, when it did not.
    pub(crate) fn unread(&self) -> Option<&str> {
        self.unread.as_deref()
    }

    /// Whether `path`, as written, is in a private folder: every path is
    /// while the list is unread.
    pub(crate) fn holds(&self, path: &Path) -> bool {
        self.unread.is_some() || self.roots.iter().any(|root| path.starts_with(root))
    }

    /// `path` with every link resolved, as `realpath` gives it, without
    /// ever looking at anything in a private folder: each step is checked
    /// before it is read.
    pub(crate) fn real(&self, path: &Path) -> Result<PathBuf, Unreal> {
        let mut todo: VecDeque<OsString> = parts(path);
        let mut real = PathBuf::from("/");
        let mut links = 0;
        while let Some(part) = todo.pop_front() {
            if part == "/" {
                real = PathBuf::from("/");
                continue;
            }
            if part == ".." {
                real.pop();
                continue;
            }
            let next = real.join(&part);
            if self.holds(&next) {
                return Err(Unreal::Private);
            }
            let kind = std::fs::symlink_metadata(&next).map_err(|_| Unreal::Missing)?;
            if !kind.file_type().is_symlink() {
                real = next;
                continue;
            }
            links += 1;
            if links > LINKS {
                return Err(Unreal::Missing);
            }
            let target = std::fs::read_link(&next).map_err(|_| Unreal::Missing)?;
            for (at, part) in parts(&target).into_iter().enumerate() {
                todo.insert(at, part);
            }
        }
        if self.holds(&real) {
            return Err(Unreal::Private);
        }
        Ok(real)
    }

    /// `text` with every path in a private folder replaced by `[private]`;
    /// while the list is unread, everything from a `/` or `~/` to the end
    /// of its word, so no path is left whole.
    pub(crate) fn scrub(&self, text: &str) -> String {
        let mut text = text.to_owned();
        let starts: Vec<String> = match self.unread {
            // `~/` first, so its `/` is not left to say `~[private]`.
            Some(_) => vec!["~/".into(), "/".into()],
            None => self
                .roots
                .iter()
                .filter_map(|r| r.to_str().map(str::to_owned))
                .collect(),
        };
        for start in &starts {
            let mut from = 0;
            while let Some(found) = text[from..].find(start.as_str()) {
                let at = from + found;
                let end = text[at..]
                    .find(|c: char| c.is_whitespace() || "'\"`:,;()[]<>".contains(c))
                    .map_or(text.len(), |len| at + len);
                text.replace_range(at..end, SAID);
                from = at + SAID.len();
            }
        }
        text
    }
}

/// A path's parts as [`Private::real`] walks them: `/` for the root, and
/// no `.`.
fn parts(path: &Path) -> VecDeque<OsString> {
    path.components()
        .filter_map(|c| match c {
            Component::RootDir | Component::Prefix(_) => Some(OsString::from("/")),
            Component::CurDir => None,
            Component::ParentDir => Some(OsString::from("..")),
            Component::Normal(name) => Some(name.to_owned()),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn private_in(dir: &Path) -> Private {
        Private {
            roots: vec![dir.join("tavern"), PathBuf::from("/retreat")],
            unread: None,
        }
    }

    #[test]
    fn a_link_into_a_private_folder_is_refused_before_it_is_followed() {
        let dir = std::env::temp_dir().join(format!("ahjo-private-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("tavern/bin")).unwrap();
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::os::unix::fs::symlink(dir.join("tavern/bin"), dir.join("hidden")).unwrap();
        std::os::unix::fs::symlink("../bin", dir.join("bin/up")).unwrap();
        let private = private_in(&dir);
        assert_eq!(private.real(&dir.join("hidden")), Err(Unreal::Private));
        assert_eq!(private.real(&dir.join("tavern/bin")), Err(Unreal::Private));
        assert_eq!(private.real(&dir.join("bin/up")), Ok(dir.join("bin")));
        assert_eq!(private.real(&dir.join("none")), Err(Unreal::Missing));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn private_paths_are_scrubbed_from_what_programs_say() {
        let private = private_in(Path::new("/home/u"));
        assert_eq!(
            private.scrub("cannot open /home/u/tavern/.secrets/key: denied, and '/retreat/x'"),
            "cannot open [private]: denied, and '[private]'"
        );
        assert_eq!(private.scrub("nothing here"), "nothing here");
    }
}

#[cfg(test)]
mod list_tests {
    use super::*;

    /// The roots are the shared list's: a planted root is private, and
    /// the old fixed ones are not unless the list names them.
    #[test]
    fn the_roots_are_the_lists() {
        let dir = ahjo_testkit::fresh_dir("software-private-list");
        let list = dir.join("private-workspaces.json");
        std::fs::write(&list, r#"{"roots": [{"path": "~/planted"}]}"#).unwrap();
        let private = Private::read(&list, Some(&dir));
        assert!(private.unread().is_none());
        assert!(private.holds(&dir.join("planted/bin")));
        assert!(
            !private.holds(Path::new("/retreat/x")),
            "only what the list names"
        );
        let said = format!("cannot read {}/planted/key, nor /usr/bin/x", dir.display());
        assert_eq!(
            private.scrub(&said),
            "cannot read [private], nor /usr/bin/x"
        );
    }

    /// A list that does not read hides every path and probes nothing.
    #[test]
    fn an_unread_list_makes_every_path_private() {
        let dir = ahjo_testkit::fresh_dir("software-private-unread");
        let private = Private::read(&dir.join("missing.json"), Some(&dir));
        assert!(private.unread().is_some_and(|why| why.contains("missing")));
        assert!(private.holds(Path::new("/usr/bin")));
        assert_eq!(private.real(Path::new("/usr/bin")), Err(Unreal::Private));
        assert_eq!(
            private.scrub("file skills (link): /home/u/a differs from ~/b"),
            "file skills (link): [private] differs from [private]"
        );
    }
}
