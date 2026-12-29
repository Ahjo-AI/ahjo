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
//! slice = "lamps-4"                # the epic the Work tab counts
//! theme = "look"                   # a folder: its style.css is read after the browser
//!                                  # page's own, and may name fonts and pictures beside
//!                                  # it; its emblem.svg is shown by the desk's name
//! unlisted = false                 # true: only who names the desk is told of it
//!
//! [desk.desks.lamps.hands]         # it takes hands jobs, in folders in work
//! check = ["python3", "tools/check.py"]  # run in repo with the job's folder and
//!                                  # --json; its last line: {"ok": false,
//!                                  # "summary": "...", "lines": [{"ok", "text"}]}
//! files = "https://files.example/?path="  # opens a folder, its path added
//! guide = "https://lamps.example/guide"
//!
//! [desk.desks.lamps.brain]         # its answered asks are kept as a brain's pages,
//! folder = "evidence/desk/lamps"   # in this folder of the Ahjo Brain this desk is
//!                                  # connected to
//! facets = ["lamps"]               # and fields = { ... }: more front matter
//! redact = "~/lamps/hide.txt"      # regular expressions, one a line: what they
//!                                  # match is left out
//! root = "~/notes"                 # another program's brain: the page is a file
//! commit = ["notes", "commit"]     # here, which this commits, given -m, a message
//!                                  # and the page's path
//!
//! [desk.desks.lamps.world]         # what the app wears around its asks
//! ground = "#101820"               # with raised, line, ink and dim; the rest of
//! paintings = { stage = "art/stage.jpg" }  # them in the contract's World. loop and
//!                                  # loop-narrow are its stage as clips, moving
//!
//! [desk.backup]                    # backups made by whoever runs `desk backup`, such
//! folder = "/mnt/big/desk-backup"  # as a timer: health says when the last failed,
//! hours = 48                       # or is older than this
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
//! in_repo = ["*.md", "docs/*.md"]  # and these in the repository of the ask's issue:
//!                                  # that of its store, else the desk's repo
//! ```
//!
//! A desk whose repo has a Beads store (`.beads`), or that names `stores`, takes
//! only asks on issues those hold, and tells them of their asks with `bd`.
//!
//! Nothing is checked unless the file has one of the two.
//!
//! A file that lists no desks has one, `desk`, whose asks are Q1, Q2, ...

mod agent;
mod backup;
mod browser;
mod check;
mod deliver;
mod drawn;
mod job;
mod media;
mod paintings;
mod pictures;
mod records;
mod settings;
mod stored;
mod wire;
mod work;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ahjo_core::Error;
use ahjo_desk_contract::{
    ATTACHED_PATH, Ask, AskAnswer, AskCheck, AskComment, AskCreate, AskCreated, AskDone, AskDraw,
    AskDrawn, AskEnd, AskList, AskMark, AskRead, AskSearch, AskShow, AskSync, AskTake, AskText,
    AskWait, AsksFound, AsksListed, AsksSynced, AsksTaken, AttachmentList, AttachmentsListed,
    DeliveriesDropped, DeliveriesLeft, DeliveryDrop, DeliveryRetry, DeskBackup, DeskChanged,
    DeskFind, DeskFound, DeskList, DeskWait, DesksListed, Draft, InboxList, InboxListed,
    InboxMarkSeen, InboxSeen, LONGEST_WAIT, MediaCheck, MediaMissing, NAMES, PageRewrite,
    PagesRewritten, ReadBy, Round, Status, Target, Undelivered, UntoldEnd, UntoldEnded, UntoldList,
    UntoldListed, UntoldTake, UntoldTaken, Verdict, WorkShow,
};
pub use ahjo_desk_engine::{Backed, Copies, Imported, Lack, Old, hash};
use ahjo_desk_engine::{DraftAnswer, Store};
use ahjo_node_kit::{AgentTools, Area, BoxFuture, Built, Command, Effect, Listing, Setup};
use axum::Router;
use axum::http::StatusCode;
use tokio::sync::Notify;
use tokio::task::JoinSet;

use backup::Backups;
use deliver::Deliveries;
use media::Media;
pub use records::Records;
use settings::Settings;
use work::Works;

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
    deliveries: Arc<Deliveries>,
    backups: Arc<Backups>,
    /// Where its marked pictures are kept, which may be emptied.
    drawn: PathBuf,
    /// Where the files that came with answers are laid out by name, which
    /// may be emptied too.
    attached: PathBuf,
    works: Arc<Works>,
    /// The checks of hands jobs that run, the moving of copies and what is
    /// passed on.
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

/// Refuses an ask that cannot be posted, or whose Bead would not hear of its
/// answer. A new round is on the Bead its ask was posted on.
async fn can_post(
    store: &Arc<Store>,
    deliveries: &Deliveries,
    desk: &str,
    ask: &Draft,
    round_of: Option<&str>,
) -> Result<(), Error> {
    let bead = ask.bead.clone().filter(|_| round_of.is_none());
    let (store, on) = (store.clone(), desk.to_owned());
    let (ask, round_of) = (ask.clone(), round_of.map(str::to_owned));
    blocking(move || store.check(&on, ask, round_of.as_deref())).await?;
    match bead {
        Some(bead) => deliveries.check_bead(desk, &bead).await,
        None => Ok(()),
    }
}

/// The round of `ask` asked for: the current one when none is named.
fn round_of(ask: &Ask, number: Option<i64>) -> Result<&Round, Error> {
    let Some(number) = number else {
        return Ok(&ask.now);
    };
    let none = || Error::new("unknown_ask", format!("{} has no round {number}", ask.id));
    ask.round(number).ok_or_else(none)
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
    let (named, copies) = (store.clone(), media.copies.clone());
    tasks.spawn_blocking(move || Media::clear_unnamed(&named, &copies));
    let backups = Arc::new(Backups::open(
        store.clone(),
        media.copies.clone(),
        setup.node.id.to_string(),
        setup.config.file(),
        &setup.dir,
        settings.backup.clone(),
    ));
    let settings = Arc::new(settings);
    let deliveries = Deliveries::new(store.clone(), settings.clone(), setup.dir.clone());
    let deliveries = Arc::new(deliveries);
    tasks.spawn(deliveries.clone().keep_seeing_parked());
    tasks.spawn(deliveries.clone().keep_delivering(Target::Bead));
    tasks.spawn(deliveries.clone().keep_delivering(Target::Brain));
    tasks.spawn(deliveries.clone().keep_saying_answered());
    Built::now(Desk {
        store,
        media,
        deliveries,
        backups,
        settings,
        url,
        drawn: setup.dir.join("drawn"),
        attached: setup.dir.join("attached"),
        works: Arc::default(),
        tasks: Arc::new(Mutex::new(tasks)),
        turns: Arc::default(),
    })
}

impl Area for Desk {
    fn routes(&self) -> Router {
        media::routes(self.media.clone())
            .merge(paintings::routes(self.settings.clone(), &self.media.small))
            .merge(browser::routes(self.settings.clone()))
    }

    fn needs(&self) -> Vec<String> {
        let mut needs = self.media.needs();
        needs.extend(self.deliveries.needs());
        needs.extend(self.backups.needs());
        needs
    }

    fn commands(&self) -> Vec<Command> {
        vec![
            self.find(),
            self.desk_list(),
            self.search(),
            self.done(),
            self.draw(),
            self.attachments(),
            self.follow(),
            self.back_up(),
            self.work(),
            self.media_check(),
            self.check(),
            self.create(),
            self.retry(),
            self.give_up(),
            self.record_again(),
            self.command(Effect::Writes, {
                let (user, media) = (self.settings.user.clone(), self.media.clone());
                move |store, desk, mut asked: AskAnswer| {
                    let marks = asked.marks.take();
                    let (id, to_tell) = (asked.id.clone(), asked.to_tell);
                    let (seen, answer) = wire::answer(asked, &user);
                    let files = answer.attachments.iter();
                    media::came(&media.copies, files, "attach it again")?;
                    store.answer_to_tell(desk, &id, seen, answer, marks, to_tell)
                }
            }),
            self.command(Effect::Writes, |store, desk, asked: AskMark| {
                let seen = wire::seen(Some(asked.round), asked.revision);
                store.mark(desk, &asked.id, seen, asked.marks)
            }),
            self.command(Effect::Reads, |store, desk, asked: AskShow| {
                store.ask(desk, &asked.id)
            }),
            self.command(Effect::Reads, |store, desk, asked: AskRead| {
                let ask = store.ask(desk, &asked.id)?;
                let text = ask.text(round_of(&ask, asked.round)?, ReadBy::CommandLine);
                Ok(AskText { text })
            }),
            self.wait(),
            self.command(Effect::Reads, |store, desk, asked: AskList| {
                let is_wanted = |ask: &Ask| {
                    (asked.status).is_none_or(|status| status == ask.now.status)
                        && asked.bead.as_ref().is_none_or(|bead| *bead == ask.bead)
                        && (asked.kind.as_ref()).is_none_or(|kind| *kind == ask.now.posted.kind)
                };
                let (asks, change) = store.list(desk)?;
                let asks = asks.iter().filter(|ask| is_wanted(ask)).map(Ask::line);
                let mut parked = store.undelivered(Some(desk))?;
                parked.retain(|it| it.parked);
                Ok(AsksListed {
                    asks: asks.collect(),
                    change,
                    parked,
                })
            }),
            self.command(Effect::Reads, |store, desk, asked: AskSync| {
                let started = store.opened();
                let is_known = asked.started.as_deref() == Some(started);
                let after = asked.after.filter(|_| is_known).unwrap_or(0);
                let (asks, change) = store.since(desk, after)?;
                Ok(AsksSynced {
                    asks,
                    change,
                    started: started.into(),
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
            self.command(Effect::Reads, |store, desk, _: UntoldList| {
                let untold = store.untold(desk, deliver::now())?;
                let asks = untold.into_iter().map(wire::untold).collect();
                let discussions = store.discussions(desk)?;
                Ok(UntoldListed { asks, discussions })
            }),
            self.command(Effect::Writes, |store, desk, asked: UntoldTake| {
                let (id, now) = (&asked.id, deliver::now());
                let again = asked.again.as_deref();
                let taken = store.take_telling(desk, id, asked.round, again, now)?;
                let (ask, claim) = taken.unzip();
                Ok(UntoldTaken {
                    ask,
                    claim: claim.unwrap_or_default(),
                })
            }),
            self.command(Effect::Writes, |store, desk, asked: UntoldEnd| {
                let outcome = wire::outcome(asked.outcome);
                let ended =
                    store.end_telling(desk, &asked.id, &asked.claim, outcome, &asked.why)?;
                Ok(UntoldEnded { ended })
            }),
            self.store_answer(),
            self.stored(),
            self.send_stored(),
            self.drop_stored(),
            self.discuss(),
            self.take_discussion(),
            self.drop_discussion(),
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

    fn agent_tools(&self) -> Option<AgentTools> {
        Some(agent::tools(self))
    }

    /// Ends the checks that run: the next start says so on their asks.
    fn stop(&self) -> BoxFuture<'_, ()> {
        self.media.copies.end();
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

    fn check(&self) -> Command {
        let (store, settings) = (self.store.clone(), self.settings.clone());
        let deliveries = self.deliveries.clone();
        Command::for_request(Effect::Reads, move |asked: AskCheck| {
            let (store, settings) = (store.clone(), settings.clone());
            let deliveries = deliveries.clone();
            async move {
                let desk = settings.meant(asked.desk.as_deref())?.to_owned();
                let (ask, round_of) = (asked.ask, asked.round_of);
                can_post(&store, &deliveries, &desk, &ask, round_of.as_deref()).await?;
                blocking(move || {
                    // A new round is on the issue the ask is on.
                    let bead = match round_of {
                        Some(id) => Some(store.ask(&desk, &id)?.bead),
                        None => ask.bead,
                    };
                    let bead = bead.unwrap_or_default();
                    settings
                        .check
                        .of(&desk, settings.store_of(&desk, &bead).as_deref())
                })
                .await
            }
        })
        .with_error_status(status)
    }

    fn create(&self) -> Command {
        let (store, settings) = (self.store.clone(), self.settings.clone());
        let (deliveries, media) = (self.deliveries.clone(), self.media.clone());
        let url = self.url.clone();
        Command::for_request(Effect::Writes, move |asked: AskCreate| {
            let (store, settings) = (store.clone(), settings.clone());
            let (deliveries, media) = (deliveries.clone(), media.clone());
            let url = url.clone();
            async move {
                let desk = settings.meant(asked.desk.as_deref())?.to_owned();
                let (ask, round_of) = (asked.ask, asked.round_of);
                can_post(&store, &deliveries, &desk, &ask, round_of.as_deref()).await?;
                blocking(move || {
                    media::have_come(&media.copies, &ask)?;
                    media.came.notify_one();
                    let ask = store.post(&desk, ask, round_of.as_deref())?;
                    let url = format!("{url}{desk}#{}", ask.id);
                    Ok(AskCreated { ask, url })
                })
                .await
            }
        })
        .with_error_status(status)
    }

    fn retry(&self) -> Command {
        let deliveries = self.deliveries.clone();
        Command::for_request(Effect::Writes, move |asked: DeliveryRetry| {
            let deliveries = deliveries.clone();
            async move {
                let desk = deliveries.settings.meant(asked.desk.as_deref())?.to_owned();
                let (store, on, ids) = (deliveries.store.clone(), desk.clone(), asked.ids.clone());
                blocking(move || store.retry(&on, &ids)).await?;
                let is_meant =
                    |it: &Undelivered| asked.ids.is_empty() || asked.ids.contains(&it.id);
                let left = deliveries.left(desk, is_meant).await?;
                Ok::<_, Error>(DeliveriesLeft { left })
            }
        })
        .with_error_status(status)
    }

    fn give_up(&self) -> Command {
        let deliveries = self.deliveries.clone();
        Command::for_request(Effect::Writes, move |asked: DeliveryDrop| {
            let deliveries = deliveries.clone();
            async move {
                let desk = deliveries.settings.meant(asked.desk.as_deref())?.to_owned();
                let store = deliveries.store.clone();
                let dropped = blocking(move || store.give_up(&desk, &asked.ids)).await?;
                deliveries.see_parked().await?;
                Ok::<_, Error>(DeliveriesDropped { dropped })
            }
        })
        .with_error_status(status)
    }

    fn record_again(&self) -> Command {
        let deliveries = self.deliveries.clone();
        Command::for_request(Effect::Writes, move |asked: PageRewrite| {
            let deliveries = deliveries.clone();
            async move {
                let desk = deliveries.settings.meant(asked.desk.as_deref())?.to_owned();
                if deliveries.settings.brain_of(&desk).is_none() {
                    let why = format!(
                        "The desk {desk} keeps no pages in a brain: its settings name no folder \
                         there"
                    );
                    return Err(Error::new("no_brain", why));
                }
                let (store, on) = (deliveries.store.clone(), desk.clone());
                let ids = blocking(move || store.record_again(&on, &asked.ids)).await?;
                let is_meant = |it: &Undelivered| it.to == Target::Brain && ids.contains(&it.id);
                let left = deliveries.left(desk, is_meant).await?;
                Ok(PagesRewritten { ids, left })
            }
        })
        .with_error_status(status)
    }

    fn tasks(&self) -> std::sync::MutexGuard<'_, JoinSet<()>> {
        self.tasks.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn back_up(&self) -> Command {
        let backups = self.backups.clone();
        Command::for_request(Effect::Writes, move |asked: DeskBackup| {
            backups.clone().make(asked)
        })
        .with_error_status(status)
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
                let ask = blocking(move || store.ask(&desk, &asked.id)).await?;
                let round = round_of(&ask, asked.round)?;
                let pictures = drawn::draw(&copies, &folder, &ask.id, round).await?;
                Ok(AskDrawn { pictures })
            }
        })
        .with_error_status(status)
    }

    fn attachments(&self) -> Command {
        let (media, folder) = (self.media.clone(), self.attached.clone());
        let url = self.url.clone();
        self.command(Effect::Reads, move |store, desk, asked: AttachmentList| {
            let ask = store.ask(desk, &asked.id)?;
            let round = round_of(&ask, asked.round)?;
            let files = round.answer.as_ref().map(|answer| &*answer.attachments);
            let at = ATTACHED_PATH.trim_start_matches('/');
            let url = format!("{url}{at}/{desk}/{}/{}", ask.id, round.round);
            let files = media::lay_out(&media.copies, &folder, files.unwrap_or_default(), &url)?;
            Ok(AttachmentsListed { files })
        })
    }

    fn work(&self) -> Command {
        let (settings, works) = (self.settings.clone(), self.works.clone());
        Command::for_request(Effect::Reads, move |asked: WorkShow| {
            let (settings, works) = (settings.clone(), works.clone());
            async move {
                let desk = settings.meant(asked.desk.as_deref())?;
                let (repo, slice) = settings.work_of(desk).ok_or_else(|| {
                    let why = format!("The desk {desk} has no repo whose issues to read");
                    Error::new("no_issues", why)
                })?;
                works.read(desk, repo, slice, asked.fresh).await
            }
        })
        .with_error_status(status)
    }

    /// Answers once a desk has changed.
    fn follow(&self) -> Command {
        let (store, settings) = (self.store.clone(), self.settings.clone());
        Command::for_request(Effect::Reads, move |asked: DeskWait| {
            let (store, settings) = (store.clone(), settings.clone());
            async move {
                let desk = settings.meant(asked.desk.as_deref())?.to_owned();
                let mut wait = Wait::new(&store, asked.seconds);
                let started = store.opened().to_owned();
                // A desk put back from a copy counts its changes anew.
                let is_restarted = asked.started.is_some_and(|seen| seen != started);
                loop {
                    let (store, desk) = (store.clone(), desk.clone());
                    let stored = asked.stored.map(|_| store.stored_change());
                    let change = blocking(move || store.change(&desk)).await?;
                    let has_changed = asked.after != Some(change) || asked.stored != stored;
                    if is_restarted || has_changed || wait.is_over {
                        return Ok::<_, Error>(DeskChanged {
                            change,
                            stored,
                            started,
                            page: browser::BUILD.clone(),
                        });
                    }
                    wait.next().await;
                }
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
                    attachments: Vec::new(),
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
                    let (id, round, to_tell) = (asked.id, asked.round, asked.to_tell);
                    let found = tokio::select! {
                        found = check => found,
                        // The new round's check waits for the folder.
                        () = replaced(&store, &desk, &id, round) => return,
                    };
                    let of = id.clone();
                    let finish =
                        move || store.finish_check(&desk, &id, round, found, done, to_tell);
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
                let mut wait = Wait::new(&store, asked.seconds);
                loop {
                    let (store, desk, id) = (store.clone(), desk.clone(), asked.id.clone());
                    let ask = blocking(move || store.ask(&desk, &id)).await?;
                    let is_over = match asked.checked {
                        true => ask.now.check.as_ref().is_none_or(|check| !check.running),
                        false => ask.now.status != Status::Open || ask.now.answer.is_some(),
                    };
                    if wait.is_over || is_over {
                        return Ok(ask);
                    }
                    wait.next().await;
                }
            }
        })
        .with_error_status(status)
    }
}

/// Waiting for what changes in the records, for so long. Made before what is
/// waited for is first read, so that no change falls between.
struct Wait {
    changes: tokio::sync::watch::Receiver<()>,
    end: tokio::time::Instant,
    is_over: bool,
}

impl Wait {
    fn new(store: &Store, seconds: Option<f64>) -> Wait {
        let within = seconds
            .and_then(|seconds| Duration::try_from_secs_f64(seconds.max(0.)).ok())
            .map_or(LONGEST_WAIT, |asked| asked.min(LONGEST_WAIT));
        Wait {
            changes: store.changes(),
            end: tokio::time::Instant::now() + within,
            is_over: false,
        }
    }

    /// Returns when to read again: after a change, and once more when the
    /// time is over, for what may have come with its end.
    async fn next(&mut self) {
        let changed = tokio::time::timeout_at(self.end, self.changes.changed());
        self.is_over = changed.await.is_err();
    }
}

/// Runs what reads or writes the disk off the server's own threads.
/// The file `name` in `folder`, open, and where it is: not what a link or
/// `..` in its name leads to elsewhere.
fn inside(folder: &Path, name: &Path) -> Option<(std::fs::File, PathBuf)> {
    let folder = folder.canonicalize().ok()?;
    let path = folder.join(name).canonicalize().ok()?;
    let file = std::fs::File::open((path.starts_with(&folder)).then_some(&path)?).ok()?;
    let is_file = file.metadata().is_ok_and(|about| about.is_file());
    is_file.then_some((file, path))
}

async fn blocking<T: Send + 'static>(
    run: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    tokio::task::spawn_blocking(run)
        .await
        .unwrap_or_else(|error| Err(Error::new("store_failed", error.to_string())))
}

fn status(error: &Error) -> Option<StatusCode> {
    Some(match error.code.as_str() {
        "old_round" | "ask_changed" | "stored_changed" => StatusCode::CONFLICT,
        "media_away" => StatusCode::SERVICE_UNAVAILABLE,
        "unknown_ask" | "unknown_desk" | "no_copy" => StatusCode::NOT_FOUND,
        "store_failed" | "not_drawn" | "changed_copy" => StatusCode::INTERNAL_SERVER_ERROR,
        _ => return None,
    })
}
