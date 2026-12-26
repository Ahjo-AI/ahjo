//! What keeps a run from being read, in words a chat may read as well as the
//! user: the file's name, where in it, one of a few fixed kinds and what to
//! do. Never a parser's own words, which quote the file, nor the folder.

use std::io::{self, ErrorKind};
use std::path::Path;

/// A line and a column, from 1; 0 is not known.
pub(crate) type Place = (usize, usize);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Kind {
    CutOff,
    TooLong,
    NotJson,
    NotToml,
    NotFile,
    Field,
    /// The value of this field, a name from the program and not the file.
    Value(&'static str),
    /// A saved agent's file holds a key that is none of its fields.
    AgentKey,
    Event,
    Issue,
    Upgrade,
    Newer,
    System(ErrorKind),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Fault {
    pub place: Place,
    pub kind: Kind,
}

impl Fault {
    /// Why this file could not be opened, read or replaced.
    pub fn unreadable(path: &Path, error: &io::Error) -> Self {
        let other = std::fs::metadata(path).is_ok_and(|found| !found.is_file());
        Self {
            place: (0, 0),
            kind: match other {
                true => Kind::NotFile,
                false => Kind::System(error.kind()),
            },
        }
    }

    /// Where a ledger stops short of its last line's end, if it does.
    pub fn cut(ledger: &[u8]) -> Option<Self> {
        if ledger.ends_with(b"\n") {
            return None;
        }
        let lines = ledger.iter().filter(|byte| **byte == b'\n').count();
        let last = ledger.rsplit(|byte| *byte == b'\n').next();
        Some(Self {
            place: (lines + 1, last.map_or(0, <[u8]>::len) + 1),
            kind: Kind::CutOff,
        })
    }

    /// Why this line of a ledger is no event.
    pub fn json(line: usize, error: &serde_json::Error) -> Self {
        use serde_json::error::Category;
        Self {
            place: (line, error.column()),
            kind: match error.classify() {
                Category::Eof => Kind::CutOff,
                Category::Data => Kind::Field,
                Category::Syntax | Category::Io => Kind::NotJson,
            },
        }
    }

    /// Why a TOML file was refused with this error's code.
    pub fn toml(text: &str, code: &str) -> Self {
        match text.parse::<toml_edit::DocumentMut>() {
            Ok(document) => Self {
                place: (0, 0),
                kind: match code {
                    "unsupported_schema" if document.contains_key("schema") => Kind::Newer,
                    _ => Kind::Upgrade,
                },
            },
            Err(error) => {
                let before = error.span().and_then(|span| text.get(..span.start));
                Self {
                    place: before.map_or((0, 0), |before| {
                        let line = before.rsplit('\n').next().unwrap_or_default();
                        (before.matches('\n').count() + 1, line.chars().count() + 1)
                    }),
                    kind: Kind::NotToml,
                }
            }
        }
    }

    /// What is wrong with the run's file, `ending` being its name after the
    /// run's id.
    pub fn what(self, run: &str, ending: &str) -> String {
        let place = match self.place {
            (0, _) => String::new(),
            (line, 0) => format!(", line {line}"),
            (line, column) => format!(", line {line}, column {column}"),
        };
        let kind = match self.kind {
            Kind::CutOff => "cut off before its end",
            Kind::TooLong => "longer than an event may be",
            Kind::NotJson => "not valid JSON",
            Kind::NotToml => "not valid TOML",
            Kind::NotFile => "not a file",
            Kind::Field => "a field is missing or has the wrong type",
            Kind::Value(field) => &format!("{field} has the wrong type or an unknown value"),
            Kind::AgentKey => {
                let (agent, entry) = (AGENT_FIELDS.join(", "), ENTRY_FIELDS.join(", "));
                &format!(
                    "unknown field. The fields are {agent}; those of a track_record entry are {entry}"
                )
            }
            Kind::Event => "not the event that belongs there",
            Kind::Issue => "its issue is not the full name of one",
            Kind::Upgrade => "not what Ahjo can read there",
            Kind::Newer => "newer than this build of Ahjo reads",
            Kind::System(kind) => &format!("could not be opened or read ({kind})"),
        };
        format!("{run}.{ending}{place}: {kind}")
    }

    /// [`Self::what`] and what to do about it. `restart`: the node looks at
    /// the file again only when it starts.
    pub fn said(self, run: &str, ending: &str, restart: bool) -> String {
        let first = match self.kind {
            Kind::Newer => "Update Ahjo on the node, or move",
            Kind::NotFile => "Move",
            _ => "Repair it, or move",
        };
        format!(
            "{}. {first} the run's files ({run}.*) out of the relays' runs folder{}",
            self.what(run, ending),
            if restart { THEN_RESTART } else { "" }
        )
    }
}

/// The fields of a saved agent's file, and of an entry in its track record.
pub(crate) const AGENT_FIELDS: [&str; 8] = [
    "schema",
    "id",
    "name",
    "instructions",
    "harness",
    "model",
    "effort",
    "track_record",
];
pub(crate) const ENTRY_FIELDS: [&str; 3] = ["at", "by", "text"];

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
/// after the run's id, for a caller that may pass the reason on to a chat.
pub(crate) fn frozen<T>(
    runs: &Path,
    run: &str,
    ending: &str,
    parse: impl FnOnce(&str) -> Result<T, crate::Error>,
) -> io::Result<T> {
    let path = runs.join(format!("{run}.{ending}"));
    let refused = |kind, fault: Fault| io::Error::new(kind, fault.said(run, ending, false));
    let text =
        text(&path).map_err(|error| refused(error.kind(), Fault::unreadable(&path, &error)))?;
    parse(&text).map_err(|error| refused(ErrorKind::InvalidData, Fault::toml(&text, &error.code)))
}

/// [`frozen`] for the relay a run froze.
pub(crate) fn frozen_relay(runs: &Path, run: &str) -> io::Result<ahjo_relay_model::Relay> {
    frozen(runs, run, "snapshot.toml", ahjo_relay_model::Relay::parse)
}

/// [`frozen`] for what a run's seats and code gates were bound to.
pub(crate) fn frozen_bindings(runs: &Path, run: &str) -> io::Result<crate::BindingsSnapshot> {
    frozen(runs, run, "bindings.toml", |text| {
        toml::from_str(text).map_err(|error| crate::Error::new("invalid_data", error.to_string()))
    })
}
