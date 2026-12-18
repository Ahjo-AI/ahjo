//! The folders the software reading never lists, probes or names: the
//! roots of the shared list of private workspaces (`[host]
//! private_workspaces`), as the processes read it. A `PATH` entry in one
//! is dropped before anything runs, a link into one is never followed,
//! and a program's words that name one say `[private]` in its place.
//!
//! A list that is missing or does not read fails closed: every path is
//! taken as private, so nothing is probed and every path in a program's
//! words or the boot check's is said as `[private]`.
//!
//! In words, a root is found as written, as its real path when it is a
//! link, and, under the home, as `~/…` and `~user/…`. A path elsewhere
//! that links into a root is named as written: words are never resolved
//! on disk.

use std::{
    collections::VecDeque,
    ffi::OsString,
    path::{Component, Path, PathBuf},
};

/// What the reading stays out of.
#[derive(Clone, Debug)]
pub(crate) struct Private {
    roots: Vec<PathBuf>,
    /// Each root as words may write it: as it is, and `~/…` and `~user/…`
    /// for one under the home.
    written: Vec<String>,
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
/// What ends a path in words: a quote or the line's end. A space does
/// not, as a folder's name may hold one.
const QUOTES: &str = "'\"`";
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
                Private::of(roots, home)
            }
            // Only whether the list is there: what it holds, or a root it
            // names that does not read, is not repeated.
            Err(_) => Private {
                roots: vec![],
                written: vec![],
                unread: Some(match list.exists() {
                    true => format!("{} does not read as a list of roots", list.display()),
                    false => format!("{} is missing", list.display()),
                }),
            },
        }
    }

    /// No root: words left as they are, for a caller that hides what
    /// needs hiding itself.
    pub(crate) fn none() -> Private {
        Private::of(vec![], None)
    }

    /// Just `roots`, for a test.
    #[cfg(test)]
    pub(crate) fn of_roots(roots: Vec<PathBuf>) -> Private {
        Private::of(roots, None)
    }

    /// `roots`, each also as words write it under `home`.
    fn of(roots: Vec<PathBuf>, home: Option<&Path>) -> Private {
        let mut written = vec![];
        let user = home.and_then(Path::file_name).and_then(|u| u.to_str());
        for root in &roots {
            let Some(text) = root.to_str() else { continue };
            written.push(text.to_owned());
            let Some(rest) = home
                .and_then(|h| root.strip_prefix(h).ok())
                .and_then(Path::to_str)
            else {
                continue;
            };
            written.push(format!("~/{rest}"));
            if let Some(user) = user {
                written.push(format!("~{user}/{rest}"));
            }
        }
        Private {
            roots,
            written,
            unread: None,
        }
    }

    /// Why the list did not read, when it did not: its path, never what
    /// it holds.
    pub(crate) fn unread(&self) -> Option<&str> {
        self.unread.as_deref()
    }

    /// The roots, to tell a reading taken under other ones; none while
    /// the list is unread.
    pub(crate) fn roots(&self) -> Option<&[PathBuf]> {
        self.unread.is_none().then_some(self.roots.as_slice())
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

    /// `text` with every path in a private folder replaced by `[private]`,
    /// from where the root starts to the next quote or the line's end (a
    /// quoted path to its closing quote). While the list is unread every
    /// path is private: from the start of each word holding a `/` (so a
    /// relative path's first folder and `~user` go too).
    pub(crate) fn scrub(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(start) = self.next_path(rest) {
            let opener = rest[..start]
                .chars()
                .next_back()
                .filter(|c| QUOTES.contains(*c));
            let end = rest[start..]
                .find(|c: char| c == '\n' || opener.map_or(QUOTES.contains(c), |q| c == q))
                .map_or(rest.len(), |len| start + len);
            out.push_str(&rest[..start]);
            out.push_str(SAID);
            rest = &rest[end..];
        }
        out.push_str(rest);
        out
    }

    /// Where the first private path in `text` starts.
    fn next_path(&self, text: &str) -> Option<usize> {
        if self.unread.is_some() {
            let slash = text.find('/')?;
            let word = text[..slash]
                .char_indices()
                .rev()
                .find(|(_, c)| c.is_whitespace() || QUOTES.contains(*c))
                .map_or(0, |(at, c)| at + c.len_utf8());
            return Some(word);
        }
        self.written
            .iter()
            .filter_map(|w| text.find(w.as_str()))
            .min()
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
        Private::of(
            vec![dir.join("tavern"), PathBuf::from("/retreat")],
            Some(dir),
        )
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

    /// A private path goes whole: to its closing quote when quoted, else
    /// to the next quote or the line's end, as a folder's name may hold a
    /// space; written from the home, too.
    #[test]
    fn private_paths_are_scrubbed_from_what_programs_say() {
        let private = private_in(Path::new("/home/u"));
        assert_eq!(
            private
                .scrub("cannot open '/retreat/My Plans/x': denied\nand /home/u/tavern/a b c\nok"),
            "cannot open '[private]': denied\nand [private]\nok"
        );
        assert_eq!(
            private.scrub("in ~/tavern/notes and \"~u/tavern/x y\" here"),
            "in [private]\"[private]\" here"
        );
        assert_eq!(
            private.scrub("nothing here, /srv/x"),
            "nothing here, /srv/x"
        );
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
        let said = format!("'{}/planted/key' and /usr/bin/x", dir.display());
        assert_eq!(private.scrub(&said), "'[private]' and /usr/bin/x");
    }

    /// A list that does not read hides every path and probes nothing.
    #[test]
    fn an_unread_list_makes_every_path_private() {
        let dir = ahjo_testkit::fresh_dir("software-private-unread");
        let private = Private::read(&dir.join("missing.json"), Some(&dir));
        assert!(
            private
                .unread()
                .is_some_and(|why| why.ends_with("missing.json is missing"))
        );
        assert!(private.holds(Path::new("/usr/bin")));
        assert_eq!(private.real(Path::new("/usr/bin")), Err(Unreal::Private));
        assert_eq!(
            private.scrub("file wsl.conf: differs from wsl/wsl.conf\n~u/x and 'a/b' ok"),
            "file wsl.conf: differs from [private]\n[private]'[private]' ok"
        );
    }
}

#[cfg(test)]
mod why_tests {
    use super::*;

    /// A list that is there and does not read is not quoted.
    #[test]
    fn a_broken_list_is_not_quoted() {
        let dir = ahjo_testkit::fresh_dir("software-private-broken");
        let list = dir.join("list.json");
        std::fs::write(&list, r#"{"roots": [{"path": "~/secret-name"}]}"#).unwrap();
        let private = Private::read(&list, None);
        let why = private.unread().expect("no home for ~");
        assert!(!why.contains("secret-name"), "{why}");
        assert!(
            why.ends_with("list.json does not read as a list of roots"),
            "{why}"
        );
    }
}
