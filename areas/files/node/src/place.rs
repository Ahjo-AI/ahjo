//! Whether a path lies in a folder that is withheld, whatever the path
//! calls it. A Windows drive, on Windows or as WSL mounts it, opens
//! `Media`, `MEDIA` and a short name such as `MEDIA~1` alike, and
//! canonicalising keeps the spelling it was given, so names alone cannot
//! say (ahjo-sr6w). What is there is told by the file system's own identity
//! of it, which holds for a second mount or hard link of the same thing too.
//! What is not there yet has no identity: it is told by its name under the
//! nearest folder that is there, in any letter case.

use std::cell::OnceCell;
use std::path::{Path, PathBuf};

use super::identity::{Identity, led_to};

type Tell = fn(&Path) -> Option<Identity>;

/// A path, and once it is asked of, each folder it stands in.
pub struct Place<'a> {
    path: &'a Path,
    tell: Tell,
    /// The path itself and the folders above it that are there, each with
    /// the names from it down to the path.
    above: OnceCell<Vec<(Identity, Vec<String>)>>,
}

impl<'a> Place<'a> {
    pub fn new(path: &'a Path) -> Place<'a> {
        Place::told_by(path, |path| led_to(path).ok())
    }

    fn told_by(path: &'a Path, tell: Tell) -> Place<'a> {
        Place {
            path,
            tell,
            above: OnceCell::new(),
        }
    }

    /// Whether the path is `folder` (a file or a folder, there or not) or
    /// lies under it.
    pub fn is_in(&self, folder: &Path) -> bool {
        if self.path.starts_with(folder) {
            return true;
        }
        let Some((standing, missing)) =
            (folder.ancestors()).find_map(|at| Some(((self.tell)(at)?, names(folder, at))))
        else {
            return false;
        };
        let above = self.above.get_or_init(|| {
            (self.path.ancestors())
                .filter_map(|at| Some(((self.tell)(at)?, names(self.path, at))))
                .collect()
        });
        (above.iter()).any(|(at, below)| *at == standing && below.starts_with(&missing))
    }
}

/// The names from `above` down to `path`, so written that two a file system
/// may take for one are equal: Windows also drops dots and spaces at a
/// name's end, and what follows a colon names a stream of the same file.
fn names(path: &Path, above: &Path) -> Vec<String> {
    let below: PathBuf = path.strip_prefix(above).unwrap_or(path).into();
    (below.iter())
        .map(|name| {
            let name = name.to_string_lossy();
            let file = name.split(':').next().unwrap_or_default();
            file.trim_end_matches(['.', ' ']).to_uppercase()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::Scratch;

    /// The identity a drive that takes any letter case gives, for folders
    /// whose own names are in small letters.
    fn any_case(path: &Path) -> Option<Identity> {
        let text = path.to_str()?;
        // The scratch folder's own path is as the test's machine has it.
        let at = text.find("drive").unwrap_or(text.len());
        let (above, below) = text.split_at(at);
        led_to(&PathBuf::from(format!("{above}{}", below.to_lowercase()))).ok()
    }

    #[test]
    fn a_folder_is_the_same_in_every_letter_case_its_drive_takes() {
        let scratch = Scratch::new();
        let kept = scratch.dir("drive/desk/media");
        let drive = scratch.path().join("drive");
        std::fs::write(kept.join("a.png"), "x").unwrap();
        std::fs::create_dir(drive.join("desk/media-open")).unwrap();
        let is_in = |path: &Path, folder: &Path| Place::told_by(path, any_case).is_in(folder);
        for path in [
            "desk/media",
            "Desk/MEDIA",
            "DESK/media/A.png",
            "Desk/Media/not/there.png",
        ] {
            assert!(is_in(&drive.join(path), &kept), "{path}");
        }
        for path in ["desk", "Desk/Media-Open", "desk/not-there", "Desk/med"] {
            assert!(!is_in(&drive.join(path), &kept), "{path}");
        }
        // The other way round, as a move of a folder above it asks.
        assert!(is_in(&kept, &drive.join("DESK")));
        assert!(!is_in(&kept, &drive.join("DESK/media-open")));
    }

    /// On the test machine's own file system, whichever it is.
    #[test]
    fn what_is_not_there_yet_is_known_by_its_name_in_any_letter_case() {
        let scratch = Scratch::new();
        let root = scratch.dir("root");
        let later = root.join("later/media");
        let is_in = |path: &str| Place::new(&root.join(path)).is_in(&later);
        for path in [
            "Later/MEDIA",
            "LATER/media/a.png",
            "later/media./a.png",
            "later/media::$DATA",
        ] {
            assert!(is_in(path), "{path}");
        }
        for path in ["later", "LATER/other", "later/media-open", "media"] {
            assert!(!is_in(path), "{path}");
        }
    }
}
