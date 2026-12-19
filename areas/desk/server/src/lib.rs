//! The desk area of Ahjo Desk's server: the contract's commands over the
//! records (`engine/desk`). Its section of the instance's file:
//!
//! ```toml
//! [desk]
//! user = "Robin"                   # whose answers these are; else "User"
//! url = "https://desk.example/"    # where the user opens it; else its address
//! media = "/mnt/big/desk"          # keeps the copies of what was shown, such as on
//!                                  # another drive; it must be there. Else with the rest
//!
//! [desk.desks.lamps]               # one for each project with a desk
//! name = "Lamps"                   # else its key
//! prefix = "L"                     # its asks are L1, L2, ...: kept for good
//! first = 1                        # the first one's number
//! repo = "~/lamps"                 # a command run in here means this desk,
//! work = "~/lamps-work"            # and in here
//! stores = { oil = "~/oil" }       # projects without a desk that ask on it, by
//!                                  # the prefix of their issues
//! sources = ["VISION.md", "docs"]  # in repo: read with [desk.check.sources]
//! unlisted = false                 # true: only who names the desk is told of it
//!
//! [desk.desks.lamps.hands]         # it takes hands jobs, in folders in work
//! check = ["python3", "tools/check.py"]  # run in repo with the job's folder and
//!                                  # --json; its last line: {"ok": false,
//!                                  # "summary": "...", "lines": [{"ok", "text"}]}
//! files = "https://files.example/?path="  # opens a folder, its path added
//! guide = "https://lamps.example/guide"
//!
//! [desk.desks.lamps.world]         # what the app wears around its asks
//! ground = "#101820"               # with raised, line, ink and dim; the rest of
//! paintings = { stage = "art/stage.jpg" }  # them in the contract's World
//!
//! [desk.check.wording]             # an agent reads an ask before it is posted
//! agent = "claude"                 # or "codex": the user's own, where `desk` runs
//! model = "haiku"                  # and effort = "low": else the agent's own
//! seconds = 300                    # how long it may take
//! files = ["rules/asking.md"]      # the rules it judges by
//!
//! [desk.check.sources]             # and finds what is already written about it
//! agent = "claude"
//! files = ["~/handbook"]           # a folder is the .md files in it
//! ```
//!
//! Nothing is checked unless the file has one of the two.
//!
//! A file that lists no desks has one, `desk`, whose asks are Q1, Q2, ...

mod check;
mod drawn;
mod job;
mod media;
mod settings;
mod wire;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ahjo_core::Error;
use ahjo_desk_contract::{
    Ask, AskAnswer, AskCheck, AskComment, AskCreate, AskCreated, AskDone, AskDraw, AskDrawn,
    AskEnd, AskList, AskMark, AskSearch, AskShow, AskTake, AskWait, AsksFound, AsksListed,
    AsksTaken, DeskFind, DeskFound, DeskList, DesksListed, InboxList, InboxListed, InboxMarkSeen,
    InboxSeen, LONGEST_WAIT, MediaCheck, MediaMissing, NAMES, Status, Verdict,
};
pub use ahjo_desk_engine::hash;
use ahjo_desk_engine::{Copies, DraftAnswer, Store};
use ahjo_node_kit::{Area, BoxFuture, Built, Command, Effect, Listing, Setup};
use axum::Router;
use axum::http::StatusCode;
use tokio::sync::Notify;
use tokio::task::JoinSet;

use media::Media;
use settings::Settings;

/// Its section of the instance's file, and its name.
pub const SECTION: &str = "desk";

pub const LISTING: Listing = Listing {
    name: SECTION,
    kinds: &[],
    commands: NAMES,
    build: &build,
};

struct Desk {
    store: Arc<Store>,
    settings: Arc<Settings>,
    /// Ends in `/`.
    url: String,
    media: Arc<Media>,
    /// Where its marked pictures are kept, which may be emptied.
    drawn: PathBuf,
    /// The checks of hands jobs that run, and the moving of copies.
    tasks: Arc<Mutex<JoinSet<()>>>,
    /// Held by the one check that may run in a folder.
    turns: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
}

/// Waits until an ask has a later round than `round`.
async fn replaced(store: &Arc<Store>, desk: &str, id: &str, round: i64) {
    let mut changes = store.changes();
    loop {
        let (store, desk, id) = (store.clone(), desk.to_owned(), id.to_owned());
        let ask = blocking(move || store.ask(&desk, &id)).await;
        if ask.is_ok_and(|ask| ask.now.round != round) {
            return;
        }
        if changes.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

/// How many asks a search gives when it does not say.
const FOUND: usize = 20;

fn build(setup: &Setup) -> anyhow::Result<Built> {
    let settings = Settings::read(&setup.config)?;
    let mut url = settings
        .url
        .clone()
        .unwrap_or_else(|| format!("http://{}", setup.address));
    if !url.ends_with('/') {
        url.push('/');
    }
    let store = Arc::new(Store::open(&setup.dir, settings.desks())?);
    let media = Arc::new(Media {
        store: store.clone(),
        copies: Arc::new(Copies::open(&setup.dir, settings.media.clone())?),
        small: setup.dir.join("small"),
        came: Notify::default(),
        waiting: Mutex::default(),
    });
    let mut tasks = JoinSet::new();
    if settings.media.is_some() {
        tasks.spawn(media.clone().keep_moving());
    }
    Built::now(Desk {
        store,
        media,
        settings: Arc::new(settings),
        url,
        drawn: setup.dir.join("drawn"),
        tasks: Arc::new(Mutex::new(tasks)),
        turns: Arc::default(),
    })
}

impl Area for Desk {
    fn routes(&self) -> Router {
        media::routes(self.media.clone())
    }

    fn needs(&self) -> Vec<String> {
        self.media.needs()
    }

    fn commands(&self) -> Vec<Command> {
        let url = self.url.clone();
        let media = self.media.clone();
        vec![
            self.find(),
            self.desk_list(),
            self.search(),
            self.done(),
            self.draw(),
            self.media_check(),
            self.command(Effect::Reads, {
                let settings = self.settings.clone();
                move |store, desk, asked: AskCheck| {
                    store.check(desk, asked.ask, asked.round_of.as_deref())?;
                    settings.check.of(desk)
                }
            }),
            self.command(Effect::Writes, move |store, desk, asked: AskCreate| {
                media::have_come(&media.copies, &asked.ask)?;
                media.came.notify_one();
                let ask = store.post(desk, asked.ask, asked.round_of.as_deref())?;
                let url = format!("{url}#{}", ask.id);
                Ok(AskCreated { ask, url })
            }),
            self.command(Effect::Writes, {
                let user = self.settings.user.clone();
                move |store, desk, asked: AskAnswer| {
                    let id = asked.id.clone();
                    let (seen, answer) = wire::answer(asked, &user);
                    store.answer(desk, &id, seen, answer)
                }
            }),
            self.command(Effect::Writes, |store, desk, asked: AskMark| {
                let seen = wire::seen(Some(asked.round), asked.revision);
                store.mark(desk, &asked.id, seen, asked.marks)
            }),
            self.command(Effect::Reads, |store, desk, asked: AskShow| {
                store.ask(desk, &asked.id)
            }),
            self.wait(),
            self.command(Effect::Reads, |store, desk, asked: AskList| {
                let is_wanted = |ask: &Ask| {
                    (asked.status).is_none_or(|status| status == ask.now.status)
                        && asked.bead.as_ref().is_none_or(|bead| *bead == ask.bead)
                        && (asked.kind.as_ref()).is_none_or(|kind| *kind == ask.now.posted.kind)
                };
                let asks = store.list(desk)?;
                let asks = asks.iter().filter(|ask| is_wanted(ask)).map(Ask::line);
                Ok(AsksListed {
                    asks: asks.collect(),
                })
            }),
            self.command(Effect::Writes, |store, desk, asked: AskEnd| {
                let seen = wire::seen(asked.round, None);
                let how = wire::end(asked.how, asked.comment);
                store.end(desk, &asked.id, seen, how)
            }),
            self.command(Effect::Writes, {
                let user = self.settings.user.clone();
                move |store, desk, asked: AskComment| {
                    let id = asked.id.clone();
                    let (seen, said) = wire::comment(asked, &user)?;
                    store.comment(desk, &id, seen, said)
                }
            }),
            self.command(Effect::Writes, |store, desk, asked: AskTake| {
                let asks = store.take(desk, &asked.ids, &asked.session, asked.tmux)?;
                Ok(AsksTaken {
                    asks: asks.iter().map(Ask::line).collect(),
                })
            }),
            self.command(Effect::Reads, |store, desk, asked: InboxList| {
                let (asks, upto) = store.inbox(desk, &asked.reader)?;
                Ok(InboxListed {
                    asks: asks.iter().map(Ask::line).collect(),
                    upto,
                })
            }),
            self.command(Effect::Writes, |store, desk, asked: InboxMarkSeen| {
                store.seen(desk, &asked.reader, asked.upto)?;
                Ok(InboxSeen {})
            }),
        ]
    }

    /// Ends the checks that run: the next start says so on their asks.
    fn stop(&self) -> BoxFuture<'_, ()> {
        let mut checks = std::mem::take(&mut *self.tasks());
        Box::pin(async move { checks.shutdown().await })
    }
}

impl Desk {
    /// The command whose answer `run` works out from the records, on the
    /// desk the request names.
    fn command<C, F>(&self, effect: Effect, run: F) -> Command
    where
        C: wire::OnDesk,
        F: Fn(&Store, &str, C) -> Result<C::Output, Error> + Send + Sync + 'static,
    {
        let (store, settings, run) = (self.store.clone(), self.settings.clone(), Arc::new(run));
        Command::for_request(effect, move |asked: C| {
            let (store, settings, run) = (store.clone(), settings.clone(), run.clone());
            blocking(move || {
                let desk = settings.meant(asked.desk())?.to_owned();
                run(&store, &desk, asked)
            })
        })
        .with_error_status(status)
    }

    fn find(&self) -> Command {
        let settings = self.settings.clone();
        Command::for_request(Effect::Reads, move |asked: DeskFind| {
            let settings = settings.clone();
            blocking(move || {
                let named = asked.desk.as_deref();
                let desk = match asked.folder {
                    Some(folder) => settings.meant_in(named, Path::new(&folder))?,
                    None => settings.meant(named)?,
                };
                Ok(DeskFound {
                    desk: desk.to_owned(),
                    user: settings.user.clone(),
                })
            })
        })
        .with_error_status(status)
    }

    fn tasks(&self) -> std::sync::MutexGuard<'_, JoinSet<()>> {
        self.tasks.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn media_check(&self) -> Command {
        let copies = self.media.copies.clone();
        Command::for_request(Effect::Reads, move |asked: MediaCheck| {
            let copies = copies.clone();
            blocking(move || {
                let missing = copies.missing(&asked.hashes);
                Ok(MediaMissing { missing })
            })
        })
        .with_error_status(status)
    }

    fn desk_list(&self) -> Command {
        let settings = self.settings.clone();
        Command::for_request(Effect::Reads, move |asked: DeskList| {
            let desks = settings.listed(asked.desk.as_deref());
            async move { Ok::<_, Error>(DesksListed { desks: desks? }) }
        })
        .with_error_status(status)
    }

    fn search(&self) -> Command {
        let (store, settings) = (self.store.clone(), self.settings.clone());
        Command::for_request(Effect::Reads, move |asked: AskSearch| {
            let (store, settings) = (store.clone(), settings.clone());
            blocking(move || {
                if asked.words.trim().is_empty() {
                    return Err(Error::new("bad_search", "Name the words to find"));
                }
                let mut asks = Vec::new();
                for desk in settings.listed(asked.desk.as_deref())? {
                    asks.extend(store.search(&desk.key, &asked.words)?);
                }
                asks.sort_by(|a, b| b.ask.updated_at.cmp(&a.ask.updated_at));
                let total = asks.len();
                asks.truncate(asked.limit.unwrap_or(FOUND));
                Ok(AsksFound { asks, total })
            })
        })
        .with_error_status(status)
    }

    fn draw(&self) -> Command {
        let (store, settings) = (self.store.clone(), self.settings.clone());
        let (folder, copies) = (self.drawn.clone(), self.media.copies.clone());
        Command::for_request(Effect::Reads, move |asked: AskDraw| {
            let (store, settings) = (store.clone(), settings.clone());
            let (folder, copies) = (folder.clone(), copies.clone());
            async move {
                let desk = settings.meant(asked.desk.as_deref())?.to_owned();
                let (id, number) = (asked.id.clone(), asked.round);
                let ask = blocking(move || store.ask(&desk, &asked.id)).await?;
                let round = match number {
                    Some(number) => ask.round(number).ok_or_else(|| {
                        Error::new("unknown_ask", format!("{id} has no round {number}"))
                    })?,
                    None => &ask.now,
                };
                let pictures = drawn::draw(&copies, &folder, &id, round).await?;
                Ok(AskDrawn { pictures })
            }
        })
        .with_error_status(status)
    }

    /// Starts the check of a hands job, which goes on after the answer.
    fn done(&self) -> Command {
        let (store, settings) = (self.store.clone(), self.settings.clone());
        let (checks, turns) = (self.tasks.clone(), self.turns.clone());
        Command::for_request(Effect::Writes, move |asked: AskDone| {
            let (store, settings) = (store.clone(), settings.clone());
            let (checks, turns) = (checks.clone(), turns.clone());
            async move {
                let desk = settings.meant(asked.desk.as_deref())?.to_owned();
                let checker = settings.job_checker(&desk).ok_or_else(|| {
                    let why = format!("The desk {desk} has no check for hands jobs");
                    Error::new("bad_ask", why)
                })?;
                let done = DraftAnswer {
                    by: settings.user.clone(),
                    via: asked.via.clone(),
                    verdict: Verdict::Acknowledge,
                    options: Vec::new(),
                    comment: asked.comment.clone(),
                    answers: std::collections::BTreeMap::new(),
                };
                let (tell, started) = tokio::sync::oneshot::channel();
                // All of it goes on when whoever asked has gone: a check
                // recorded as running is one that runs.
                let check = async move {
                    let begin = {
                        let (store, desk, asked) = (store.clone(), desk.clone(), asked.clone());
                        let seen = wire::seen(Some(asked.round), None);
                        move || store.start_check(&desk, &asked.id, seen, &asked.comment)
                    };
                    let begun = blocking(begin).await;
                    let folder =
                        (begun.as_ref().ok()).and_then(|ask| ask.now.posted.folder.clone());
                    let _ = tell.send(begun);
                    let Some(folder) = folder else { return };
                    let turn = {
                        let mut turns = turns.lock().unwrap_or_else(PoisonError::into_inner);
                        turns.entry(folder.clone()).or_default().clone()
                    };
                    let check = async {
                        let _turn = turn.lock().await;
                        checker.check(Path::new(&folder)).await
                    };
                    let (id, round) = (asked.id, asked.round);
                    let found = tokio::select! {
                        found = check => found,
                        // The new round's check waits for the folder.
                        () = replaced(&store, &desk, &id, round) => return,
                    };
                    let of = id.clone();
                    let finish = move || store.finish_check(&desk, &id, round, found, done);
                    if let Err(error) = blocking(finish).await {
                        eprintln!("desk: the check of {of} is not recorded: {}", error.message);
                    }
                };
                {
                    let mut checks = checks.lock().unwrap_or_else(PoisonError::into_inner);
                    while checks.try_join_next().is_some() {}
                    checks.spawn(check);
                }
                (started.await)
                    .unwrap_or_else(|_| Err(Error::new("store_failed", "The desk is stopping")))
            }
        })
        .with_error_status(status)
    }

    fn wait(&self) -> Command {
        let (store, settings) = (self.store.clone(), self.settings.clone());
        Command::for_request(Effect::Reads, move |asked: AskWait| {
            let (store, settings) = (store.clone(), settings.clone());
            async move {
                let desk = settings.meant(asked.desk.as_deref())?.to_owned();
                let within = asked
                    .seconds
                    .and_then(|seconds| Duration::try_from_secs_f64(seconds.max(0.)).ok())
                    .map_or(LONGEST_WAIT, |asked| asked.min(LONGEST_WAIT));
                let end = tokio::time::Instant::now() + within;
                // Subscribed before the first read, so no change falls between.
                let mut changes = store.changes();
                let mut is_late = false;
                loop {
                    let (store, desk, id) = (store.clone(), desk.clone(), asked.id.clone());
                    let ask = blocking(move || store.ask(&desk, &id)).await?;
                    let is_over = match asked.checked {
                        true => ask.now.check.as_ref().is_none_or(|check| !check.running),
                        false => ask.now.status != Status::Open || ask.now.answer.is_some(),
                    };
                    if is_late || is_over {
                        return Ok(ask);
                    }
                    // Read once more when the time runs out: an answer may
                    // have come with it.
                    is_late = tokio::time::timeout_at(end, changes.changed())
                        .await
                        .is_err();
                }
            }
        })
        .with_error_status(status)
    }
}

/// Runs what reads or writes the disk off the server's own threads.
async fn blocking<T: Send + 'static>(
    run: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    tokio::task::spawn_blocking(run)
        .await
        .unwrap_or_else(|error| Err(Error::new("store_failed", error.to_string())))
}

fn status(error: &Error) -> Option<StatusCode> {
    Some(match error.code.as_str() {
        "old_round" | "ask_changed" => StatusCode::CONFLICT,
        "media_away" => StatusCode::SERVICE_UNAVAILABLE,
        "unknown_ask" | "unknown_desk" | "no_copy" => StatusCode::NOT_FOUND,
        "store_failed" | "not_drawn" | "changed_copy" => StatusCode::INTERNAL_SERVER_ERROR,
        _ => return None,
    })
}
