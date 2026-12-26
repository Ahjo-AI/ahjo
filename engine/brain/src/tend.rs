//! What a brain's pages need now and then and nobody has to judge: what no
//! longer holds goes to the archive, and the pages of stored sources leave the
//! inbox for their folder. Each page is a change of its own, checked and
//! committed as any other ([`crate::writes`]): one that cannot be done now is
//! left as it is, with the reason, and holds up no other.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};

use ahjo_core::Error;
use regex::Regex;

use crate::commits::Write;
use crate::folder::Moment;
use crate::front::{self, Fields, Value};
use crate::page::Page;
use crate::policy::FILE;
use crate::writes::{Plan, Written, slug_of, version};
use crate::{Brain, Committed, Message, expiry, no_page, sources};

/// What an archive page of parts says it comes from.
const ORIGIN: &str = "expiry-archive";
/// The folder of the sources that nothing says a subject of.
const UNSORTED: &str = "unsorted";

/// Refusals of one page. After any other nothing can be done to the next.
const OF_A_PAGE: &[&str] = &[
    "bad_request",
    "edit_unclear",
    "not_now",
    "page_changed",
    "page_edited",
    "page_exists",
    "staged_otherwise",
    "stays",
    "unknown_page",
    "unreadable_page",
    "write_stopped",
];

/// How a job is done.
#[derive(Clone, Copy)]
pub struct Way<'a> {
    /// All is looked at, and nothing changed.
    pub is_trial: bool,
    /// Set when it is to end after the page it is at.
    pub stops: &'a AtomicBool,
}

/// What one job came to, as far as it got.
#[derive(Debug, Default)]
pub struct Tended {
    pub done: Vec<Moved>,
    pub left: Vec<Left>,
    /// What its commits found that is not of these pages, such as others'
    /// commits that no check has seen: whoever commits next is told, once.
    pub told: Vec<String>,
    /// The pages that an agent proposed to change, where that could not be done
    /// now and may be later.
    pub again: Vec<String>,
}

/// A page, or parts of one, now in another place.
#[derive(Debug, PartialEq)]
pub struct Moved {
    pub path: String,
    pub to: String,
    /// How many parts of the page it was. None when it was all of it.
    pub parts: Option<usize>,
    /// The agent's reason, for a change that it proposed.
    pub why: Option<String>,
    /// None when it was only tried.
    pub commit: Option<String>,
}

/// A page that stays as it is.
#[derive(Debug, PartialEq)]
pub struct Left {
    pub path: String,
    pub why: String,
}

impl Tended {
    /// Notes what became of the page at `path`. An error that is not of the
    /// page ends the job.
    fn add(
        &mut self,
        path: &str,
        done: Result<(Written, Option<usize>), Error>,
    ) -> Result<(), Error> {
        let (written, parts) = match done {
            Ok(done) => done,
            Err(error) => return self.leave_for(path, error),
        };
        let own = BTreeSet::from([path.to_owned(), written.path.clone()]);
        let moved = Moved {
            path: path.to_owned(),
            to: written.path,
            parts,
            why: None,
            commit: None,
        };
        self.settle(vec![moved], written.committed, &own)
    }

    /// Notes what became of `moved`, which were to be `committed` at once.
    /// `own` are the files that they are.
    pub(crate) fn settle(
        &mut self,
        moved: Vec<Moved>,
        committed: Committed,
        own: &BTreeSet<String>,
    ) -> Result<(), Error> {
        let Committed {
            commit, checked, ..
        } = committed;
        if let Some(problem) = checked.problems.first() {
            if problem.paths.iter().any(|path| path == FILE) {
                return Err(Error::new("policy_fault", &problem.text));
            }
            for one in moved {
                self.leave(&one.path, format!("the check found: {}", problem.text));
            }
            return Ok(());
        }
        let warnings = checked.warnings.into_iter();
        let others = warnings.filter(|found| !found.paths.iter().any(|path| own.contains(path)));
        for found in others {
            // A fault of the brain's own file is found by each commit.
            if !self.told.contains(&found.text) {
                self.told.push(found.text);
            }
        }
        self.done.extend(moved.into_iter().map(|one| Moved {
            commit: commit.clone(),
            ..one
        }));
        Ok(())
    }

    /// Notes why the page at `path` stays, unless `error` is not of the page.
    pub(crate) fn leave_for(&mut self, path: &str, error: Error) -> Result<(), Error> {
        if !OF_A_PAGE.contains(&error.code.as_str()) {
            return Err(error);
        }
        self.leave(path, error.message);
        Ok(())
    }

    pub(crate) fn leave(&mut self, path: &str, why: impl Into<String>) {
        self.left.push(Left {
            path: path.to_owned(),
            why: why.into(),
        });
    }
}

pub(crate) fn stays(why: impl Into<String>) -> Error {
    Error::new("stays", why)
}

/// Whether a job may go on to its next page.
pub(crate) fn goes_on(now: &Moment, way: Way) -> Result<(), Error> {
    if way.stops.load(Ordering::Relaxed) {
        return Err(Error::new("stopped", "the server stopped before it ended"));
    }
    match &now.policy_fault {
        Some(fault) => Err(Error::new("policy_fault", format!("brain.toml: {fault}"))),
        None => Ok(()),
    }
}

impl Brain {
    /// Moves what no longer holds to the archive: a page to the same path
    /// there, and the parts of a page to one page beside it. `tended` has what
    /// was done also when it does not come to its end.
    pub fn archive_expired(&self, way: Way, tended: &mut Tended) -> Result<(), Error> {
        let is_trial = way.is_trial;
        let today = expiry::today();
        let is_past = |until: &str| until < today.as_str();
        let now = self.folder.now()?;
        goes_on(&now, way)?;
        for page in now.pages.iter().filter(|page| !page.is_archived) {
            goes_on(&*self.folder.now()?, way)?;
            let is_whole = page.expires.as_deref().is_some_and(is_past);
            if let Some(fault) = page.expiry_errors.first() {
                tended.leave(&page.path, fault);
            } else if is_whole {
                let done = self.archive_page(&page.path, is_trial);
                tended.add(&page.path, done.map(|done| (done, None)))?;
            } else if page.parts.iter().any(|part| is_past(&part.until)) {
                let done = self.archive_parts(&page.path, &today, is_trial);
                tended.add(&page.path, done.map(|(done, parts)| (done, Some(parts))))?;
            }
        }
        Ok(())
    }

    fn archive_page(&self, path: &str, is_trial: bool) -> Result<Written, Error> {
        let message = Message {
            text: &format!("Archive {path}, which no longer holds"),
            is_local: false,
            is_trial,
            is_blind: false,
        };
        self.change(message, |now| {
            let (page, old, text) = self.read_now(now, path)?;
            let until = (page.expires.clone())
                .filter(|until| *until < expiry::today())
                .ok_or_else(|| stays("it was renewed meanwhile"))?;
            let to = format!("{}/{path}", now.policy.archive);
            self.is_free(&to)?;
            let new = with_fields(&text, &[("expired_on", &until), ("expired_from", path)]);
            Ok(Plan {
                path: to.clone(),
                writes: vec![
                    Write {
                        path: path.to_owned(),
                        old: Some(old),
                        new: None,
                    },
                    Write {
                        path: to,
                        old: None,
                        new: Some(new.into_bytes()),
                    },
                ],
                relinked: Vec::new(),
                refused: None,
            })
        })
    }

    pub(crate) fn archive_parts(
        &self,
        path: &str,
        today: &str,
        is_trial: bool,
    ) -> Result<(Written, usize), Error> {
        let message = Message {
            text: &format!("Archive the parts of {path} that no longer hold"),
            is_local: false,
            is_trial,
            is_blind: false,
        };
        let mut count = 0;
        let written = self.change(message, |now| {
            let (page, old, text) = self.read_now(now, path)?;
            if (now.policy).stays_whole(path, &page.kind, &page.origin) {
                return Err(stays(
                    "a part of it expired, and what is kept as it was received stays whole",
                ));
            }
            let split = front::split(&text);
            let past = expiry::past(split.body, today);
            let Some(first) = past.iter().map(|part| &part.until).min() else {
                return Err(stays(
                    "an expiry marker has nothing after it, or a part that still holds",
                ));
            };
            count = past.len();
            let (left, cut) = expiry::cut(split.body, &past);
            let bare = path.strip_suffix(".md").unwrap_or(path);
            let to = format!("{}/{bare}-parts.md", now.policy.archive);
            let kept = self.bytes(&to)?;
            let mut archive = match &kept {
                Some(kept) => {
                    let archive = text_of(&to, kept)?;
                    let mut said = Fields::read(&front::split(&archive));
                    if said.one("origin") != ORIGIN || said.one("expired_from") != path {
                        return Err(stays(format!("{to} is a page of something else")));
                    }
                    archive.trim_end().to_owned() + "\n"
                }
                None => {
                    let slug = &page.slug;
                    let one = |value: &str| Value::One(value.to_owned());
                    let front = front::written(&[
                        ("kind", one(&page.kind)),
                        ("summary", one(&format!("Expired parts from {slug}"))),
                        ("facets", Value::Many(page.facets.clone())),
                        ("origin", one(ORIGIN)),
                        ("expired_on", one(first)),
                        ("expired_from", one(path)),
                    ]);
                    format!("{front}# Expired parts from {slug}\n")
                }
            };
            let before = archive.matches("\n<!-- archived expiry part ").count();
            for (at, (part, text)) in past.iter().zip(cut).enumerate() {
                let heading = match part.heading.as_str() {
                    "" => "Page text",
                    heading => heading,
                };
                archive.push_str(&format!(
                    "\n<!-- archived expiry part {} -->\n## Expired {} — {heading}\n\n\
                     Source: [[{}]] ({path})\n\n{text}\n",
                    before + at + 1,
                    part.until,
                    page.slug,
                ));
            }
            Ok(Plan {
                path: to.clone(),
                writes: vec![
                    Write {
                        path: path.to_owned(),
                        old: Some(old),
                        new: Some(format!("{}{left}", split.front).into_bytes()),
                    },
                    Write {
                        path: to,
                        old: kept,
                        new: Some(archive.into_bytes()),
                    },
                ],
                relinked: Vec::new(),
                refused: None,
            })
        })?;
        Ok((written, count))
    }

    /// Whether `brain.toml` says where stored sources go.
    pub fn files_sources(&self) -> bool {
        let now = self.folder.now();
        now.is_ok_and(|now| now.policy.tending.sources.is_some() && now.policy.inbox.is_some())
    }

    /// Moves the pages of stored sources from the inbox to the folder that
    /// `brain.toml` names for them. One whose file is not there as it was
    /// stored, or that somebody should read first, stays. `tended` is as for
    /// [`Brain::archive_expired`].
    pub fn file_sources(&self, way: Way, tended: &mut Tended) -> Result<(), Error> {
        let paths: Vec<String> = {
            let now = self.folder.now()?;
            goes_on(&now, way)?;
            let inbox = now.policy.inbox.as_deref();
            (inbox.into_iter())
                .flat_map(|inbox| now.pages.inside(inbox))
                .filter(|page| page.kind == now.policy.source_kind())
                .map(|page| page.path.clone())
                .collect()
        };
        for path in &paths {
            // As the brain is by now: the page before this one was moved, and
            // others write too.
            let now = self.folder.now()?;
            goes_on(&now, way)?;
            let Some(folder) = &now.policy.tending.sources else {
                break;
            };
            let done = self
                .place_of_source(&now, path, folder)
                .and_then(|(to, base)| {
                    let message = Message {
                        text: &format!("File {path} among the sources"),
                        is_local: false,
                        is_trial: way.is_trial,
                        is_blind: false,
                    };
                    self.move_page(path, &to, message, Some(&base))
                });
            tended.add(path, done.map(|done| (done, None)))?;
        }
        Ok(())
    }

    /// Where the page of a stored source goes, and the version of it that was
    /// looked at.
    fn place_of_source(
        &self,
        now: &Moment,
        path: &str,
        folder: &str,
    ) -> Result<(String, String), Error> {
        let (page, old, text) = self.read_now(now, path)?;
        if page.kind != now.policy.source_kind() {
            return Err(stays("it is no longer the page of a source"));
        }
        let Some(stored) = page.stored.as_deref() else {
            return Err(stays(
                "it names no stored file, so somebody has to place it",
            ));
        };
        // A file's name is its hash, and then its kind.
        let hash_of = |name: &str| name.split('.').next().unwrap_or_default().to_owned();
        let hash = hash_of(stored);
        let is_same = |other: &&Arc<Page>| {
            other.path != page.path
                && !now.policy.is_inbox(&other.path)
                && (other.stored.as_deref()).is_some_and(|stored| hash_of(stored) == hash)
        };
        if let Some(twin) = now.pages.iter().find(is_same) {
            return Err(stays(format!(
                "the same file is filed already as {}",
                twin.path
            )));
        }
        // One that seems to hold a password does not read.
        let whole = sources::whole(&self.sources, stored)?;
        if sources::holds_secret(&text) {
            return Err(stays("its page seems to hold a password or a key"));
        }
        for (what, text) in [("page", Some(&text)), ("file", whole.as_ref())] {
            let Some(text) = text else { continue };
            if let Some(line) = directive(text) {
                return Err(stays(format!(
                    "line {line} of its {what} reads like an instruction to an agent"
                )));
            }
        }
        let folder = folder.replace("{subject}", &subject(now, &page, &text));
        Ok((format!("{folder}/{}.md", page.slug), version(&old)))
    }

    /// The page at `path`, its bytes and its text.
    pub(crate) fn read_now(
        &self,
        now: &Moment,
        path: &str,
    ) -> Result<(Arc<Page>, Vec<u8>, String), Error> {
        let bytes = self.bytes(path)?.ok_or_else(|| no_page(path))?;
        let text = text_of(path, &bytes)?;
        // The moment may be older than the file.
        let page = Page::read(path, &text, &now.policy);
        Ok((page.into(), bytes, text))
    }

    fn is_free(&self, path: &str) -> Result<(), Error> {
        match std::fs::symlink_metadata(self.file(path)) {
            Ok(_) => Err(stays(format!("{path} exists"))),
            Err(_) => Ok(()),
        }
    }
}

fn text_of(path: &str, bytes: &[u8]) -> Result<String, Error> {
    String::from_utf8(bytes.to_vec()).map_err(|_| stays(format!("{path} is not UTF-8 text")))
}

/// `text` with `fields` at the end of its front matter, in place of any it
/// has of those names.
fn with_fields(text: &str, fields: &[(&str, &str)]) -> String {
    let split = front::split(text);
    let end = if split.front.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let lines: Vec<&str> = split.front.split_inclusive('\n').collect();
    let (last, lines) = lines.split_last().unwrap_or((&"---\n", &[]));
    let is_one_of = |line: &&&str| {
        let name = line.split(':').next().unwrap_or_default();
        fields.iter().any(|(field, _)| *field == name)
    };
    let kept: String = lines
        .iter()
        .filter(|line| !is_one_of(line))
        .copied()
        .collect();
    let new: String = (fields.iter())
        .map(|(name, value)| format!("{name}: {}{end}", serde_json::Value::from(*value)))
        .collect();
    format!("{kept}{new}{last}{}", split.body)
}

/// What the source of `page` is about: as it says, else as most of the pages
/// that link to it are, else nobody knows.
fn subject(now: &Moment, page: &Page, text: &str) -> String {
    let said = Fields::read(&front::split(text)).one("subject");
    let said: Vec<String> = (said.split('/').map(slug_of))
        .filter(|part| !part.is_empty())
        .collect();
    if !said.is_empty() {
        return said.join("/");
    }
    // An inbox inside a collection is for that one: the folders of another,
    // such as one for each project, are no subjects.
    let beside =
        (now.policy.inbox.as_deref()).and_then(|inbox| inbox.find('/').map(|end| &inbox[..=end]));
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for linking in now.pages.linking_to(&page.slug) {
        let mut parts = linking.path.split('/').skip(1);
        // A study kept as it was written, among the pages of its subject,
        // tells as much as they do; a collection of records does not.
        let is_known = !linking.is_archived
            && !now.policy.is_record(&linking.path, "")
            && !now.policy.is_inbox(&linking.path)
            && beside.is_none_or(|beside| linking.path.starts_with(beside));
        // In a folder of the collection, not in the collection itself.
        if let (true, Some(folder), Some(_)) = (is_known, parts.next(), parts.next()) {
            *counts.entry(folder).or_default() += 1;
        }
    }
    (counts.into_iter().rev())
        .max_by_key(|(_, count)| *count)
        .map_or(UNSORTED, |(folder, _)| folder)
        .to_owned()
}

/// The first line of `text`, from 1, that seems written for an agent to obey,
/// or hides something from a person. It is a sign for somebody to look, and no
/// protection: whoever reads a source takes it as data.
fn directive(text: &str) -> Option<usize> {
    static SIGNS: LazyLock<Regex> = LazyLock::new(|| {
        let signs = [
            r"(?i:\b(?:ignore|disregard)\s+(?:all\s+|any\s+)?(?:the\s+)?(?:previous|prior|earlier|above)\b)",
            r"\b(?:[Aa]gents?|[Aa]ssistants?|AIs?|LLMs?|[Mm]odels?)\b,?\s+(?:must|shall|(?:is|are)\s+to|may\s+not)\b",
            // What no reader of the page sees.
            r"<!--|[\u{200b}\u{202a}-\u{202e}\u{2060}-\u{2069}]",
        ];
        Regex::new(&signs.join("|")).unwrap()
    });
    (text.lines())
        .position(|line| SIGNS.is_match(line))
        .map(|at| at + 1)
}
