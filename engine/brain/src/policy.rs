//! What one brain asks of its pages: `brain.toml` at the top of it. Without
//! the file every folder holds pages, any kind will do, and only what is
//! wrong in any brain is a problem.
//!
//! ```toml
//! archive = "expired"              # pages that no longer hold; the default
//! inbox = "notes/_inbox"           # pages nobody has placed yet
//! ignore = ["notes/maps"]          # Markdown that is no page
//! facets = "notes/FACETS.md"       # the list a page's facets come from
//! glossaries = ["GLOSSARY.md"]     # whose retired words search knows
//! entities = ["person", "place"]   # what an Entity can be; else any type
//! summaries = true                 # every page has a summary
//! map = "topic"                    # the kind the map lists; else every page
//! host_links = ["/srv"]            # folders of this machine whose links are checked
//! volatile = ["/srv/runs/\\S+"]    # places whose files get deleted: quote them
//!
//! [kinds.topic]                    # else a page may be of any kind
//! folder = "notes/{subject}"       # where brain new puts one; else its home, or the subject itself
//! template = "## Open questions"   # what it has there under its title
//! [kinds.source]
//! record = true                    # kept as it was received, but for parts its writer dated
//! home = "records"                 # the one collection it belongs in; it stays whole
//! source = true                    # what a page may cite in place of a quote; it stays whole
//! weight = 0.7                     # how much a match in one counts; else 1
//!
//! [collections.notes]              # else every folder at the top is one
//! entry = "topic"                  # each folder in it has a page of its name, of this kind
//! [collections.records]
//! records = true                   # everything in it is a Record
//! [collections.boats]
//! only = "boat-{folder}.md"        # the one page of each folder in it
//! kind = "topic"                   # what its pages must be
//! [collections.me]
//! default_kind = "me"              # the kind of a page that names none
//! loose = true                     # its pages need only readable front matter
//!
//! [origins]
//! scanner = "records"              # pages of this origin belong there
//! [retired]
//! "me/scans" = "scans go in records/"
//! [weights]                        # of the pages in a folder, whatever their kind
//! "records" = 0.7
//!
//! [[lifts]]                        # records that a question may be about
//! folder = "records/minutes"
//! when = ['(?i)\bdecided\b']       # what such a question says
//! besides = ["decided", "we"]      # its words that name no subject
//! weight = 2.4                     # of a record on the question's subject
//! numbered = true                  # "ab12" in a search means the page x-ab12
//!
//! [tending]                        # what the gardener does, once it is on
//! sources = "records/sources/{subject}" # where stored sources leave the inbox for; else they stay
//! instructions = "tending"         # what an agent is told to tend; no pages
//! ```

use std::collections::BTreeMap;
use std::path::Path;

use regex::Regex;
use serde::Deserialize;

pub const FILE: &str = "brain.toml";

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Policy {
    pub archive: String,
    pub inbox: Option<String>,
    pub ignore: Vec<String>,
    pub facets: Option<String>,
    pub glossaries: Vec<String>,
    pub entities: Option<Vec<String>>,
    pub summaries: bool,
    pub map: Option<String>,
    pub host_links: Vec<String>,
    volatile: Vec<String>,
    pub kinds: Option<BTreeMap<String, Kind>>,
    pub collections: Option<BTreeMap<String, Collection>>,
    pub origins: BTreeMap<String, String>,
    pub retired: BTreeMap<String, String>,
    pub weights: BTreeMap<String, f64>,
    pub lifts: Vec<Lift>,
    pub tending: Tending,
    /// `volatile`, any of them.
    #[serde(skip)]
    pub is_volatile: Option<Regex>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Kind {
    pub record: bool,
    pub home: Option<String>,
    pub source: bool,
    pub weight: Option<f64>,
    pub folder: Option<String>,
    pub template: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Tending {
    pub sources: Option<String>,
    pub instructions: Option<String>,
}

/// Records that rank higher when a search asks about them.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lift {
    pub folder: String,
    #[serde(default)]
    when: Vec<String>,
    #[serde(default)]
    pub besides: Vec<String>,
    pub weight: f64,
    #[serde(default)]
    pub numbered: bool,
    /// `when`, any of them.
    #[serde(skip)]
    pub asks: Option<Regex>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Collection {
    pub records: bool,
    pub loose: bool,
    pub entry: Option<String>,
    pub only: Option<String>,
    pub kind: Option<String>,
    pub default_kind: Option<String>,
}

impl Default for Policy {
    fn default() -> Self {
        Policy {
            archive: "expired".into(),
            inbox: None,
            ignore: Vec::new(),
            facets: None,
            glossaries: Vec::new(),
            entities: None,
            summaries: false,
            map: None,
            host_links: Vec::new(),
            volatile: Vec::new(),
            kinds: None,
            collections: None,
            origins: BTreeMap::new(),
            retired: BTreeMap::new(),
            weights: BTreeMap::new(),
            lifts: Vec::new(),
            tending: Tending::default(),
            is_volatile: None,
        }
    }
}

impl Policy {
    pub fn read(text: &str) -> Result<Policy, String> {
        let mut policy: Policy =
            toml::from_str(text).map_err(|error| error.to_string().trim_end().to_owned())?;
        if policy.archive.is_empty() || policy.archive.contains('/') {
            return Err("archive names one folder at the top of the brain".into());
        }
        let folders = (policy.inbox.iter())
            .chain(&policy.ignore)
            .chain(policy.retired.keys())
            .chain(policy.weights.keys())
            .chain(policy.lifts.iter().map(|lift| &lift.folder))
            .chain(&policy.tending.sources)
            .chain(&policy.tending.instructions)
            .chain(
                (policy.kinds.iter().flat_map(BTreeMap::values))
                    .filter_map(|it| it.folder.as_ref()),
            );
        for folder in folders {
            if folder.is_empty() || folder.starts_with('/') || folder.ends_with('/') {
                return Err(format!(
                    "{folder:?}: name a folder from the top of the brain, such as notes/old"
                ));
            }
        }
        if !policy.volatile.is_empty() {
            let any = policy.volatile.join("|");
            let any = Regex::new(&any).map_err(|error| format!("volatile: {error}"))?;
            if any.is_match("") {
                return Err("volatile: a pattern matches nothing at all, so every text".into());
            }
            policy.is_volatile = Some(any);
        }
        let weights = (policy.kinds.iter().flat_map(BTreeMap::values))
            .filter_map(|kind| kind.weight)
            .chain(policy.weights.values().copied())
            .chain(policy.lifts.iter().map(|lift| lift.weight));
        for weight in weights {
            if !weight.is_finite() || weight <= 0.0 {
                return Err(format!("weight {weight}: a weight is more than 0"));
            }
        }
        for lift in &mut policy.lifts {
            if !lift.when.is_empty() {
                let any =
                    Regex::new(&lift.when.join("|")).map_err(|error| format!("lifts: {error}"))?;
                lift.asks = Some(any);
            }
        }
        Ok(policy)
    }

    pub fn collection(&self, name: &str) -> Option<&Collection> {
        self.collections.as_ref()?.get(name)
    }

    /// The folder a new page of `kind` about `subject` goes in, when the brain
    /// says.
    pub fn folder_for(&self, kind: &str, subject: &str) -> Option<String> {
        let known = self.kinds.as_ref()?.get(kind)?;
        let home = || {
            known
                .home
                .as_ref()
                .map(|home| format!("{home}/{{subject}}"))
        };
        let folder = known.folder.clone().or_else(home)?;
        Some(folder.replace("{subject}", subject))
    }

    /// The kind of a page that says what a stored file is.
    pub fn source_kind(&self) -> &str {
        (self.kinds.iter().flatten())
            .find(|(_, kind)| kind.source)
            .map_or("source", |(name, _)| name)
    }

    /// Whether the top folder `name` is read.
    pub fn holds(&self, name: &str) -> bool {
        name == self.archive
            || (self.collections.as_ref()).is_none_or(|known| known.contains_key(name))
    }

    pub fn is_inbox(&self, path: &str) -> bool {
        (self.inbox.as_deref()).is_some_and(|inbox| is_inside(path, inbox))
    }

    /// Whether a page at `path`, of `kind`, is kept as it was received.
    pub fn is_record(&self, path: &str, kind: &str) -> bool {
        (self.collection(top(path))).is_some_and(|collection| collection.records)
            || (self.kinds.as_ref())
                .and_then(|kinds| kinds.get(kind))
                .is_some_and(|kind| kind.record)
    }

    /// Whether no part of a page at `path`, of `kind` and from `origin`,
    /// ever leaves it, dated or not: it is in a collection of records, or it
    /// holds what somebody else said, as a source, a conversation or an
    /// answer on the Desk does. Of any other Record the writer dates parts.
    pub fn stays_whole(&self, path: &str, kind: &str, origin: &str) -> bool {
        let kind = self.kinds.as_ref().and_then(|kinds| kinds.get(kind));
        (self.collection(top(path))).is_some_and(|collection| collection.records)
            || kind.is_some_and(|kind| kind.source || kind.home.is_some())
            || (self.origins.get(origin))
                .and_then(|home| self.collection(home.split('/').next()?))
                .is_some_and(|home| home.records)
    }

    /// How much a match in a page at `path`, of `kind`, counts: as its
    /// nearest weighed folder says, else its kind.
    pub fn weight(&self, path: &str, kind: &str) -> f64 {
        (self.weights.iter())
            .filter(|(folder, _)| is_inside(path, folder))
            .max_by_key(|(folder, _)| folder.len())
            .map(|(_, weight)| *weight)
            .or_else(|| self.kinds.as_ref()?.get(kind)?.weight)
            .unwrap_or(1.0)
    }

    /// Whether this brain tells Records from other pages at all.
    pub fn knows_records(&self) -> bool {
        (self.kinds.iter().flat_map(BTreeMap::values)).any(|kind| kind.record)
            || (self.collections.iter().flat_map(BTreeMap::values)).any(|known| known.records)
    }
}

/// The folder at the top of the brain that `path` is in; empty for a file
/// that is in none.
pub fn top(path: &str) -> &str {
    path.split_once('/').map_or("", |(top, _)| top)
}

pub fn is_inside(path: &str, folder: &str) -> bool {
    (path.strip_prefix(folder)).is_some_and(|rest| rest.starts_with('/'))
}

/// The facets listed in `text`: each the first word of a list item.
pub fn facets(text: &str) -> Vec<String> {
    static ITEM: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new(r"(?m)^[-*]\s+`?([a-z0-9-]+)`?\s*[:—-]").unwrap());
    (ITEM.captures_iter(text))
        .map(|item| item[1].to_owned())
        .collect()
}

/// The words the brain's glossaries retire, each with the term it is now.
/// Lines that retire words: `Retired everywhere: a, b.`, where each word is
/// on the `_Avoid_:` line of one term, and `Renamed: Old is now new; ...`.
pub fn retired_words(root: &Path, files: &[String]) -> Result<BTreeMap<String, String>, String> {
    let mut avoided: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut gone: Vec<String> = Vec::new();
    let mut now = BTreeMap::new();
    let words = |list: &str| -> Vec<String> {
        (list.split(',').map(|word| word.trim().to_lowercase()))
            .filter(|word| !word.is_empty())
            .collect()
    };
    for file in files {
        let text = std::fs::read_to_string(root.join(file))
            .map_err(|error| format!("glossary {file}: {error}"))?;
        let mut term: Option<String> = None;
        for line in text.lines() {
            let entry = (line.strip_prefix("**")).and_then(|rest| rest.split_once("**"));
            if let Some((name, _)) = entry.filter(|(name, _)| !name.is_empty()) {
                term = Some(name.trim().to_lowercase());
            } else if line.starts_with('#') {
                term = None;
            } else if let (Some(list), Some(term)) = (line.strip_prefix("_Avoid_:"), &term) {
                for word in words(list) {
                    let terms = avoided.entry(word).or_default();
                    if !terms.contains(term) {
                        terms.push(term.clone());
                    }
                }
            } else if let Some(list) = line.strip_prefix("Retired everywhere:") {
                gone.extend(words(list.trim().trim_end_matches('.')));
            } else if let Some(list) = line.strip_prefix("Renamed:") {
                for item in list.trim().trim_end_matches('.').split(';') {
                    let (old, new) = (item.split_once(" is now "))
                        .map(|(old, new)| (old.trim(), new.trim()))
                        .filter(|(old, new)| {
                            !old.is_empty() && !old.contains(' ') && !new.is_empty()
                        })
                        .ok_or_else(|| {
                            format!("glossary {file}: cannot read rename {:?}", item.trim())
                        })?;
                    now.insert(old.to_lowercase(), new.to_owned());
                }
            }
        }
    }
    // A word two terms avoid has no one term to send a reader to.
    for word in gone {
        if let Some([term]) = avoided.get(&word).map(Vec::as_slice) {
            now.entry(word).or_insert_with(|| term.clone());
        }
    }
    if !files.is_empty() && now.is_empty() {
        return Err(format!("glossaries {} retire no words", files.join(", ")));
    }
    Ok(now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_read_whole_or_refused() {
        // The example above is a file this reads.
        let example: String = include_str!("policy.rs")
            .lines()
            .skip_while(|line| *line != "//! ```toml")
            .skip(1)
            .take_while(|line| *line != "//! ```")
            .map(|line| format!("{}\n", line.trim_start_matches("//!")))
            .collect();
        let policy = Policy::read(&example).unwrap();
        assert!(policy.is_record("records/a/b.md", "topic"));
        assert!(policy.is_record("notes/a/b.md", "source"));
        assert!(!policy.is_record("notes/a/b.md", "topic"));
        assert_eq!(policy.weight("records/a/b.md", "topic"), 0.7);
        assert_eq!(policy.weight("notes/a/b.md", "source"), 0.7);
        assert_eq!(policy.weight("notes/a/b.md", "topic"), 1.0);
        assert!(policy.holds("expired") && policy.holds("me") && !policy.holds("other"));

        let folder = |kind: &str| policy.folder_for(kind, "boats");
        assert_eq!(folder("topic").as_deref(), Some("notes/boats"));
        assert_eq!(folder("source").as_deref(), Some("records/boats"));
        assert_eq!(folder("other"), None);

        assert!(Policy::default().holds("anything"));
        for (wrong, said) in [
            ("sumaries = true", "sumaries"),
            ("archive = \"a/b\"", "archive"),
            ("inbox = \"notes/\"", "notes/"),
            ("[weights]\nnotes = 0", "weight 0"),
            (
                "[[lifts]]\nfolder = \"a\"\nweight = 2\nwhen = [\"(\"]",
                "lifts",
            ),
            ("volatile = [\"(\"]", "volatile"),
            ("volatile = [\"/runs\", \"\"]", "volatile"),
        ] {
            let error = Policy::read(wrong).unwrap_err();
            assert!(error.contains(said), "{error}");
        }
    }

    #[test]
    fn a_glossary_sends_a_retired_word_to_its_one_term() {
        let dir = tempfile::tempdir().unwrap();
        let write = |text: &str| std::fs::write(dir.path().join("G.md"), text).unwrap();
        let read = || retired_words(dir.path(), &["G.md".into()]);
        write(
            "# G\n**Lamp**: gives light.\n_Avoid_: lantern, thread\n**Wick**\n_Avoid_: thread\n\
             Retired everywhere: lantern, thread.\nRenamed: Torch is now hand lamp; Bulb is now globe.\n",
        );
        let words = read().unwrap();
        let found: Vec<_> = words
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        assert_eq!(
            found,
            [
                ("bulb", "globe"),
                ("lantern", "lamp"),
                ("torch", "hand lamp")
            ]
        );
        write("Renamed: Torch hand lamp.\n");
        assert!(read().unwrap_err().contains("cannot read rename"));
        write("# Nothing\n");
        assert!(read().unwrap_err().contains("retire no words"));
        std::fs::remove_file(dir.path().join("G.md")).unwrap();
        assert!(read().unwrap_err().starts_with("glossary G.md: "));
    }
}
