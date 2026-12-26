//! An area that could not open what the node stored for it is closed: left
//! out, and named with why wherever it is asked for, while the rest of the
//! node starts. Only what an area fails with as [`Unopened`] closes it. Any
//! other failure, such as a bad setting or data another node holds, ends the
//! start: the node would not be the one the user set up.

use std::path::Path;

use ahjo_core::Error;
use serde::Serialize;

use crate::Listing;

/// What an area's build or finish fails with when what is stored for it does
/// not open. An area that provides others an interface does not fail with it:
/// they would find the interface missing, and the start would end.
#[derive(Debug)]
pub struct Unopened(String);

impl Unopened {
    /// `what` names the data (`the saved agents`), and `error` says why it
    /// does not open. A chat may read both, so neither quotes a stored file.
    /// The node's own folder is taken out of them.
    pub fn new(what: &str, error: impl std::fmt::Display) -> Self {
        Self(format!("{what} could not be opened: {error}"))
    }
}

impl std::fmt::Display for Unopened {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unopened {}

/// An area this node closed as it started.
#[derive(Clone, Serialize)]
pub(crate) struct Closed {
    pub area: &'static str,
    pub why: String,
    #[serde(skip)]
    commands: &'static [&'static str],
}

impl Closed {
    /// The area `listed` as closed by `error`, if that is what `error` does
    /// on the node whose folder is `dir`.
    pub fn by(error: &anyhow::Error, listed: &Listing, dir: &Path) -> Option<Self> {
        let Unopened(why) = error.downcast_ref()?;
        let folder = dir.display().to_string();
        Some(Self {
            area: listed.name,
            why: why.replace(&folder, "the node's folder"),
            commands: listed.commands,
        })
    }
}

impl std::fmt::Display for Closed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { area, why, .. } = self;
        write!(
            f,
            "the area {area} is closed on this node: {why}. Mend that and restart the node"
        )
    }
}

/// What a call of `command` is refused with when its area is among `closed`.
/// Never `area_off`, which callers read as nothing being there.
pub(crate) fn refusal(closed: &[Closed], command: &str) -> Option<Error> {
    let area = closed
        .iter()
        .find(|area| area.commands.contains(&command))?;
    Some(Error::new("area_closed", area.to_string()))
}
