//! An area that could not open what the node stored for it is closed: left
//! out, and named with why wherever it is asked for, while the rest of the
//! node starts. Only what an area fails with as [`Unopened`] closes it. Any
//! other failure, such as a bad setting or data another node holds, ends the
//! start: the node would not be the one the user set up. An area is closed at
//! once, or after a few more tries when its failure is one that passes
//! ([`Unopened::passing`]).

use std::path::Path;

use ahjo_core::{ClosedArea, Error};

use crate::Listing;

/// What an area's build or finish fails with when what is stored for it does
/// not open. An area that provides others an interface does not fail with it:
/// they would find the interface missing, and the start would end.
#[derive(Debug)]
pub struct Unopened {
    why: String,
    passes: bool,
}

impl Unopened {
    /// `what` names what the node now lacks (`relays and runs`), and `why`
    /// says which file or folder does not open and why. A chat may read
    /// both, so neither quotes a stored file. The node's own folder is taken
    /// out of them.
    pub fn new(what: &str, why: impl std::fmt::Display) -> Self {
        Self {
            why: format!("The node's {what} could not be read: {why}"),
            passes: false,
        }
    }

    /// Whether the failure is of a kind that passes by itself, such as too
    /// many open files: the start then builds the area again, from its first
    /// step, before it closes it.
    pub fn passing(self, passes: bool) -> Self {
        Self { passes, ..self }
    }
}

impl std::fmt::Display for Unopened {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}

impl std::error::Error for Unopened {}

/// An area this node closed as it started.
#[derive(Clone)]
pub(crate) struct Closed {
    pub area: &'static str,
    pub said: ClosedArea,
    commands: &'static [&'static str],
}

impl Closed {
    /// The area `listed` as closed by `error`, if that is what `error` does
    /// on the node whose folder is `dir`.
    pub fn by(error: &anyhow::Error, listed: &Listing, dir: &Path) -> Option<Self> {
        let Unopened { why, passes } = error.downcast_ref()?;
        Some(Self {
            area: listed.name,
            said: ClosedArea {
                area: listed.name.into(),
                passes: *passes,
                why: without_folder(why, dir),
            },
            commands: listed.commands,
        })
    }
}

/// `why` without where the node's folder `dir` is, as it is named and, when a
/// link leads there, as it is. The longer goes first: it may hold the other.
fn without_folder(why: &str, dir: &Path) -> String {
    let real = dir.canonicalize().ok();
    let mut names: Vec<String> = (real.iter().map(|real| real.as_path()).chain([dir]))
        .map(|dir| dir.display().to_string())
        .collect();
    names.sort_by_key(|name| std::cmp::Reverse(name.len()));
    (names.iter()).fold(why.to_owned(), |why, name| {
        why.replace(name, "the node's folder")
    })
}

/// The areas closed, as the hello and `/api/health` say them.
pub(crate) fn said(closed: &[Closed]) -> Vec<ClosedArea> {
    closed.iter().map(|closed| closed.said.clone()).collect()
}

/// What a call of `command` is refused with when its area is among `closed`.
/// Never `area_off`, which callers read as nothing being there.
pub(crate) fn refusal(closed: &[Closed], command: &str) -> Option<Error> {
    let area = closed
        .iter()
        .find(|area| area.commands.contains(&command))?;
    Some(Error::new("area_closed", area.said.to_string()))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A chat may read the reason, whichever way the folder is reached.
    #[test]
    fn a_reason_says_neither_name_of_the_nodes_folder() {
        let dir = std::env::temp_dir().join(format!("ahjo-closed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("real")).unwrap();
        let link = dir.join("link");
        std::os::unix::fs::symlink(dir.join("real"), &link).unwrap();
        let real = link.canonicalize().unwrap();
        let why = format!("{}/a and {}/b", link.display(), real.display());
        assert_eq!(
            without_folder(&why, &link),
            "the node's folder/a and the node's folder/b"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
