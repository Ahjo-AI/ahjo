//! The folders the software reading never lists, probes or names: the
//! user's private ones, `/retreat` and `~/tavern`. A `PATH` entry in one
//! is dropped before anything runs, a link into one is never followed,
//! and a program's words that name one say `[private]` in its place.

use std::{
    collections::VecDeque,
    ffi::OsString,
    path::{Component, Path, PathBuf},
};

/// What the reading stays out of.
#[derive(Clone, Debug)]
pub(crate) struct Private {
    roots: Vec<PathBuf>,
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
    /// This user's: `/retreat`, and `tavern` in their home.
    pub(crate) fn of_this_user() -> Private {
        let mut roots = vec![PathBuf::from("/retreat")];
        if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
            roots.push(PathBuf::from(home).join("tavern"));
        }
        Private { roots }
    }

    /// Whether `path`, as written, is in a private folder.
    pub(crate) fn holds(&self, path: &Path) -> bool {
        self.roots.iter().any(|root| path.starts_with(root))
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

    /// `text` with every path in a private folder replaced by `[private]`.
    pub(crate) fn scrub(&self, text: &str) -> String {
        let mut text = text.to_owned();
        for root in self.roots.iter().filter_map(|r| r.to_str()) {
            while let Some(at) = text.find(root) {
                let end = text[at..]
                    .find(|c: char| c.is_whitespace() || "'\"`:,;()[]<>".contains(c))
                    .map_or(text.len(), |len| at + len);
                text.replace_range(at..end, SAID);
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
