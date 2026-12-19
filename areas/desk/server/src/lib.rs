//! The desk area of Ahjo Desk's server: the contract's commands over the
//! records (`engine/desk`). Its section of the instance's file:
//!
//! ```toml
//! [desk]
//! user = "Robin"                   # whose answers these are; else "User"
//! url = "https://desk.example/"    # where the user opens it; else its address
//!
//! [desk.desks.lamps]               # one for each project with a desk
//! name = "Lamps"                   # else its key
//! prefix = "L"                     # its asks are L1, L2, ...: kept for good
//! first = 1                        # the first one's number
//! repo = "~/lamps"                 # a command run in here means this desk
//! sources = ["VISION.md", "docs"]  # in repo: read with [desk.check.sources]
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
mod settings;
mod wire;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ahjo_core::Error;
use ahjo_desk_contract::{
    Ask, AskAnswer, AskCheck, AskComment, AskCreate, AskCreated, AskEnd, AskList, AskMark, AskShow,
    AskTake, AskWait, AsksListed, AsksTaken, DeskFind, DeskFound, InboxList, InboxListed,
    InboxMarkSeen, InboxSeen, LONGEST_WAIT, NAMES, Status,
};
use ahjo_desk_engine::Store;
use ahjo_node_kit::{Area, Built, Command, Effect, Listing, Setup};
use axum::http::StatusCode;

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
}

fn build(setup: &Setup) -> anyhow::Result<Built> {
    let settings = Settings::read(&setup.config)?;
    let mut url = settings
        .url
        .clone()
        .unwrap_or_else(|| format!("http://{}", setup.address));
    if !url.ends_with('/') {
        url.push('/');
    }
    Built::now(Desk {
        store: Arc::new(Store::open(&setup.dir, settings.desks())?),
        settings: Arc::new(settings),
        url,
    })
}

impl Area for Desk {
    fn commands(&self) -> Vec<Command> {
        let url = self.url.clone();
        vec![
            self.find(),
            self.command(Effect::Reads, {
                let settings = self.settings.clone();
                move |store, desk, asked: AskCheck| {
                    store.check(desk, asked.ask, asked.round_of.as_deref())?;
                    settings.check.of(desk)
                }
            }),
            self.command(Effect::Writes, move |store, desk, asked: AskCreate| {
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
                    if is_late || ask.now.status != Status::Open || ask.now.answer.is_some() {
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
        "unknown_ask" | "unknown_desk" => StatusCode::NOT_FOUND,
        "store_failed" => StatusCode::INTERNAL_SERVER_ERROR,
        _ => return None,
    })
}
