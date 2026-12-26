//! Pages the brain writes itself: each call makes whole files of what is
//! asked, has them checked, and puts them in place and into Git at once
//! ([`crate::commits`]), or changes nothing.
//!
//! A page is written from the version that its writer read: the start of the
//! hash of its text. So nobody overwrites what they have not seen.

use std::collections::BTreeSet;
use std::io::{self, Write as _};
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use ahjo_core::Error;

use crate::commits::{self, Cleared, Kept, Settle, Stopped, Turn, Write};
use crate::folder::Moment;
use crate::front::{self, Value};
use crate::links::{Move, relinked, slug_of_path};
use crate::pages::{self, is_page};
use crate::policy::top;
use crate::{Brain, Committed, Message, WAIT, expiry, no_page, sources};

/// A text to replace is not in the page exactly once.
const EDIT_UNCLEAR: &str = "edit_unclear";

/// How much of a version is shown, and the least that names one.
const SHOWN: usize = 12;
/// A longer list of replacements is a page written anew.
const MOST_EDITS: usize = 20;
/// Longer names than this make paths that some programs refuse.
const LONGEST_SLUG: usize = 80;
/// The bytes in the first line of a commit's message, which Git takes as an
/// argument: Windows has room for 32 thousand letters of those in all.
const LONGEST_SUBJECT: usize = 8 * 1024;

/// What a page was written from.
#[derive(Clone, Copy, Debug)]
pub enum From<'a> {
    /// There is no such page yet.
    Nothing,
    Version(&'a str),
    /// Whatever it is now.
    Anything,
    /// Whatever it is now, or no such page yet.
    AnythingOrNothing,
    /// The writer did not say.
    Unsaid,
}

/// What became of a page that was to be changed.
#[derive(Debug, Default)]
pub struct Written {
    /// Where it is now, or was.
    pub path: String,
    /// None once it is deleted, or when a problem refused the change.
    pub version: Option<String>,
    /// The pages whose links were written anew, and how many in each.
    pub relinked: Vec<(String, usize)>,
    pub committed: Committed,
}

/// A turn to change the brain, held until it is dropped or used.
pub struct Ready(Turn);

/// What a new page says of itself.
#[derive(Debug, Default)]
pub struct New {
    pub kind: String,
    /// What it is about, which is the folder it goes in.
    pub subject: String,
    pub title: String,
    pub summary: String,
    pub facets: Vec<String>,
    pub aliases: Vec<String>,
    pub origin: String,
    pub expires: Option<String>,
}

/// A page's version in Git.
pub type Version = commits::Version;

/// What one change is to do.
pub(crate) struct Plan {
    pub path: String,
    pub writes: Vec<Write>,
    pub relinked: Vec<(String, usize)>,
    /// Why it must not, said once nobody's uncommitted work is found to be
    /// the reason.
    pub refused: Option<Error>,
}

impl Plan {
    /// The page at `path`, which is `old`, written anew.
    pub fn of(path: String, old: Option<Vec<u8>>, new: String) -> Plan {
        Plan {
            writes: vec![Write {
                path: path.clone(),
                old,
                new: Some(new.into_bytes()),
            }],
            path,
            relinked: Vec::new(),
            refused: None,
        }
    }
}

/// What stands for `text`, as [`Brain::show`]'s reader names it.
pub fn version(text: &[u8]) -> String {
    commits::hash(text)[..SHOWN].to_owned()
}

pub(crate) fn bad(message: impl Into<String>) -> Error {
    Error::new("bad_request", message)
}

/// Refuses a commit's message that Git would refuse, before a page is looked
/// at: later it would tell that the page had what an edit replaces.
fn fit(message: &str) -> Result<(), Error> {
    if message.trim().is_empty() {
        return Err(bad("a commit needs a message"));
    }
    if message.contains('\0') {
        return Err(bad("a commit's message cannot have a NUL character"));
    }
    let subject = message.trim().lines().next().unwrap_or_default();
    match subject.len() > LONGEST_SUBJECT {
        true => Err(bad(format!(
            "the first line of a commit's message has at most {LONGEST_SUBJECT} bytes"
        ))),
        false => Ok(()),
    }
}

/// Why `base` is not what the page at `path` is made from now.
fn moved_on(path: &str, now: &[u8], base: Option<&str>) -> Option<Error> {
    let (whole, now) = (commits::hash(now), version(now));
    match base {
        None => Some(Error::new(
            "base_required",
            format!(
                "{path} exists, and its version is now {now}: write with base {now} (--base) \
                 if that is the one you read"
            ),
        )),
        Some(base) if base.len() >= SHOWN && whole.starts_with(base) => None,
        Some(base) => Some(Error::new(
            "page_changed",
            format!(
                "{path} is no longer the version {base} that you read; it is now {now}. Read it \
                 again and write from that"
            ),
        )),
    }
}

/// Held while a source is added: of two that add the same bytes at once, the
/// second finds the first.
pub static ADDING: Mutex<()> = Mutex::new(());

impl Brain {
    /// Writes the whole page at `path`.
    pub fn write<'a>(
        &self,
        path: &str,
        text: &str,
        message: impl Into<Message<'a>>,
        from: From,
    ) -> Result<Written, Error> {
        self.change(message.into(), |now| {
            let path = self.place(now, path)?;
            let old = self.bytes(&path)?;
            let refused = match (&old, from) {
                (None, From::Nothing | From::AnythingOrNothing) => None,
                (None, _) => Some(Error::new(
                    "unknown_page",
                    format!("no page {path}; to make it, write it as new (--new)"),
                )),
                (Some(_), From::Anything | From::AnythingOrNothing) => None,
                (Some(old), From::Nothing) => Some(Error::new(
                    "page_exists",
                    format!(
                        "{path} exists, and its version is {0}: to change it, read it and \
                         write with base {0} (--base)",
                        version(old)
                    ),
                )),
                (Some(old), From::Version(base)) => self.moved_on(&path, old, Some(base)),
                (Some(old), From::Unsaid) => self.moved_on(&path, old, None),
            };
            Ok(Plan {
                writes: vec![Write {
                    path: path.clone(),
                    old,
                    new: Some(text.as_bytes().to_vec()),
                }],
                path,
                relinked: Vec::new(),
                refused,
            })
        })
    }

    /// Replaces each old text, which must be in the page exactly once, with
    /// its new one, in order. That it is there is what the edit is made from.
    pub fn edit<'a>(
        &self,
        name: &str,
        edits: &[(String, String)],
        message: impl Into<Message<'a>>,
    ) -> Result<Written, Error> {
        self.change(message.into(), |now| self.plan_edit(now, name, edits))
    }

    /// The turn to change the brain, once nothing of Git's holds up a commit.
    /// What holds it up is so waited for before a page is looked at.
    pub fn ready(&self) -> Result<Ready, Error> {
        Turn::take_free(&self.folder.root, Instant::now() + WAIT).map(Ready)
    }

    /// [`Brain::edit`] in a turn that was taken before, and is given back
    /// when this returns.
    pub fn edit_in<'a>(
        &self,
        ready: Ready,
        name: &str,
        edits: &[(String, String)],
        message: impl Into<Message<'a>>,
    ) -> Result<Written, Error> {
        let message = message.into();
        fit(message.text)?;
        self.change_in(ready.0, message, |now| self.plan_edit(now, name, edits))
    }

    pub(crate) fn plan_edit(
        &self,
        now: &Moment,
        name: &str,
        edits: &[(String, String)],
    ) -> Result<Plan, Error> {
        if edits.is_empty() || edits.len() > MOST_EDITS {
            return Err(bad(format!(
                "an edit has from 1 to {MOST_EDITS} replacements"
            )));
        }
        // It changes nothing, so its answer would only tell what the page has.
        if let Some(at) = edits.iter().position(|(from, to)| from == to) {
            return Err(bad(format!(
                "edit {}: its old and new text are the same",
                at + 1
            )));
        }
        let path = one(now, name)?;
        let old = self.bytes(&path)?.ok_or_else(|| no_page(name))?;
        let mut text = String::from_utf8(old.clone())
            .map_err(|_| Error::new("unreadable_page", format!("{path} is not UTF-8 text")))?;
        let mut refused = None;
        for (at, (from, to)) in edits.iter().enumerate() {
            let count = match from.is_empty() {
                true => 0,
                false => text.matches(from.as_str()).count(),
            };
            if count != 1 {
                refused = Some(Error::new(
                    EDIT_UNCLEAR,
                    format!(
                        "edit {}: its old text is in {path} {count} times, and must be there \
                         exactly once; read the page again",
                        at + 1
                    ),
                ));
                break;
            }
            text = text.replacen(from.as_str(), to, 1);
        }
        Ok(Plan {
            writes: vec![Write {
                path: path.clone(),
                old: Some(old),
                new: Some(text.into_bytes()),
            }],
            path,
            relinked: Vec::new(),
            refused,
        })
    }

    /// Deletes the page `name`, whose version is `base`.
    pub fn delete<'a>(
        &self,
        name: &str,
        message: impl Into<Message<'a>>,
        base: Option<&str>,
    ) -> Result<Written, Error> {
        self.change(message.into(), |now| {
            let path = one(now, name)?;
            let old = self.bytes(&path)?.ok_or_else(|| no_page(name))?;
            Ok(Plan {
                refused: self.moved_on(&path, &old, base),
                writes: vec![Write {
                    path: path.clone(),
                    old: Some(old),
                    new: None,
                }],
                path,
                relinked: Vec::new(),
            })
        })
    }

    /// Moves the page `name`, whose version is `base`, to the path `to`, and
    /// has every link to it name it there.
    pub fn move_page<'a>(
        &self,
        name: &str,
        to: &str,
        message: impl Into<Message<'a>>,
        base: Option<&str>,
    ) -> Result<Written, Error> {
        self.change(message.into(), |now| self.plan_move(now, name, to, base))
    }

    pub(crate) fn plan_move(
        &self,
        now: &Moment,
        name: &str,
        to: &str,
        base: Option<&str>,
    ) -> Result<Plan, Error> {
        let (from, to) = (one(now, name)?, self.place(now, to)?);
        if from == to {
            return Err(bad(format!("{from} is there already")));
        }
        let old = self.bytes(&from)?.ok_or_else(|| no_page(name))?;
        let there = self.folder.root.join(&to);
        let refused = self.moved_on(&from, &old, base).or_else(|| {
            std::fs::symlink_metadata(there).is_ok().then(|| {
                let message = format!("{to} exists; name a path where there is no page");
                Error::new("page_exists", message)
            })
        });
        let (moved, mut relinked_in) = (
            Move {
                from: &from,
                to: &to,
            },
            Vec::new(),
        );
        let text = |path: &str, bytes: &[u8]| {
            String::from_utf8(bytes.to_vec())
                .map_err(|_| Error::new("unreadable_page", format!("{path} is not UTF-8 text")))
        };
        // An archived page's links still start where it was.
        let home = |path: &str| (now.pages.at(path)).and_then(|page| page.expired_from.clone());
        let before = home(&from).unwrap_or_else(|| from.clone());
        let after = match home(&from) {
            Some(home) if top(&to) == now.policy.archive => home,
            _ => to.clone(),
        };
        let (new, count) = relinked(&text(&from, &old)?, &moved, &before, &after);
        if count > 0 {
            relinked_in.push((to.clone(), count));
        }
        let mut writes = vec![
            Write {
                path: from.clone(),
                old: Some(old),
                new: None,
            },
            Write {
                path: to.clone(),
                old: None,
                new: Some(new.into_bytes()),
            },
        ];
        let slug = slug_of_path(&from);
        let linking: BTreeSet<String> = (now.pages.linking_to(slug).into_iter())
            .map(|page| page.path.clone())
            .chain((now.pages.edges_to(slug).into_iter()).map(|edge| edge.from.path.clone()))
            .filter(|path| *path != from)
            .collect();
        for path in linking {
            let Some(old) = self.bytes(&path)? else {
                continue;
            };
            let at = home(&path).unwrap_or_else(|| path.clone());
            let (new, count) = relinked(&text(&path, &old)?, &moved, &at, &at);
            if count > 0 {
                relinked_in.push((path.clone(), count));
                writes.push(Write {
                    path,
                    old: Some(old),
                    new: Some(new.into_bytes()),
                });
            }
        }
        Ok(Plan {
            path: to.clone(),
            writes,
            relinked: relinked_in,
            refused,
        })
    }

    /// A page at `path`, where there is none.
    pub(crate) fn plan_new(&self, path: String, text: String) -> Result<Plan, Error> {
        match std::fs::symlink_metadata(self.file(&path)) {
            Ok(_) => Err(Error::new("page_exists", format!("{path} exists"))),
            Err(_) => Ok(Plan::of(path, None, text)),
        }
    }

    /// Why `base` is not what the page at `path` is made from now. A commit's
    /// hash is the page as that commit made it.
    fn moved_on(&self, path: &str, now: &[u8], base: Option<&str>) -> Option<Error> {
        let refused = moved_on(path, now, base)?;
        let is_as_made = |commit| {
            self.version(path, commit)
                .is_ok_and(|(_, text)| text.as_bytes() == now)
        };
        match base.is_some_and(is_as_made) {
            true => None,
            false => Some(refused),
        }
    }

    pub(crate) fn change(
        &self,
        message: Message,
        plan: impl FnOnce(&Moment) -> Result<Plan, Error>,
    ) -> Result<Written, Error> {
        fit(message.text)?;
        let turn = Turn::take(&self.folder.root, Instant::now() + WAIT)?;
        self.change_in(turn, message, plan)
    }

    fn change_in(
        &self,
        mut turn: Turn,
        message: Message,
        plan: impl FnOnce(&Moment) -> Result<Plan, Error>,
    ) -> Result<Written, Error> {
        turn.is_local = message.is_local;
        let plan = plan(&*self.folder.now()?)?;
        turn.plan(&self.folder.root, &plan.writes, false)?;
        // The files are as committed, so one that is as asked needs nothing.
        // Asked again for what is done already, there is no version to refuse;
        // but an edit that finds nothing to replace has not been done.
        let is_done = (plan.refused.as_ref()).is_none_or(|error| error.code != EDIT_UNCLEAR)
            && plan.writes.iter().all(|write| write.old == write.new);
        self.apply(turn, message, plan, is_done)
    }

    /// Checks what was planned, and does it unless it `is_done` already.
    pub(crate) fn apply(
        &self,
        mut turn: Turn,
        message: Message,
        plan: Plan,
        is_done: bool,
    ) -> Result<Written, Error> {
        commits::at("planned to");
        let settled = turn.settled.take();
        let version = || {
            let of_page = plan.writes.iter().find(|write| write.path == plan.path);
            of_page.and_then(|write| write.new.as_deref().map(version))
        };
        let mut written = Written {
            path: plan.path.clone(),
            ..Written::default()
        };
        if is_done {
            turn.mark_settled()?;
            written.version = version();
            return Ok(written);
        }
        if let Some(refused) = plan.refused {
            return Err(refused);
        }
        let paths: Vec<String> = plan.writes.iter().map(|write| write.path.clone()).collect();
        let root = &self.folder.root;
        let now = self.folder.now()?;
        let checked = now
            .check_copies(root, &turn.copies(), &paths, true)
            .ok_or_else(|| Error::new("git_busy", "the brain's rules are changing; try again"))?;
        commits::at("checked");
        if !checked.problems.is_empty() {
            written.committed.checked = checked;
            return Ok(written);
        }
        written.version = version();
        if message.is_trial {
            return Ok(written);
        }
        let made = turn.write(message.text, &plan.writes)?;
        let marked = turn.mark_settled();
        // The commit stands, so it is pushed and followed all the same.
        written.committed = self.finish(turn, made, settled, checked, Vec::new());
        marked?;
        written.relinked = plan.relinked;
        Ok(written)
    }

    /// The bytes of the file at `path` now.
    pub(crate) fn bytes(&self, path: &str) -> Result<Option<Vec<u8>>, Error> {
        match pages::read(&self.folder.root.join(path)) {
            Ok((_, bytes)) => Ok(Some(bytes)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) if error.kind() == io::ErrorKind::NotADirectory => Ok(None),
            Err(error) => Err(Error::new("unreadable_page", format!("{path}: {error}"))),
        }
    }

    /// `path` as a page's, where this brain may have one.
    pub(crate) fn place(&self, now: &Moment, path: &str) -> Result<String, Error> {
        let path = commits::inside(&self.folder.root, &path.replace('\\', "/"))?;
        match is_page(&path, &now.policy) {
            true => Ok(path),
            false => {
                let top = path.split('/').next().unwrap_or_default();
                let collection = (now.policy.collections.as_ref()).and_then(|all| all.get(top));
                if let Some(only) = collection.and_then(|own| own.only.as_ref()) {
                    return Err(bad(format!(
                        "{path} is no place for a page of this brain: each folder in {top}/ has \
                         only the page {only}"
                    )));
                }
                let known = (now.policy.collections.iter().flat_map(|known| known.keys()))
                    .map(|name| format!("{name}/"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let within = match known.as_str() {
                    "" => String::new(),
                    known => format!("; its pages are in {known}"),
                };
                Err(bad(format!(
                    "{path} is no place for a page of this brain, which is a file that ends in \
                     .md{within}"
                )))
            }
        }
    }

    /// The versions of the page `name`, the newest first; of one that is
    /// deleted, when `name` is its path.
    pub fn history(
        &self,
        name: &str,
        most: Option<usize>,
    ) -> Result<(String, Vec<Version>), Error> {
        let now = self.folder.now()?;
        let path = match now.pages.meant(name).is_empty() {
            false => one(&now, name)?,
            true => commits::inside(&self.folder.root, name).map_err(|_| no_page(name))?,
        };
        let versions = commits::history(&self.folder.root, &path, most)?;
        match versions.is_empty() && now.pages.at(&path).is_none() {
            true => Err(no_page(name)),
            false => Ok((path, versions)),
        }
    }

    /// The page `name` as the commit that begins with `commit` made it.
    pub fn version(&self, name: &str, commit: &str) -> Result<(Version, String), Error> {
        let is_hash = commit.len() >= 4 && commit.bytes().all(|byte| byte.is_ascii_hexdigit());
        if !is_hash {
            return Err(bad(format!("{commit} is no commit's hash")));
        }
        let (path, versions) = self.history(name, None)?;
        let version = (versions.into_iter())
            .find(|version| version.commit.starts_with(&commit.to_lowercase()))
            .ok_or_else(|| {
                let message = format!("{path} has no version {commit}; brain history lists them");
                Error::new("unknown_version", message)
            })?;
        let bytes = commits::bytes_of(&self.folder.root, &version)?.ok_or_else(|| {
            let message = format!("commit {commit} deleted {path}; show the version before it");
            Error::new("unknown_version", message)
        })?;
        let text = String::from_utf8(bytes).map_err(|_| {
            Error::new("unreadable_page", format!("{path} was not UTF-8 text then"))
        })?;
        Ok((version, text))
    }

    /// The files that were replaced and are kept, and the writes that wait
    /// for a person to settle them.
    pub fn kept(&self) -> Result<(Vec<Kept>, Vec<Stopped>), Error> {
        commits::kept(&self.folder.root)
    }

    /// Removes the kept files that are as they were committed, or the one
    /// edit that `edit` names.
    pub fn clear(&self, edit: Option<&str>) -> Result<Cleared, Error> {
        let turn = Turn::take(&self.folder.root, Instant::now() + WAIT)?;
        let cleared = turn.clear(edit)?;
        match edit {
            Some(edit) if cleared.files == 0 && cleared.stayed.is_empty() => Err(Error::new(
                "unknown_edit",
                format!(
                    "no edit {edit} is kept, or it was saved into since; brain kept lists them"
                ),
            )),
            _ => Ok(cleared),
        }
    }

    /// Settles the stopped write `id`, so that its files can be written again.
    pub fn settle(&self, id: &str, how: Settle, is_local: bool) -> Result<Written, Error> {
        let mut turn = Turn::take(&self.folder.root, Instant::now() + WAIT)?;
        let stopped = (turn.stopped().into_iter()).find(|stopped| stopped.id == id);
        let Some(writes) = turn.settling(id, how)? else {
            turn.settled(id, true)?;
            return Ok(Written::default());
        };
        let message = match how {
            Settle::Undo => "Take back a write that was interrupted".to_owned(),
            _ => stopped.map(|stopped| stopped.message).unwrap_or_default(),
        };
        turn.plan(&self.folder.root, &writes, true)?;
        let is_done = writes.is_empty();
        turn.settles = Some(id.to_owned());
        self.apply(
            turn,
            Message {
                text: &message,
                is_local,
                is_trial: false,
            },
            Plan {
                path: (writes.iter().rfind(|write| write.new.is_some()))
                    .or(writes.first())
                    .map(|write| write.path.clone())
                    .unwrap_or_default(),
                writes,
                relinked: Vec::new(),
                refused: None,
            },
            is_done,
        )
    }

    /// Makes a page for its writer to fill in. It is theirs to commit then:
    /// until it has a summary, the check refuses it.
    pub fn create(&self, new: &New) -> Result<String, Error> {
        self.create_with(new, Vec::new())
    }

    fn create_with(&self, new: &New, more: Vec<(&str, Value)>) -> Result<String, Error> {
        let now = self.folder.now()?;
        if let Some(known) = &now.policy.kinds
            && !known.contains_key(&new.kind)
        {
            let known: Vec<&str> = known.keys().map(String::as_str).collect();
            return Err(bad(format!("a page's kind is one of {}", known.join(", "))));
        }
        let expires = (new.expires.as_deref())
            .map(|day| {
                expiry::day_of(day, &expiry::today()).ok_or_else(|| {
                    bad(format!(
                        "{day}: a page holds until a day, such as 2031-02-03, or for some days, \
                         such as 90d"
                    ))
                })
            })
            .transpose()?;
        let title = new.title.split_whitespace().collect::<Vec<_>>().join(" ");
        let folder = folder_for(&now, new)?;
        let name = folder.rsplit('/').next().unwrap_or(&folder);
        let is_entry = (now.policy.collection(top(&format!("{folder}/"))))
            .is_some_and(|known| known.entry.as_deref() == Some(new.kind.as_str()));
        let is_taken = |slug: &str| {
            now.pages.slug(slug).is_some()
                || self
                    .folder
                    .root
                    .join(format!("{folder}/{slug}.md"))
                    .exists()
        };
        let slug = match is_entry && !is_taken(name) {
            true => name.to_owned(),
            false => {
                let slug = slug_of(&title);
                if slug.is_empty() {
                    return Err(bad(format!("{title:?}: a title has a letter or a number")));
                }
                (std::iter::once(slug.clone()))
                    .chain((2..).map(|at| format!("{slug}-{at}")))
                    .find(|slug| !is_taken(slug))
                    .unwrap_or(slug)
            }
        };
        let path = self.place(&now, &format!("{folder}/{slug}.md"))?;
        let one = |value: &str| Value::One(value.to_owned());
        let summary = match new.summary.trim() {
            "" => "TODO one-line summary",
            summary => summary,
        };
        let mut fields = vec![
            ("kind", one(&new.kind)),
            ("summary", one(summary)),
            ("facets", Value::Many(new.facets.clone())),
            ("aliases", Value::Many(new.aliases.clone())),
            ("origin", one(&new.origin)),
        ];
        fields.extend(more);
        fields.extend(expires.iter().map(|day| ("expires", one(day))));
        fields.push(("updated", one(&expiry::today())));
        let template = (now.policy.kinds.as_ref())
            .and_then(|kinds| kinds.get(&new.kind)?.template.as_deref())
            .map_or_else(String::new, |text| format!("\n{}\n", text.trim_end()));
        let text = format!("{}# {title}\n{template}", front::written(&fields));

        let file = self.folder.root.join(&path);
        let wrong = |error: io::Error| Error::new("brain_failed", format!("{path}: {error}"));
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder).map_err(wrong)?;
        }
        (std::fs::File::create_new(&file))
            .and_then(|mut file| file.write_all(text.as_bytes()))
            .map_err(wrong)?;
        Ok(path)
    }

    /// Stores the file at `target` once, by its hash, and makes the page that
    /// says what it is; of a folder, a list of what is in it. A web address, and
    /// what `is_external` or is too large to copy, is named where it is. Says the
    /// page's path, and whether it was there already.
    pub fn add_source(
        &self,
        target: &str,
        new: &New,
        is_external: bool,
    ) -> Result<(String, bool), Error> {
        let _adding = ADDING.lock().unwrap_or_else(PoisonError::into_inner);
        let now = self.folder.now()?;
        let sources = &self.sources;
        let kind = match new.kind.as_str() {
            "" => now.policy.source_kind(),
            kind => kind,
        };
        let added = sources::add(sources, target, is_external)?;
        let mut new = New {
            kind: kind.to_owned(),
            subject: new.subject.clone(),
            title: new.title.clone(),
            summary: new.summary.clone(),
            facets: new.facets.clone(),
            aliases: new.aliases.clone(),
            origin: new.origin.clone(),
            expires: new.expires.clone(),
        };
        if let Some(hash) = &added.hash {
            let known = now.pages.of_source(hash);
            // One that is named where it is says its hash in its own text alone.
            let beside = || {
                let line = format!("sha256: {hash}");
                let folder = folder_for(&now, &new).ok()?;
                let mut pages = now.pages.inside(&folder);
                pages.find(|page| {
                    (self.bytes(&page.path).ok().flatten()).is_some_and(|text| {
                        text.split(|byte| *byte == b'\n')
                            .any(|at| at == line.as_bytes())
                    })
                })
            };
            if let Some(page) = known.or_else(beside) {
                return Ok((page.path.clone(), true));
            }
        }
        if new.title.trim().is_empty() {
            new.title = added.name;
        }
        let mut fields = vec![
            ("stored", Value::One(added.stored.to_owned())),
            ("origin_path", Value::One(added.origin)),
            ("captured", Value::One(expiry::today())),
        ];
        let stored = (added.fields.iter())
            .find(|(name, _)| ["blob", "manifest"].contains(name))
            .map(|(_, stored)| stored.clone());
        fields.extend((added.fields.into_iter()).map(|(name, value)| (name, Value::One(value))));
        let path = self.create_with(&new, fields)?;
        // The user may have taken the same file out before the page named it.
        if stored.is_some_and(|stored| !sources::is_stored(sources, &stored)) {
            sources::add(sources, target, is_external)?;
            self.read_again(&path)?;
        }
        Ok((path, false))
    }

    /// Has the page looked at again, whose stored file came after it.
    pub(crate) fn read_again(&self, path: &str) -> Result<(), Error> {
        sources::read_again(&self.folder.root.join(path))
            .map_err(|error| Error::new("brain_failed", format!("{path}: {error}")))
    }

    /// The file of the page at `path`, on this machine.
    pub fn file(&self, path: &str) -> PathBuf {
        self.folder.root.join(path)
    }
}

/// The folder for a new page: its kind's, else the subject as a path.
fn folder_for(now: &Moment, new: &New) -> Result<String, Error> {
    let subject = (new.subject.split('/').map(slug_of))
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("/");
    if subject.is_empty() {
        return Err(bad("a new page has a subject, which names its folder"));
    }
    Ok(now
        .policy
        .folder_for(&new.kind, &subject)
        .unwrap_or(subject))
}

/// The path of the one page that `name` means.
pub(crate) fn one(now: &Moment, name: &str) -> Result<String, Error> {
    match now.pages.meant(name).as_slice() {
        [] => Err(no_page(name)),
        [page] => Ok(page.path.clone()),
        several => {
            let paths: Vec<&str> = several.iter().map(|page| page.path.as_str()).collect();
            Err(bad(format!(
                "\"{name}\" is {} pages; name one by its path: {}",
                paths.len(),
                paths.join(", ")
            )))
        }
    }
}

/// A file's name for a page called `title`: its letters without their marks,
/// in lowercase, with a hyphen for all between them.
pub fn slug_of(title: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    let mut slug = String::new();
    for letter in title.to_lowercase().nfkd() {
        if letter.is_ascii_alphanumeric() {
            slug.push(letter);
        } else if !unicode_normalization::char::is_combining_mark(letter)
            && !slug.is_empty()
            && !slug.ends_with('-')
        {
            slug.push('-');
        }
    }
    slug.truncate(LONGEST_SLUG);
    slug.trim_end_matches('-').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_becomes_a_files_name() {
        for (title, slug) in [
            ("Boats: built slow!", "boats-built-slow"),
            ("  Höyläys & Äly ", "hoylays-aly"),
            ("日本", ""),
        ] {
            assert_eq!(slug_of(title), slug);
        }
        assert_eq!(slug_of(&"long ".repeat(40)).len(), 79);
    }
}
