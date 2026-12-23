//! What an ask is checked with before it is posted: an agent of the user's
//! and the workspace's own documents. They are read when asked for, so an
//! edit of one counts at once.

use std::collections::BTreeMap;
use std::io::ErrorKind::{NotADirectory, NotFound};
use std::path::{Component, Path, PathBuf};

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
    /// What to read in the repository of the ask's project, such as
    /// `docs/*.md`: found anew at each check, so what is added is read and
    /// what is gone is not missed.
    #[serde(default)]
    in_repo: Vec<String>,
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
        if (self.wording.as_ref()).is_some_and(|wording| !wording.in_repo.is_empty()) {
            return bad(
                "[desk.check.wording] takes no in_repo: its rules are the same for every ask",
            );
        }
        let is_inside = |pattern: &String| {
            let is_name = |part: &str| !part.contains("**") && !part.contains('\\');
            let mut parts = Path::new(pattern).components();
            parts.all(|part| matches!(part, Component::Normal(_)))
                && pattern
                    .split('/')
                    .all(|part| !part.is_empty() && is_name(part))
        };
        if (self.sources.as_ref()).is_some_and(|sources| !sources.in_repo.iter().all(is_inside)) {
            return bad(
                "[desk.check.sources] in_repo names files in a repository, such as docs/*.md, \
                 where * is any letters of one name",
            );
        }
        let has_none = self.desks.values().all(Vec::is_empty);
        let names_none = |sources: &Section| sources.files.is_empty() && sources.in_repo.is_empty();
        if self.sources.as_ref().is_some_and(names_none) && has_none {
            return bad(
                "[desk.check.sources] files or in_repo, or a desk's sources, names the documents \
                 to look in",
            );
        }
        Ok(())
    }

    /// What an ask on `desk` is checked with, when its project's repository
    /// is `repo`.
    pub fn of(&self, desk: &str, repo: Option<&Path>) -> Result<AskChecks, Error> {
        let mut own = self.desks.get(desk).cloned().unwrap_or_default();
        if let (Some(sources), Some(repo)) = (&self.sources, repo) {
            for pattern in &sources.in_repo {
                own.extend(matching(repo, pattern)?);
            }
        }
        let wording = (self.wording.as_ref()).map(|section| section.reader(&[]));
        // Another desk's documents may be all there are.
        let sources = (self.sources.as_ref())
            .filter(|section| !(section.files.is_empty() && own.is_empty()))
            .map(|section| section.reader(&own));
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

/// The files in `repo` that `pattern` names, where `*` in a name is any
/// letters. A folder that is not there holds none.
fn matching(repo: &Path, pattern: &str) -> Result<Vec<PathBuf>, Error> {
    let mut found = vec![repo.to_owned()];
    for part in pattern.split('/') {
        if !part.contains('*') {
            found.iter_mut().for_each(|path| path.push(part));
            continue;
        }
        let mut inside = Vec::new();
        for folder in &found {
            let entries = match std::fs::read_dir(folder) {
                Ok(entries) => entries,
                Err(error) if matches!(error.kind(), NotFound | NotADirectory) => continue,
                Err(error) => return Err(unread(folder, error)),
            };
            for entry in entries {
                let entry = entry.map_err(|error| unread(folder, error))?;
                if (entry.file_name().to_str()).is_some_and(|name| is_like(name, part)) {
                    inside.push(entry.path());
                }
            }
        }
        inside.sort();
        found = inside;
    }
    found.retain(|path| path.is_file());
    Ok(found)
}

/// Whether `name` is `pattern`, where `*` is any letters.
fn is_like(name: &str, pattern: &str) -> bool {
    let Some((start, rest)) = pattern.split_once('*') else {
        return name == pattern;
    };
    let Some(name) = name.strip_prefix(start) else {
        return false;
    };
    let mut ends = name.char_indices().map(|(at, _)| at).chain([name.len()]);
    ends.any(|at| is_like(&name[at..], rest))
}

fn unread(path: &Path, error: std::io::Error) -> Error {
    Error::new("no_check", format!("{}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::is_like;

    #[test]
    fn a_star_is_any_letters_of_one_name() {
        for name in ["wood.md", ".md", "a.md.md"] {
            assert!(is_like(name, "*.md"), "{name}");
        }
        assert!(is_like("adr-7-wood.md", "adr-*-*.md"));
        for (name, pattern) in [
            ("wood.txt", "*.md"),
            ("wood.md", "Wood*"),
            ("adr.md", "adr-*"),
        ] {
            assert!(!is_like(name, pattern), "{name} {pattern}");
        }
    }
}
