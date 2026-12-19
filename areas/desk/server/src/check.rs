//! What an ask is checked with before it is posted: an agent of the user's
//! and the workspace's own documents. They are read when asked for, so an
//! edit of one counts at once.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ahjo_core::Error;
use ahjo_desk_contract::{Agent, AskChecks, Reader, Text};
use ahjo_node_kit::Config;
use serde::Deserialize;

/// The most letters one agent is given to read: more than that does not fit
/// in what it can hold.
const LETTERS: usize = 600_000;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Checks {
    wording: Option<Section>,
    sources: Option<Section>,
    /// Each desk's own documents, read with the sources.
    #[serde(skip)]
    pub(crate) desks: BTreeMap<String, Vec<PathBuf>>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Section {
    agent: Agent,
    model: Option<String>,
    effort: Option<String>,
    #[serde(default = "seconds")]
    seconds: u64,
    #[serde(default)]
    files: Vec<PathBuf>,
}

fn seconds() -> u64 {
    300
}

impl Checks {
    /// Makes its paths whole, and refuses a check with nothing to go by.
    pub fn ready(&mut self, config: &Config) -> Result<(), Error> {
        for section in [&mut self.wording, &mut self.sources].into_iter().flatten() {
            for file in &mut section.files {
                *file = config.path(file);
            }
        }
        let bad = |message: &str| Err(Error::new("bad_config", message));
        if (self.wording.as_ref()).is_some_and(|wording| wording.files.is_empty()) {
            return bad("[desk.check.wording] files names the rules an ask is judged by");
        }
        let has_none = self.desks.values().all(Vec::is_empty);
        if (self.sources.as_ref()).is_some_and(|sources| sources.files.is_empty()) && has_none {
            return bad(
                "[desk.check.sources] files, or a desk's sources, names the documents to look in",
            );
        }
        Ok(())
    }

    /// What an ask on `desk` is checked with.
    pub fn of(&self, desk: &str) -> Result<AskChecks, Error> {
        let own = self.desks.get(desk).map_or(&[][..], Vec::as_slice);
        let wording = (self.wording.as_ref()).map(|section| section.reader(&[]));
        // Another desk's documents may be all there are.
        let sources = (self.sources.as_ref())
            .filter(|section| !(section.files.is_empty() && own.is_empty()))
            .map(|section| section.reader(own));
        Ok(AskChecks {
            wording: wording.transpose()?,
            sources: sources.transpose()?,
        })
    }
}

impl Section {
    fn reader(&self, more: &[PathBuf]) -> Result<Reader, Error> {
        let mut texts: Vec<Text> = Vec::new();
        for path in self.files.iter().chain(more) {
            for file in files(path)? {
                let name = file.display().to_string();
                if texts.iter().any(|text| text.name == name) {
                    continue;
                }
                let text = std::fs::read_to_string(&file).map_err(|error| unread(&file, error))?;
                if !text.trim().is_empty() {
                    texts.push(Text { name, text });
                }
            }
        }
        // The longest go first, so that the most documents are read.
        let mut left_out = Vec::new();
        while texts.iter().map(|text| text.text.len()).sum::<usize>() > LETTERS {
            let longest = (0..texts.len()).max_by_key(|at| texts[*at].text.len());
            left_out.push(texts.remove(longest.expect("some are too long")).name);
        }
        // An agent with nothing to go by finds nothing wrong.
        if texts.is_empty() {
            let why = match left_out.is_empty() {
                true => {
                    let from = self.files.iter().chain(more);
                    let from: Vec<String> = from.map(|path| path.display().to_string()).collect();
                    format!("there is nothing to read in {}", from.join(", "))
                }
                false => format!("{} is too long to read", left_out.join(", ")),
            };
            return Err(Error::new("no_check", why));
        }
        Ok(Reader {
            agent: self.agent,
            model: self.model.clone(),
            effort: self.effort.clone(),
            seconds: self.seconds,
            texts,
            left_out,
        })
    }
}

/// `path`, or the Markdown files in it when it is a folder.
fn files(path: &Path) -> Result<Vec<PathBuf>, Error> {
    if !path.is_dir() {
        return Ok(vec![path.to_owned()]);
    }
    let entries = std::fs::read_dir(path).map_err(|error| unread(path, error))?;
    let mut found = Vec::new();
    for entry in entries {
        let file = entry.map_err(|error| unread(path, error))?.path();
        if file.extension().is_some_and(|kind| kind == "md") && file.is_file() {
            found.push(file);
        }
    }
    found.sort();
    Ok(found)
}

fn unread(path: &Path, error: std::io::Error) -> Error {
    Error::new("no_check", format!("{}: {error}", path.display()))
}
