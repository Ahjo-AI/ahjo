//! What keeps a run from being read, in words a chat may read as well as the
//! user: the file's name, where in it, one of a few fixed kinds and what to
//! do. Never a parser's own words, which quote the file, nor the folder.

use std::io::ErrorKind;

/// A line and a column, from 1; 0 is not known.
pub(crate) type Place = (usize, usize);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Kind {
    CutOff,
    TooLong,
    NotJson,
    NotToml,
    Field,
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
    pub fn system(error: &std::io::Error) -> Self {
        Self {
            place: (0, 0),
            kind: Kind::System(error.kind()),
        }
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

    /// `ending` is the file's name after the run's id. `restart`: the node
    /// looks at the file again only when it starts.
    pub fn said(self, run: &str, ending: &str, restart: bool) -> String {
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
            Kind::Field => "a field is missing or has the wrong type",
            Kind::Event => "not the event that belongs there",
            Kind::Issue => "its issue is not the full name of one",
            Kind::Upgrade => "not what Ahjo can read there",
            Kind::Newer => "newer than this build of Ahjo reads",
            Kind::System(kind) => &format!("could not be opened or read ({kind})"),
        };
        let first = match self.kind {
            Kind::Newer => "Update Ahjo on the node",
            _ => "Repair it",
        };
        let then = if restart {
            ", then restart the node"
        } else {
            ""
        };
        format!(
            "{run}.{ending}{place}: {kind}. {first}, or move the run's files ({run}.*) out of \
             the relays' runs folder{then}"
        )
    }
}
