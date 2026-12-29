//! Passing on what happens on the desk: to an ask's Bead with `bd`, to a
//! brain with `brain`, and to whoever watches the file `last-answer`.
//! Nothing here holds up or undoes the record it comes from.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ahjo_core::Error;
use ahjo_desk_contract::{Target, Undelivered};
use ahjo_desk_engine::{Delivery, Store, page};
use ahjo_node_kit::product::BRAIN;
use ahjo_node_kit::{connection, program};
use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use regex::Regex;
use tokio::process::Command;

use crate::blocking;
use crate::settings::{BrainSection, Settings};

/// The file in the data folder that is replaced after each answer. It only
/// says "look": what was answered is read from the desk.
const LAST_ANSWER: &str = "last-answer";
/// How long after a failed read of a Beads store it is read once more.
const A_MOMENT: Duration = Duration::from_millis(500);
/// How long `bd` and `brain` may take.
const BD: Duration = Duration::from_secs(30);
const PAGE: Duration = Duration::from_secs(120);
/// How long whoever asks for a delivery waits for it.
const NOW: Duration = Duration::from_secs(90);
/// How soon to go on when the records or the file could not be used.
const AGAIN: Duration = Duration::from_secs(10);

/// What to do next.
enum Next {
    Deliver(Box<Delivery>),
    /// Nothing until then, in milliseconds since 1970, if at all.
    At(Option<i64>),
}

pub(crate) struct Deliveries {
    pub store: Arc<Store>,
    pub settings: Arc<Settings>,
    /// The server's data folder.
    pub data: PathBuf,
    /// The Beads that were found, with their stores: `bd` takes half a
    /// second to say so again.
    found: Mutex<HashSet<(PathBuf, String)>>,
    /// What needs the user, a line each: what is parked, and the file.
    parked: Mutex<Vec<String>>,
    /// Held from reading what is parked until it is kept, so that an older
    /// reading never replaces a newer one.
    seeing: tokio::sync::Mutex<()>,
    unwritten: Mutex<Option<String>>,
}

impl Deliveries {
    pub fn new(store: Arc<Store>, settings: Arc<Settings>, data: PathBuf) -> Deliveries {
        Deliveries {
            store,
            settings,
            data,
            found: Mutex::default(),
            parked: Mutex::default(),
            seeing: tokio::sync::Mutex::default(),
            unwritten: Mutex::default(),
        }
    }

    pub fn needs(&self) -> Vec<String> {
        let mut needs = held(&self.parked).clone();
        needs.extend(held(&self.unwritten).clone());
        needs
    }

    /// Passes on to `to` what comes, as long as it is polled: one thing at a
    /// time in each place, so that none is told of two changes at once, and
    /// a place that does not answer holds up no other.
    pub async fn keep_delivering(self: Arc<Self>, to: Target) {
        let mut changes = self.store.changes();
        let mut going = FuturesUnordered::new();
        let mut busy = HashSet::new();
        loop {
            changes.borrow_and_update();
            let now = now();
            let wait = match self.due(to, now, &busy).await {
                Ok(Next::Deliver(it)) => {
                    let place = place(&self.settings, to, &it.desk, &it.ask.bead);
                    busy.insert(place.clone());
                    let this = &self;
                    going.push(async move {
                        this.deliver(*it).await;
                        place
                    });
                    continue;
                }
                Ok(Next::At(due)) => {
                    due.map(|due| Duration::from_millis(due.saturating_sub(now).unsigned_abs()))
                }
                Err(error) => {
                    eprintln!("desk: deliveries: {}", error.message);
                    Some(AGAIN)
                }
            };
            let due = async {
                match wait {
                    Some(wait) => tokio::time::sleep(wait).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                () = due => {}
                Some(place) = going.next() => {
                    busy.remove(&place);
                }
                changed = changes.changed() => if changed.is_err() {
                    return;
                },
            }
        }
    }

    /// What is due where nothing is being delivered, else when to look.
    async fn due(&self, to: Target, now: i64, busy: &HashSet<PathBuf>) -> Result<Next, Error> {
        let (store, settings, busy) = (self.store.clone(), self.settings.clone(), busy.clone());
        blocking(move || {
            let is_free =
                |desk: &str, bead: &str| !busy.contains(&place(&settings, to, desk, bead));
            Ok(match store.due(to, now, is_free)? {
                Some(it) => Next::Deliver(Box::new(it)),
                None => Next::At(store.next_due(to, now)?),
            })
        })
        .await
    }

    /// Passes it on, or puts it off.
    async fn deliver(&self, it: Delivery) {
        let arrived = match it.to {
            Target::Bead => self.tell_bead(&it).await,
            Target::Brain => self.write_page(&it).await,
        };
        let store = self.store.clone();
        let settled = blocking(move || match arrived {
            Ok(()) => store.delivered(&it),
            Err(why) => store.put_off(&it, now(), &why),
        });
        if let Err(error) = settled.await {
            eprintln!("desk: deliveries: {}", error.message);
            // It is still due, and not at once.
            tokio::time::sleep(AGAIN).await;
        }
    }

    /// What is left of those that are `meant`, once each was tried, or after
    /// a while: the rest goes on by itself. `needs` agrees with it by then.
    pub async fn left(
        &self,
        desk: String,
        meant: impl Fn(&Undelivered) -> bool,
    ) -> Result<Vec<Undelivered>, Error> {
        let left = self.once_tried(desk, meant).await?;
        self.see_parked().await?;
        Ok(left)
    }

    async fn once_tried(
        &self,
        desk: String,
        meant: impl Fn(&Undelivered) -> bool,
    ) -> Result<Vec<Undelivered>, Error> {
        let mut changes = self.store.changes();
        let until = tokio::time::Instant::now() + NOW;
        loop {
            changes.borrow_and_update();
            let (store, desk) = (self.store.clone(), desk.clone());
            let mut left = blocking(move || store.undelivered(Some(&desk))).await?;
            left.retain(&meant);
            if left.iter().all(|it| it.tries > 0) {
                return Ok(left);
            }
            match tokio::time::timeout_at(until, changes.changed()).await {
                Ok(Ok(())) => {}
                _ => return Ok(left),
            }
        }
    }

    /// Keeps `needs` as the records are, whoever changes them: one that is
    /// tried again, or a page replaced by a newer, is parked no more.
    pub async fn keep_seeing_parked(self: Arc<Self>) {
        let mut changes = self.store.changes();
        loop {
            changes.borrow_and_update();
            let seen = self.see_parked().await;
            if let Err(error) = &seen {
                eprintln!("desk: deliveries: {}", error.message);
            }
            tokio::select! {
                () = tokio::time::sleep(AGAIN), if seen.is_err() => {}
                changed = changes.changed() => if changed.is_err() {
                    return;
                },
            }
        }
    }

    /// Keeps what `needs` says of the parked ones: at once, for a command
    /// that must agree with it when it answers.
    pub async fn see_parked(&self) -> Result<(), Error> {
        let _seeing = self.seeing.lock().await;
        let store = self.store.clone();
        let mut parked = blocking(move || store.undelivered(None)).await?;
        parked.retain(|it| it.parked);
        let line =
            |it| format!("not delivered, and no longer tried: {it}; desk sync tries it again");
        *held(&self.parked) = parked.iter().map(line).collect();
        Ok(())
    }

    /// Adds the comment, once, and sets what is open on the Bead.
    async fn tell_bead(&self, it: &Delivery) -> Result<(), String> {
        let (bead, id) = (it.ask.bead.as_str(), it.ask.id.as_str());
        let folder = self.settings.store_of(&it.desk, bead);
        let folder = folder.ok_or_else(|| no_store(bead))?;
        let bd = |args: Vec<String>| bd(folder.clone(), args);
        let words = |words: &[&str]| words.iter().map(|word| (*word).to_owned()).collect();
        if !it.text.is_empty() {
            let marker = format!("[desk:{id}:{}]", it.change);
            let said = bd(words(&["comments", bead, "--json"])).await?;
            if !said.contains(&marker) {
                // Before the comment, which says that both are done: an agent
                // may have taken the Bead up by the time this is tried again.
                if it.reopen {
                    bd(words(&["update", bead, "--status", "open"])).await?;
                    self.store.reopened(it).map_err(|error| error.message)?;
                }
                let file = format!("{} {marker}", it.text);
                let file = blocking(move || in_a_file(&file)).await;
                let file = file.map_err(|error| error.message)?;
                let path = file.path().to_string_lossy().into_owned();
                bd(words(&["comments", "add", bead, "-f", &path])).await?;
            }
        }
        let (store, name) = (self.store.clone(), bead.to_owned());
        let is_waited_for = blocking(move || store.is_waited_for(&name)).await;
        let is_waited_for = is_waited_for.map_err(|error| error.message)?;
        // As it is now: another change may have come since.
        let (store, desk, name) = (self.store.clone(), it.desk.clone(), id.to_owned());
        let ask = blocking(move || store.ask(&desk, &name)).await;
        let ask = ask.map_err(|error| error.message)?;
        let is_open = ask.now.status == ahjo_desk_contract::Status::Open;
        let own = match ask.now.posted.is_notice() {
            true => format!("notice-{id}"),
            false => format!("ask-{id}"),
        };
        let flag = |on| if on { "--add-label" } else { "--remove-label" };
        let needs = label(&self.settings.user);
        bd(words(&[
            "update",
            bead,
            flag(is_waited_for),
            &needs,
            flag(is_open),
            &own,
        ]))
        .await
        .map(drop)
    }

    /// Writes the ask's page in the brain and commits it.
    async fn write_page(&self, it: &Delivery) -> Result<(), String> {
        let id = &it.ask.id;
        let Some((section, about)) = self.settings.brain_of(&it.desk) else {
            return Err("this desk names no brain folder now".into());
        };
        let Some(text) = page(&it.ask, &about) else {
            return Ok(());
        };
        let text = match &section.redact {
            Some(rules) => redacted(&text, rules)?,
            None => text,
        };
        let folder = section.folder.trim_end_matches('/');
        let last = folder.rsplit('/').next().unwrap_or(folder);
        let path = format!("{folder}/desk-{last}-{}.md", id.to_lowercase());
        let user = &self.settings.user;
        // The ask may have a newer round, which nobody has answered.
        let answered = it.ask.rounds().find(|round| round.answer.is_some());
        let number = answered.unwrap_or(&it.ask.now).round;
        let message = format!("desk: {user}'s answers, {id} round {number}");
        let Some(root) = &section.root else {
            return self.write_to_connected(&path, &message, &text).await;
        };
        // A brain without Ahjo Brain's server: its file, then its commit.
        let file = root.join(&path);
        blocking(move || replaced(&file, &text))
            .await
            .map_err(|error| error.message)?;
        let (name, args) = section
            .commit
            .split_first()
            .ok_or("commit names no program")?;
        let mut commit = Command::new(name);
        commit.args(args).args(["-m", &message, &path]);
        commit.env("BRAIN_ROOT", root).current_dir(root);
        ran(commit, name, b"", PAGE).await.map(drop)
    }

    async fn write_to_connected(
        &self,
        path: &str,
        message: &str,
        text: &str,
    ) -> Result<(), String> {
        let data = self.data.clone();
        let brain = blocking(move || connection::peer(&data, BRAIN)).await;
        let brain = brain.map_err(|error| error.message)?;
        let brain = brain.ok_or("no Ahjo Brain is connected to this desk, or it is turned off")?;
        let mut write = Command::new("brain");
        write.args(["write", path, "-m", message, "--new", "--replace"]);
        write
            .env("AHJO_BRAIN", &brain.name)
            .env_remove("BRAIN_ROOT");
        ran(write, "brain", text.as_bytes(), PAGE).await.map(drop)
    }

    /// Replaces the file that says there is an answer, after each, and now
    /// if the server ended before it could.
    pub async fn keep_saying_answered(self: Arc<Self>) {
        let mut changes = self.store.changes();
        loop {
            changes.borrow_and_update();
            let (store, file) = (self.store.clone(), self.data.join(LAST_ANSWER));
            let said = blocking(move || match store.last_answer()? {
                Some(last) => replaced(&file, &format!("{last}\n")),
                None => Ok(()),
            });
            let failed = said.await.err().map(|error| error.message);
            let is_written = failed.is_none();
            *held(&self.unwritten) = failed;
            tokio::select! {
                () = tokio::time::sleep(AGAIN), if !is_written => {}
                changed = changes.changed() => if changed.is_err() {
                    return;
                },
            }
        }
    }

    /// Refuses a Bead that the desk could not tell of an answer.
    pub async fn check_bead(&self, desk: &str, bead: &str) -> Result<(), Error> {
        if !self.settings.tells_beads(desk) {
            return Ok(());
        }
        let refused = |why: String| Error::new("unknown_bead", why);
        let Some(folder) = self.settings.store_of(desk, bead) else {
            return Err(refused(format!("{}; nothing was posted", no_store(bead))));
        };
        let its = (folder.clone(), bead.to_owned());
        if held(&self.found).contains(&its) {
            return Ok(());
        }
        let shown = folder.display().to_string();
        let show = || {
            let args = ["show", bead, "--json"].map(str::to_owned).to_vec();
            bd(folder.clone(), args)
        };
        let is_missing = |why: &str| why.contains("no issue found");
        let began = Instant::now();
        let mut found = show().await;
        // A store another agent is writing to is there a moment later. One
        // that is slow to say so is not asked twice: whoever posts waits.
        if (found.as_ref()).is_err_and(|why| !is_missing(why)) && began.elapsed() < BD / 2 {
            tokio::time::sleep(A_MOMENT).await;
            found = show().await;
        }
        found.map_err(|why| match is_missing(&why) {
            true => refused(format!(
                "{bead} is not in the Beads store at {shown}, so an answer could not reach it; \
                 nothing was posted. If it lives in another project's store, add that store to \
                 the desk's stores (prefix = \"its folder\"). {why}"
            )),
            false => Error::new(
                "beads_unread",
                format!(
                    "The Beads store at {shown} could not be read, so whether it holds {bead} is \
                     not known; nothing was posted. Post it again. {why}"
                ),
            ),
        })?;
        held(&self.found).insert(its);
        Ok(())
    }
}

/// Where it is passed on to: a Beads store, or a brain.
fn place(settings: &Settings, to: Target, desk: &str, bead: &str) -> PathBuf {
    let place = match to {
        Target::Bead => settings.store_of(desk, bead),
        Target::Brain => settings
            .brain_of(desk)
            .and_then(|(brain, _)| brain.root.clone()),
    };
    place.unwrap_or_default()
}

fn no_store(bead: &str) -> String {
    format!("no Beads store of this desk holds {bead}")
}

/// The label of a Bead the user has something to answer on.
fn label(user: &str) -> String {
    let of = |c: char| if c.is_alphanumeric() { c } else { '-' };
    let name: String = user.trim().to_lowercase().chars().map(of).collect();
    format!("needs-{name}")
}

pub(crate) async fn bd(folder: PathBuf, args: Vec<String>) -> Result<String, String> {
    if !folder.is_dir() {
        return Err(format!("{} is not there", folder.display()));
    }
    let mut command = Command::new("bd");
    command.args(args).current_dir(folder);
    ran(command, "bd", b"", BD).await
}

/// What a program that must succeed said.
async fn ran(
    command: Command,
    name: &str,
    input: &[u8],
    within: Duration,
) -> Result<String, String> {
    let ran = program::run(command, name, input, within).await?;
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
    if ran.status.success() {
        return Ok(text(&ran.said));
    }
    let why = [text(&ran.complained), text(&ran.said)];
    let why = why.into_iter().find(|why| !why.is_empty());
    let why = why.unwrap_or_else(|| ran.status.to_string());
    // Enough to see what is wrong: it is kept, and shown on one line.
    let why: String = ahjo_desk_contract::one_line(&why)
        .chars()
        .take(500)
        .collect();
    Err(format!("{name} failed: {why}"))
}

/// `text` without what must not reach the brain: the file `rules` holds one
/// regular expression a line, and `#` starts a comment.
fn redacted(text: &str, rules: &Path) -> Result<String, String> {
    let shown = rules.display();
    let rules = std::fs::read_to_string(rules).map_err(|error| format!("{shown}: {error}"))?;
    let mut text = text.to_owned();
    for rule in rules.lines().map(str::trim) {
        if !rule.is_empty() && !rule.starts_with('#') {
            // Not which one: it may say what is to be hidden.
            let rule = Regex::new(rule)
                .map_err(|_| format!("{shown} has a line that is no regular expression"))?;
            text = rule.replace_all(&text, "[redacted]").into_owned();
        }
    }
    Ok(text)
}

fn in_a_file(text: &str) -> Result<tempfile::NamedTempFile, Error> {
    use std::io::Write;
    let file = tempfile::NamedTempFile::new();
    file.and_then(|mut file| file.write_all(text.as_bytes()).map(|()| file))
        .map_err(failed)
}

/// Has `file` hold `text`, whole, if it does not already.
fn replaced(file: &Path, text: &str) -> Result<(), Error> {
    use std::io::Write;
    if std::fs::read(file).is_ok_and(|now| now == text.as_bytes()) {
        return Ok(());
    }
    let folder = file.parent().unwrap_or(Path::new("."));
    let said =
        |error: std::io::Error| Error::new("not_delivered", format!("{}: {error}", file.display()));
    std::fs::create_dir_all(folder).map_err(said)?;
    let mut part = tempfile::NamedTempFile::new_in(folder).map_err(said)?;
    part.write_all(text.as_bytes()).map_err(said)?;
    // Others read it: a page is a file like the rest of its folder.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let open = std::fs::Permissions::from_mode(0o644);
        part.as_file().set_permissions(open).map_err(said)?;
    }
    part.persist(file).map_err(|error| said(error.error))?;
    Ok(())
}

fn failed(error: std::io::Error) -> Error {
    Error::new("not_delivered", error.to_string())
}

/// Milliseconds since 1970.
pub(crate) fn now() -> i64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.map_or(0, |since| {
        i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
    })
}

fn held<T>(lock: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether a desk's section of the instance's file can be used.
pub(crate) fn check(section: &BrainSection) -> Result<(), String> {
    let is_inside = |part: &str| !matches!(part, "" | "." | "..");
    let folder = section.folder.trim_end_matches('/');
    if !folder.split('/').all(is_inside) {
        return Err("brain.folder is a folder in the brain, such as \"evidence/desk\"".into());
    }
    if section.commit.first().is_none_or(String::is_empty) {
        return Err("brain.commit is the program that commits a page, and its words".into());
    }
    Ok(())
}
