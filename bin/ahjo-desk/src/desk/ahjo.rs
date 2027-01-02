//! Ahjo Desk's own server: one for every desk of a home, each desk at
//! `<server>/<desk>`, which is also where its browser page is. What it is
//! asked and answers is the desk area's contract, turned here into the app's
//! own ask ([`crate::model::Ask`]).
//!
//! It is asked only for what changed since the last read, so what was read
//! is kept here, and on disk ([`keep`]) for when the home cannot be reached.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ahjo_app_kit::Error;
use ahjo_app_kit::connection::{ConnectionEdit, ConnectionList, ConnectionListed};
use ahjo_app_kit::link::http;
use ahjo_app_kit::link::server::refused;
use ahjo_desk_contract as wire;
use ahjo_desk_contract::TypedCommand;
use serde::{Deserialize, Serialize};

use super::{DESK, Listed, Place, Stored, Unread, Untold, WorldGiven, json, same_place};
use crate::model::{self, Ask};

/// The last changes seen of a desk.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    change: i64,
    /// The last to the answers stored there.
    stored: i64,
    /// The server's start they were seen under.
    started: String,
}

/// A desk of a server: the server's address, and the desk's key.
#[derive(Clone, Copy)]
pub struct At<'a> {
    pub server: &'a str,
    pub key: &'a str,
}

impl<'a> At<'a> {
    /// The desk `url` names, if it does: a server's own address has no path.
    pub fn of(url: &'a str) -> Option<At<'a>> {
        let url = url.trim_end_matches('/');
        let start = url.find("://").map_or(0, |at| at + 3);
        let slash = start + url[start..].find('/')?;
        Some(At {
            server: &url[..slash],
            key: &url[slash + 1..],
        })
    }

    fn url(self) -> String {
        format!("{}/{}", self.server, self.key)
    }

    fn desk(self) -> Option<String> {
        Some(self.key.to_owned())
    }

    async fn call<C: TypedCommand>(self, request: &C) -> Result<C::Output, Error> {
        call(self.server, request).await
    }

    /// Every ask of the desk, with what changed since the last read, and the
    /// answers stored on it.
    pub async fn asks(self) -> Result<Vec<Ask>, Unread> {
        let url = self.url();
        let known = (read().get(&url)).map(|desk| (desk.change, desk.started.clone()));
        let (after, started) = known.unzip();
        let asked = wire::AskSync {
            desk: self.desk(),
            after,
            started: started.clone(),
        };
        let listing = wire::StoredList {
            desk: self.desk(),
            askers: false,
        };
        // Read first: one sent since is answered in what is read next.
        let mut stored = self.call(&listing).await.map_err(Unread::from)?;
        let answer = self.call(&asked).await.map_err(Unread::from)?;
        // Whether a stored answer can still be sent follows its ask, which may
        // have changed since.
        let has_changed = |it: &wire::Stored| answer.asks.iter().any(|ask| ask.id == it.id);
        if stored.stored.iter().any(has_changed) {
            stored = self.call(&listing).await.map_err(Unread::from)?;
        }
        let mut all = read();
        let desk = all.entry(url).or_default();
        // Started again, it may keep other records, and these are all of
        // them, unless a read since this one was asked for took them.
        if desk.started != answer.started && desk.started == started.unwrap_or_default() {
            *desk = Desk {
                started: answer.started.clone(),
                ..Desk::default()
            };
        }
        if desk.started == answer.started {
            desk.change = desk.change.max(answer.change);
            answer.asks.into_iter().for_each(|ask| desk.take(ask));
            if desk.stored_change <= stored.change {
                (desk.stored, desk.stored_change) = (stored.stored, stored.change);
            }
        }
        Ok(desk.asks.values().map(shown).collect())
    }

    pub async fn world(self) -> Result<WorldGiven, Error> {
        let asked = wire::DeskList { desk: self.desk() };
        let listed = self.call(&asked).await?;
        let desk = (listed.desks.into_iter().next())
            .ok_or_else(|| DESK.unreadable("list of desks", "it is empty"))?;
        let world = desk.world.unwrap_or_default();
        Ok(WorldGiven {
            name: desk.name,
            bg: world.bg,
            ground: world.ground,
            raised: world.raised,
            line: world.line,
            ink: world.ink,
            text2: world.text2,
            dim: world.dim,
            selection: world.selection,
            light: world.light,
            display: world.display,
            display_weight: world.display_weight.map(|weight| weight as u16),
            reading: world.reading,
            read: world.read.map(|size| size as f32),
            title: world.title.map(|size| size as f32),
            name_size: world.name_size.map(|size| size as f32),
            name_track: world.name_track.map(|track| track as f32),
            name_upper: world.name_upper,
            paintings: world.paintings,
            air: world.air,
        })
    }

    pub async fn done(
        self,
        id: String,
        round: u32,
        comment: String,
        to_tell: bool,
    ) -> Result<(), Error> {
        let asked = wire::AskDone {
            desk: self.desk(),
            id,
            round: round.into(),
            comment,
            via: None,
            to_tell,
        };
        self.call(&asked).await.map(|ask| drop(self.now(ask)))
    }

    /// Sends a file to go with an answer. Its id here is what names it in
    /// the answer, and shows it: its hash, its size and its name.
    pub async fn attach(
        self,
        bytes: Vec<u8>,
        name: Option<String>,
    ) -> Result<model::Attached, Error> {
        DESK.greet(self.server).await?;
        let called = name.clone().unwrap_or_else(|| pasted_name(&bytes).into());
        let path = format!("{}?name={}", wire::ATTACHED_PATH, in_address(&called));
        let body = Some(("application/octet-stream", bytes.as_slice()));
        let within = Duration::from_secs(60);
        let (status, answer) = http::send(self.server, "POST", &path, &[], body, within)
            .await
            .map_err(|e| DESK.no_answer(&e))?;
        if !(200..300).contains(&status) {
            return Err(refused(status, &answer));
        }
        let copied: wire::Copied =
            serde_json::from_slice(&answer).map_err(|e| DESK.unreadable("answer", e))?;
        Ok(model::Attached {
            name,
            id: attached_id(&copied),
            path: String::new(),
        })
    }

    pub async fn tie(self, id: String, session: String) -> Result<Ask, Error> {
        let taken = wire::AskTake {
            desk: self.desk(),
            ids: vec![id.clone()],
            session,
            tmux: None,
        };
        self.call(&taken).await?;
        self.ask(id).await
    }

    pub async fn answer(
        self,
        id: String,
        payload: serde_json::Value,
        stored: i64,
        marks: Option<(&[model::Mark], u64)>,
        to_tell: bool,
    ) -> Result<Ask, Error> {
        let revision = marks.and_then(|(_, revision)| i64::try_from(revision).ok());
        let marks = marks.map(|(marks, _)| wire_marks(marks)).transpose()?;
        let (said, attachments) = said(payload)?;
        let asked = wire::AskAnswer {
            desk: self.desk(),
            id,
            round: said.round,
            revision,
            stored,
            verdict: said.verdict,
            options: said.options,
            comment: said.comment,
            answers: said.answers,
            attachments,
            marks,
            via: None,
            to_tell,
        };
        Ok(self.now(self.call(&asked).await?))
    }

    /// The answers stored on the desk, as last read.
    pub fn stored(self) -> Vec<Stored> {
        let all = read();
        let its = all.get(&self.url()).map(|desk| &desk.stored);
        its.into_iter().flatten().map(kept_answer).collect()
    }

    pub async fn store_answer(
        self,
        id: String,
        payload: serde_json::Value,
        marks: &[model::Mark],
        seen: i64,
    ) -> Result<Stored, Error> {
        let (said, attachments) = said(payload)?;
        let asked = wire::StoredSave {
            desk: self.desk(),
            id,
            round: said.round,
            stored: seen,
            verdict: said.verdict,
            options: said.options,
            comment: said.comment,
            answers: said.answers,
            attachments,
            marks: wire_marks(marks)?,
        };
        let now = self.call(&asked).await?;
        if let Some(desk) = read().get_mut(&self.url()) {
            desk.stored.retain(|it| it.id != now.id);
            desk.stored.push(now.clone());
        }
        Ok(kept_answer(&now))
    }

    /// The stored answer as he was shown it.
    pub fn stored_ref(self, id: &str, change: i64) -> wire::StoredRef {
        wire::StoredRef {
            desk: self.key.to_owned(),
            id: id.to_owned(),
            change,
        }
    }

    pub async fn drop_ask(self, id: String, round: u32, comment: String) -> Result<Ask, Error> {
        let asked = wire::AskEnd {
            desk: self.desk(),
            id,
            how: wire::End::Drop,
            round: Some(round.into()),
            comment,
        };
        Ok(self.now(self.call(&asked).await?))
    }

    pub async fn ask(self, id: String) -> Result<Ask, Error> {
        let desk = self.desk();
        Ok(self.now(self.call(&wire::AskShow { desk, id }).await?))
    }

    /// The asks whose session is to be told of an answer, and the sessions to be told what he wants to discuss with them.
    pub async fn untold(self) -> Result<(Vec<Untold>, Vec<wire::Discussion>), Error> {
        let asked = wire::UntoldList { desk: self.desk() };
        let line = |it: wire::Untold| Untold {
            id: it.id,
            round: u32::try_from(it.round).unwrap_or_default(),
            session: it.session,
            tmux: it.tmux.map(tmux),
            telling: it.telling,
            why: it.why,
            claim: it.claim,
        };
        let listed = self.call(&asked).await?;
        let asks = listed.asks.into_iter().map(line).collect();
        Ok((asks, listed.discussions))
    }

    /// The ask, when this app is the one to tell its session of the answer, and
    /// the claim to end that with.
    pub async fn take_telling(
        self,
        id: String,
        round: u32,
        again: Option<String>,
    ) -> Result<Option<(Ask, String)>, Error> {
        let asked = wire::UntoldTake {
            desk: self.desk(),
            id,
            round: round.into(),
            again,
        };
        let taken = self.call(&asked).await?;
        Ok(taken.ask.map(|ask| (self.now(ask), taken.claim)))
    }

    /// Whether the claim still stood.
    pub async fn end_telling(
        self,
        id: String,
        claim: String,
        outcome: wire::Outcome,
        why: String,
    ) -> Result<bool, Error> {
        let asked = wire::UntoldEnd {
            desk: self.desk(),
            id,
            claim,
            outcome,
            why,
        };
        self.call(&asked).await.map(|it| it.ended)
    }

    /// The changes last read.
    pub fn last_read(self) -> Option<Seen> {
        (read().get(&self.url())).map(|desk| Seen {
            change: desk.change,
            stored: desk.stored_change,
            started: desk.started.clone(),
        })
    }

    /// Waits for a change after `seen`, which then holds it; whether there
    /// was one.
    pub async fn changed(self, seen: &mut Option<Seen>) -> Result<bool, Error> {
        let asked = wire::DeskWait {
            desk: self.desk(),
            after: seen.as_ref().map(|seen| seen.change),
            started: seen.as_ref().map(|seen| seen.started.clone()),
            stored: Some(seen.as_ref().map_or(0, |seen| seen.stored)),
            seconds: None,
        };
        let now = self.call(&asked).await?;
        let now = Some(Seen {
            change: now.change,
            stored: now.stored.unwrap_or_default(),
            started: now.started,
        });
        Ok(std::mem::replace(seen, now.clone()) != now)
    }

    pub fn media_url(self, ask: &str, round: u32, media: &str, small: bool) -> String {
        let Self { server, key } = self;
        let (shown, size) = (wire::SHOWN_PATH, if small { "?small=true" } else { "" });
        format!("{server}{shown}/{key}/{ask}/{round}/{media}{size}")
    }

    pub fn painting_url(self, place: &str) -> String {
        format!(
            "{}{}/{}/{place}",
            self.server,
            wire::PAINTING_PATH,
            self.key
        )
    }

    pub fn attachment_url(self, id: &str) -> String {
        // One that is not this server's is not found there, which says so.
        let (hash, name) = match attached(id) {
            Some(file) => (file.hash, file.name),
            None => (id.to_owned(), String::new()),
        };
        let path = wire::ATTACHED_PATH;
        format!("{}{path}/{hash}?name={}", self.server, in_address(&name))
    }

    /// An ask as a command just left it.
    fn now(self, ask: wire::Ask) -> Ask {
        let now = shown(&ask);
        if let Some(desk) = read().get_mut(&self.url()) {
            desk.take(ask);
        }
        now
    }
}

/// The desks of the server at `server`.
pub async fn desks(server: &str) -> Result<Vec<Listed>, Error> {
    let listed = call(server, &wire::DeskList { desk: None }).await?;
    let desks = listed.desks.into_iter().map(|desk| Listed {
        url: format!("{server}/{}", desk.key),
        name: desk.name,
        repo: desk.repo.unwrap_or_default(),
    });
    Ok(desks.collect())
}

pub async fn connections(server: &str) -> Result<Vec<ConnectionListed>, Error> {
    Ok(call(server, &ConnectionList {}).await?.connections)
}

pub async fn connect(server: &str, change: &ConnectionEdit) -> Result<(), Error> {
    call(server, change).await.map(drop)
}

/// Sends the stored answers `asks`, each to the agent that asked: each ask
/// sent, with its desk's address, and those refused, with why. The desk
/// keeps whom an app is `to_tell`.
pub async fn send_stored(
    server: &str,
    asks: Vec<wire::StoredRef>,
    to_tell: bool,
) -> Result<super::SentStored, Error> {
    let asked = wire::StoredSend {
        asks,
        via: None,
        to_tell,
    };
    let done = call(server, &asked).await?;
    let url = |key: &str| format!("{server}/{key}");
    let now = |it: wire::SentAnswer| {
        let key = it.desk;
        let at = At { server, key: &key };
        (at.url(), at.now(it.ask))
    };
    Ok(super::SentStored {
        sent: done.sent.into_iter().map(now).collect(),
        refused: (done.refused.into_iter())
            .map(|it| (url(&it.desk), it.id, it.why))
            .collect(),
    })
}

pub async fn drop_stored(server: &str, asks: Vec<wire::StoredRef>) -> Result<(), Error> {
    call(server, &wire::StoredDrop { asks }).await.map(drop)
}

/// Shares the stored answers `asks` with `session`, which this app tells.
pub async fn discuss(
    server: &str,
    asks: Vec<wire::StoredRef>,
    session: &str,
    note: &str,
) -> Result<wire::StoredDiscussed, Error> {
    let asked = wire::StoredDiscuss {
        asks,
        session: session.to_owned(),
        note: note.to_owned(),
        tells: true,
    };
    call(server, &asked).await
}

pub async fn take_discussion(server: &str, id: i64) -> Result<Option<String>, Error> {
    Ok(call(server, &wire::DiscussionTake { id }).await?.text)
}

pub async fn drop_discussion(server: &str, id: i64) -> Result<(), Error> {
    call(server, &wire::DiscussionDrop { id }).await.map(drop)
}

/// What he said, with the files that go with it.
fn said(payload: serde_json::Value) -> Result<(Said, Vec<wire::Copied>), Error> {
    let said: Said = serde_json::from_value(payload)
        .map_err(|e| Error::new("bad_answer", format!("the answer: {e}")))?;
    let attachments: Option<Vec<wire::Copied>> =
        said.attachments.iter().map(|id| attached(id)).collect();
    let attachments = attachments.ok_or_else(|| {
        let why = "a file was attached on another desk server: remove it and attach it again";
        Error::new("no_copy", why)
    })?;
    Ok((said, attachments))
}

fn wire_marks(marks: &[model::Mark]) -> Result<Vec<wire::Mark>, Error> {
    let marks = serde_json::to_value(marks).and_then(serde_json::from_value);
    marks.map_err(|e| Error::new("bad_mark", format!("a mark: {e}")))
}

/// What the app has said of an answer ([`crate::answer::payload`]).
#[derive(Deserialize)]
struct Said {
    round: i64,
    verdict: wire::Verdict,
    #[serde(default)]
    options: Vec<String>,
    #[serde(default)]
    comment: String,
    #[serde(default)]
    attachments: Vec<String>,
    #[serde(default)]
    answers: BTreeMap<String, wire::GrillAnswer>,
}

// ---- Reaching it ----

/// Runs the command `C` names on the server at `server`, once it has said
/// it is one this app works with.
async fn call<C: TypedCommand>(server: &str, request: &C) -> Result<C::Output, Error> {
    let said = DESK.greet(server).await?;
    let done = DESK.call(server, &said, request).await;
    done.map_err(|e| of_older(e, &said.version))
}

/// `e` as he can act on it when the server, of release `version`, does not know
/// something this app sends: it did nothing.
fn of_older(e: Error, version: &str) -> Error {
    match e.code == "invalid_argument" && e.message.starts_with("unknown argument") {
        true => Error::new(
            super::OLDER,
            format!(
                "the desk's server runs {version}, older than this app: run ahjo upgrade there"
            ),
        ),
        false => e,
    }
}

// ---- Attached files ----

/// A file's id in an answer being written: all that its answer names it by.
fn attached_id(file: &wire::Copied) -> String {
    format!("{}-{}-{}", file.hash, file.size, file.name)
}

/// What a file attached to an answer being written is called, when its id
/// says so.
pub fn attached_name(id: &str) -> Option<String> {
    attached(id).map(|file| file.name)
}

fn attached(id: &str) -> Option<wire::Copied> {
    let mut parts = id.splitn(3, '-');
    let (hash, size, name) = (parts.next()?, parts.next()?, parts.next()?);
    (hash.len() == 64).then_some(wire::Copied {
        name: name.to_owned(),
        hash: hash.to_owned(),
        size: size.parse().ok()?,
    })
}

/// What a picture pasted without a name is called: its ending says what it is.
fn pasted_name(bytes: &[u8]) -> &'static str {
    match bytes {
        [0xff, 0xd8, ..] => "pasted.jpg",
        [b'G', b'I', b'F', ..] => "pasted.gif",
        [b'R', b'I', b'F', b'F', ..] => "pasted.webp",
        _ => "pasted.png",
    }
}

/// `text` as a part of an address.
fn in_address(text: &str) -> String {
    let one = |byte: u8| match byte {
        b'-' | b'_' | b'.' | b'~' => char::from(byte).to_string(),
        _ if byte.is_ascii_alphanumeric() => char::from(byte).to_string(),
        _ => format!("%{byte:02X}"),
    };
    text.bytes().map(one).collect()
}

// ---- What was read ----

/// A desk as last read.
#[derive(Default)]
struct Desk {
    asks: BTreeMap<(usize, String), wire::Ask>,
    /// The last change those hold.
    change: i64,
    /// The server's start they were read under.
    started: String,
    stored: Vec<wire::Stored>,
    /// The last change to those.
    stored_change: i64,
}

impl Desk {
    /// Takes `ask` unless it is known as it was later.
    fn take(&mut self, ask: wire::Ask) {
        // Q9 stands before Q10.
        let number = (ask.id.len(), ask.id.clone());
        let known = self.asks.get(&number);
        if known.is_none_or(|known| known.revision <= ask.revision) {
            self.asks.insert(number, ask);
        }
    }
}

/// Every desk that was read, by its address.
fn read() -> MutexGuard<'static, HashMap<String, Desk>> {
    static READ: LazyLock<Mutex<HashMap<String, Desk>>> = LazyLock::new(Mutex::default);
    READ.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A desk as it was last read, on disk.
#[derive(Serialize, Deserialize)]
struct Kept<A> {
    place: Place,
    change: i64,
    asks: A,
    #[serde(default)]
    stored: Vec<wire::Stored>,
}

/// A desk kept on disk: where it is, its asks and the answers stored on it.
pub type KeptDesk = (Place, Vec<Ask>, Vec<Stored>);

fn kept_at(folder: &Path, url: &str) -> PathBuf {
    let plain = |c: char| {
        if c.is_ascii_alphanumeric() || "-_.".contains(c) {
            c
        } else {
            '+'
        }
    };
    folder.join(format!(
        "{}.json",
        url.chars().map(plain).collect::<String>()
    ))
}

/// The changes each kept file holds, and its server's start. Held while one is
/// written: of two that keep one desk, the later finds that the first did.
/// Taken before [`read`].
fn written() -> MutexGuard<'static, BTreeMap<PathBuf, (String, i64, i64)>> {
    static WRITTEN: Mutex<BTreeMap<PathBuf, (String, i64, i64)>> = Mutex::new(BTreeMap::new());
    WRITTEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Keeps what was last read of `place` in `folder`, unless that is what it
/// holds.
pub fn keep(folder: &Path, place: &Place) -> Result<(), Error> {
    let mut written = written();
    let file = kept_at(folder, &place.url);
    let (text, change) = {
        let all = read();
        let Some(desk) = all.get(&place.url) else {
            return Ok(());
        };
        let change = (desk.started.clone(), desk.change, desk.stored_change);
        if written.get(&file) == Some(&change) {
            return Ok(());
        }
        let kept = Kept {
            place: place.clone(),
            change: desk.change,
            asks: desk.asks.values().collect::<Vec<_>>(),
            stored: desk.stored.clone(),
        };
        (json(&kept), change)
    };
    super::write_drafts(&file, &text)?;
    written.insert(file, change);
    Ok(())
}

/// Drops what is kept of `place` in `folder`: its server says there is no
/// such desk.
pub fn forget(folder: &Path, place: &Place) {
    let file = kept_at(folder, &place.url);
    let mut written = written();
    written.remove(&file);
    read().remove(&place.url);
    if let Err(e) = std::fs::remove_file(&file)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("{} stays: {e}", file.display());
    }
}

/// The desks of `place` kept in `folder`: itself, or each of its server's
/// when it names that.
pub fn kept(folder: &Path, place: &Place) -> Vec<KeptDesk> {
    let Ok(files) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let is_its = |url: &str| match At::of(&place.url) {
        Some(_) => same_place(url, &place.url),
        None => At::of(url).is_some_and(|at| same_place(at.server, &place.url)),
    };
    let mut found: Vec<KeptDesk> = files
        .filter_map(|file| Some(file.ok()?.path()))
        .filter(|path| path.extension().is_some_and(|end| end == "json"))
        .filter_map(|path| {
            let read = std::fs::read(&path).map_err(|e| e.to_string());
            let kept = read.and_then(|text| {
                serde_json::from_slice::<Kept<Vec<wire::Ask>>>(&text).map_err(|e| e.to_string())
            });
            // Only a copy: the desk is read anew once it answers.
            kept.map_err(|e| log::warn!("{} does not read: {e}", path.display()))
                .ok()
        })
        .filter(|kept| is_its(&kept.place.url))
        .map(|kept| {
            let stored = kept.stored.iter().map(kept_answer).collect();
            (kept.place, kept.asks.iter().map(shown).collect(), stored)
        })
        .collect();
    found.sort_by(|a, b| a.0.url.cmp(&b.0.url));
    found
}

// ---- An ask as the app has it ----

fn shown(ask: &wire::Ask) -> Ask {
    let mut now = round(ask, &ask.now);
    now.history = ask.history.iter().map(|old| round(ask, old)).collect();
    now.revision = u64::try_from(ask.revision).unwrap_or_default();
    let links = ask.links.clone().unwrap_or_default();
    now.links = [
        ("in", links.from),
        ("out", links.to),
        ("guide", links.guide),
    ]
    .into_iter()
    .filter_map(|(name, at)| Some((name.to_owned(), at?)))
    .collect();
    now
}

fn tmux(tmux: wire::Tmux) -> model::Tmux {
    model::Tmux {
        id: tmux.id,
        created: tmux.created,
    }
}

fn round(ask: &wire::Ask, round: &wire::Round) -> Ask {
    let posted = round.posted.clone();
    let notice = posted.notice;
    let mut now = Ask {
        id: ask.id.clone(),
        bead: ask.bead.clone(),
        kind: posted.kind,
        title: posted.title,
        question: posted.question,
        recommend: posted.recommend,
        project: posted.project,
        asked_by: posted.asked_by,
        session: posted.session.unwrap_or_default(),
        tmux: posted.tmux.map(tmux),
        status: round.status.word().to_owned(),
        media: posted.media.into_iter().map(media).collect(),
        options: posted.options.into_iter().map(choice).collect(),
        questions: posted.questions.into_iter().map(question).collect(),
        doc: posted.doc.map(|doc| model::Doc {
            name: doc.name,
            text: doc.text,
        }),
        folder: posted.folder,
        check: round.check.clone().map(|check| model::Check {
            running: check.running,
            ok: check.ok,
            summary: check.summary,
            lines: (check.lines.into_iter())
                .map(|line| model::CheckLine {
                    ok: line.ok,
                    text: line.text,
                })
                .collect(),
        }),
        answer: round.answer.clone().map(answer),
        dropped: round.dropped.clone().map(|dropped| model::Dropped {
            at: dropped.at,
            comment: dropped.comment,
        }),
        comments: (round.comments.iter().cloned())
            .map(|said| model::Comment {
                is_user: said.is_user,
                author: said.author,
                text: said.text,
                at: said.at,
            })
            .collect(),
        marks: round.marks.iter().map(mark).collect(),
        replies: (posted.replies.into_iter())
            .map(|reply| model::Reply {
                was: mark(&reply.was),
                mark: reply.mark,
                text: reply.text,
                done: reply.done,
                media: reply.media,
            })
            .collect(),
        compare: posted.compare.map(compare),
        round: u32::try_from(round.round).unwrap_or(1),
        created_at: round.created_at.clone(),
        updated_at: round.updated_at.clone(),
        ..Ask::default()
    };
    if let Some(notice) = notice {
        now.ending = notice.ending.word().to_owned();
        now.outcome = notice.outcome;
        now.evidence = notice.evidence;
        now.retro = notice.retro;
        now.follows = notice.follows;
    }
    now
}

fn media(it: wire::Media) -> model::Media {
    // A clip may be shown as another file than was posted.
    let path = it
        .files
        .into_iter()
        .next()
        .map_or(it.path, |file| file.name);
    model::Media {
        id: it.id,
        path,
        caption: it.caption.unwrap_or_default(),
    }
}

fn choice(it: wire::Choice) -> model::Choice {
    model::Choice {
        name: it.name,
        why: it.why,
        media: it.media.into_iter().map(media).collect(),
    }
}

fn question(it: wire::Question) -> model::Question {
    model::Question {
        id: it.id,
        title: it.title,
        question: it.question,
        recommend: it.recommend,
        media: it.media.into_iter().map(media).collect(),
        options: it.options.into_iter().map(choice).collect(),
        was: it.was,
        compare: it.compare.map(compare),
    }
}

fn compare(it: wire::Compare) -> model::Compare {
    match it {
        wire::Compare::Swipe => model::Compare::Swipe,
        wire::Compare::Fade => model::Compare::Fade,
        wire::Compare::Side => model::Compare::Side,
    }
}

fn is_picture(name: &str) -> bool {
    let path = name.to_owned();
    let file = model::Media {
        path,
        ..Default::default()
    };
    file.kind() == model::MediaKind::Image
}

/// One format, which both keep marks in.
fn mark(it: &wire::Mark) -> model::Mark {
    let mark = serde_json::to_value(it).and_then(serde_json::from_value);
    mark.expect("a desk's mark reads as the app's")
}

fn kept_answer(it: &wire::Stored) -> Stored {
    Stored {
        id: it.id.clone(),
        round: u32::try_from(it.round).unwrap_or(1),
        change: it.change,
        answer: answer(it.answer.clone()),
        marks: it.marks.iter().map(mark).collect(),
        refused: it.refused.clone(),
    }
}

fn answer(it: wire::Answer) -> model::Answer {
    let verdict = serde_json::to_value(it.verdict).ok();
    let verdict = verdict.and_then(|word| word.as_str().map(str::to_owned));
    let answers = it.answers.into_iter().map(|(id, said)| {
        let said = model::GrillAnswer {
            pick: said.pick,
            comment: said.comment,
            rec: said.rec,
        };
        (id, said)
    });
    model::Answer {
        verdict: verdict.unwrap_or_default(),
        options: it.options,
        comment: it.comment,
        answers: answers.collect(),
        at: it.at,
        via: it.via,
        attachments: (it.attachments.iter())
            .map(|file| model::Attached {
                id: attached_id(file),
                // A picture is shown, any other file named.
                name: (!is_picture(&file.name)).then(|| file.name.clone()),
                path: String::new(),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_with_a_path_is_a_desk_of_a_server() {
        let at = At::of("http://home:7320/korpi/").unwrap();
        assert_eq!((at.server, at.key), ("http://home:7320", "korpi"));
        for url in ["http://home:8774", "http://home:8774/", "home:8774"] {
            assert!(At::of(url).is_none(), "{url}");
        }
    }

    /// Else a chat's answer would look like one he sent in the app.
    #[test]
    fn an_answer_keeps_what_it_was_given_on() {
        let given = serde_json::json!({ "by": "Robin", "via": "ChatGPT", "verdict": "accept",
            "options": [], "comment": "",
            "at": "2026-12-25T10:00:00Z" });
        let read = answer(serde_json::from_value(given).unwrap());
        assert_eq!(read.via.as_deref(), Some("ChatGPT"));
    }

    /// A server from before `again` forgets a telling as it gives it, and would
    /// lose one that then fails: it has to refuse to (ahjo-5rhb).
    #[test]
    fn an_older_server_refuses_to_give_a_telling() {
        let asked = wire::UntoldTake {
            desk: None,
            id: "L1".into(),
            round: 1,
            again: None,
        };
        let sent = serde_json::to_value(&asked).unwrap();
        assert!(sent.as_object().unwrap().contains_key("again"), "{sent}");
        let said = "unknown arguments: again; accepted fields: desk, id, round";
        let e = of_older(Error::new("invalid_argument", said), "1.0.0");
        assert_eq!(e.code, super::super::OLDER);
        assert!(e.message.contains("run ahjo upgrade"), "{}", e.message);
    }

    #[test]
    fn an_attached_file_is_named_whole_by_its_id() {
        let file = wire::Copied {
            name: "a plan - v2.txt".into(),
            hash: "0f".repeat(32),
            size: 12,
        };
        let id = attached_id(&file);
        assert_eq!(attached(&id), Some(file));
        assert_eq!(attached("pasted-1.png"), None, "another server's");
        let at = At::of("http://h:1/k").unwrap();
        assert!(
            at.attachment_url(&id)
                .ends_with("?name=a%20plan%20-%20v2.txt")
        );
    }

    #[test]
    fn a_desk_that_was_forgotten_and_is_back_is_kept_again() {
        let dir = std::env::temp_dir().join(format!("ahjo-desk-forgotten-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let place = Place::parse("Lamps=http://forgotten:1/lamps");
        let is_read = || {
            let desk = Desk {
                change: 4,
                started: "a".into(),
                ..Desk::default()
            };
            read().insert(place.url.clone(), desk);
            keep(&dir, &place).unwrap();
        };
        is_read();
        assert!(kept_at(&dir, &place.url).exists());
        forget(&dir, &place);
        assert!(!kept_at(&dir, &place.url).exists());
        // The same start and change as the file that went.
        is_read();
        assert!(kept_at(&dir, &place.url).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
