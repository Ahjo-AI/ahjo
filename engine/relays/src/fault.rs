//! What keeps a run from being read: the file's name, what is wrong with it
//! and what to do.

use std::io::{self, ErrorKind};
use std::path::Path;

/// What is wrong with a file of a run.
#[derive(Debug)]
pub(crate) struct Fault(String);

impl Fault {
    pub fn new(error: impl std::fmt::Display) -> Self {
        Self(ahjo_core::plain(error.to_string().trim_end()))
    }

    pub fn at(line: usize, error: impl std::fmt::Display) -> Self {
        Self::new(format!("line {line}: {error}"))
    }

    /// Where a ledger stops short of its last line's end, if it does.
    pub fn cut(ledger: &[u8]) -> Option<Self> {
        if ledger.ends_with(b"\n") {
            return None;
        }
        let lines = ledger.iter().filter(|byte| **byte == b'\n').count();
        Some(Self::at(lines + 1, "cut off before its end"))
    }

    /// What is wrong with the run's file, `ending` being its name after the
    /// run's id.
    pub fn what(&self, run: &str, ending: &str) -> String {
        format!("{run}.{ending}: {self}")
    }

    /// [`Self::what`] and what to do about it. `restart`: the node looks at
    /// the file again only when it starts.
    pub fn said(&self, run: &str, ending: &str, restart: bool) -> String {
        format!(
            "{}{} move the run's files ({run}.*) out of the relays' runs folder{}",
            self.what(run, ending),
            // A file that a newer build wrote is whole.
            if self.0.ends_with(UPDATE) {
                ", or"
            } else {
                ". Repair it, or"
            },
            if restart { THEN_RESTART } else { "" }
        )
    }
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Ends what is said of a run that a newer build wrote.
pub(crate) const UPDATE: &str = "update Ahjo on the node";

/// Ends what is said of a run the start set aside.
pub(crate) const THEN_RESTART: &str = ", then restart the node";

/// Refuses what is not a file: opening a named pipe waits for a writer.
pub(crate) fn is_file(path: &Path) -> io::Result<()> {
    if std::fs::metadata(path)?.is_file() {
        return Ok(());
    }
    Err(io::Error::new(ErrorKind::InvalidData, "not a file"))
}

pub(crate) fn text(path: &Path) -> io::Result<String> {
    is_file(path)?;
    std::fs::read_to_string(path)
}

/// Reads the TOML file a run froze at its start, `ending` being its name
/// after the run's id.
fn frozen<T>(
    runs: &Path,
    run: &str,
    ending: &str,
    parse: impl FnOnce(&str) -> Result<T, crate::Error>,
) -> io::Result<T> {
    let said = |error: &dyn std::fmt::Display| Fault::new(error).said(run, ending, false);
    let text = text(&runs.join(format!("{run}.{ending}")))
        .map_err(|error| io::Error::new(error.kind(), said(&error)))?;
    parse(&text).map_err(|error| io::Error::new(ErrorKind::InvalidData, said(&error.message)))
}

/// [`frozen`] for the relay a run froze.
pub(crate) fn frozen_relay(runs: &Path, run: &str) -> io::Result<ahjo_relay_model::Relay> {
    frozen(runs, run, "snapshot.toml", ahjo_relay_model::Relay::parse)
}

/// [`frozen`] for what a run's seats were bound to.
pub(crate) fn frozen_bindings(runs: &Path, run: &str) -> io::Result<crate::BindingsSnapshot> {
    frozen(runs, run, "bindings.toml", |text| {
        toml::from_str(text).map_err(|error| crate::Error::new("invalid_data", error.to_string()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newer_builds_run_is_not_called_broken() {
        let newer = crate::ledger::readable(u64::MAX).unwrap_err();
        let said = Fault::new(newer.message).said("run_a", "ndjson", false);
        assert!(
            said.contains("; update Ahjo on the node, or move the run's files (run_a.*)"),
            "{said}"
        );
        let torn = Fault::at(3, "cut off before its end").said("run_a", "ndjson", false);
        assert!(
            torn.contains(". Repair it, or move the run's files"),
            "{torn}"
        );
    }
}
