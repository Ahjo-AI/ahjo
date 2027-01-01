//! The brain area of Ahjo Brain's server: the contract's commands over the
//! pages (`engine/brain`). Its section of the instance's file:
//!
//! ```toml
//! [brain]
//! pages = "~/notes"          # the folder of Markdown; else the server's own
//! sources = "~/sources"      # files kept beside it; else the server's own
//! model = "~/brain-model"    # what it searches by meaning with; else $XDG_DATA_HOME/ahjo/brain-model
//!
//! [brain.ask]                # who answers questions and sums up days, all of it optional
//! agent = "claude"           # or "codex"; else the one that is installed, and with
//!                            # both, Codex while Claude Code's limit is used up
//! model = "sonnet"
//! effort = "medium"
//! seconds = 240
//!
//! [brain.gardener]           # tends the pages each day; off without it
//! at = "03:30"               # by this machine's time
//! agent = "claude"           # who follows the brain's own instructions, as for [brain.ask]
//! model = "opus"
//! effort = "high"
//! minutes = 30               # for one instruction
//!
//! [brain.backup]
//! take_out = "~/bin/take-out" # takes files out of the backup of the sources for good, for
//!                            # `brain take-out`: run as `take-out --sources FOLDER HASH...`, it
//!                            # prints a line `gone HASH` for each that the backup does not hold
//!                            # any more, and ends well once that is all of them. One without its
//!                            # line leaves the work unfinished; the user is shown whatever else
//!                            # it prints. Without this setting no backup is touched
//! succeeded = "~/backed-up"  # a file that the backup touches each time it succeeds, with nothing
//!                            # new too; `brain status` tells when that was over two days ago
//! ```

mod agent;
mod ask;
mod gardener;
mod keyed;
mod settings;
mod signs;
mod sum_up;
pub mod taking_out;
mod tender;
mod wire;

use std::path::PathBuf;
use std::sync::Arc;

use ahjo_brain_contract::CHECK_REFUSED;
use ahjo_brain_contract::pages::{
    AGENT_FAILED, BASE_REQUIRED, BrainStatus, COMMIT_UNCLEAR, ChangeList, ChangesListed, DayList,
    EDIT_UNCLEAR, EntitiesListed, EntitiesShown, EntityList, EntityShow, FiledList, FiledListed,
    GIT_BUSY, JUDGED_UNREADABLE, KeptClear, KeptCleared, KeptList, MapShow, MapShown, NAMES,
    NO_AGENT, NameList, PAGE_CHANGED, PAGE_EDITED, PAGE_EXISTS, PageCheck, PageCommit, PageDelete,
    PageEdit, PageHistory, PageMade, PageMove, PageNew, PagePull, PageSearch, PageShow, PageSync,
    PageVersionShow, PageVersionShown, PageVersions, PageWrite, PageWritten, PagesChecked,
    PagesCommitted, PagesPulled, QuestionAnswered, QuestionAsk, RelationList, RelationsListed,
    SECTION_UNCLEAR, STAGED_OTHERWISE, Settling, SignJudge, SignList, SourceAdd, SpanShow,
    SpanSummed, StatusShow, TendingRun, TendingShow, UNKNOWN_EDIT, UNKNOWN_PAGE, UNKNOWN_SIGN,
    UNKNOWN_VERSION, UNKNOWN_WRITE, UNREADABLE_PAGE, WRITE_STOPPED, WriteSettle,
};
use ahjo_brain_engine::{Brain, By, Found, From, Message, Section, Settle, section};
use ahjo_core::{Error, TypedCommand};
use ahjo_node_kit::product::chat_names;
use ahjo_node_kit::{AgentTools, Area, BoxFuture, Built, Command, Effect, Listing, Setup, mcp};
use axum::http::StatusCode;
use schemars::JsonSchema;

pub use settings::Places;

/// Its section of the instance's file, and its name.
pub const SECTION: &str = "brain";

pub const LISTING: Listing = Listing {
    name: SECTION,
    kinds: &[],
    commands: NAMES,
    build: &build,
};

struct Server {
    brain: Arc<Brain>,
    asker: Arc<ask::Asker>,
    /// The questions asked with a key.
    keyed: Arc<keyed::Keyed<QuestionAnswered>>,
    /// The spans to sum up that were asked with a key.
    summed: Arc<keyed::Keyed<SpanSummed>>,
    /// This machine's folders that a refusal may name, the longest first.
    folders: Arc<[String]>,
    /// The server's own folder.
    data: PathBuf,
    gardener: Arc<gardener::Gardener>,
    judged: Arc<signs::Judged>,
    /// The file whose date is the last success of the originals' backup.
    backed_up: Option<PathBuf>,
    /// What it does at its own time, which ends with the server.
    _tasks: tokio::task::JoinSet<()>,
}

fn build(setup: &Setup) -> anyhow::Result<Built> {
    let places = Places::read(&setup.config, &setup.dir)?;
    places.prepare()?;
    let tools = ask::reading(setup.address);
    let asker = ask::Asker::new(
        settings::Ask::read(&setup.config)?,
        tools.clone(),
        setup.dir.clone(),
    );
    let (tending, at) = settings::Tending::read(&setup.config)?;
    let own = [&places.pages, &places.sources, &places.index, &setup.dir];
    let own: Vec<&PathBuf> = own.into_iter().chain(&setup.home).collect();
    // Git names them without the links on the way.
    let real: Vec<PathBuf> = (own.iter())
        .filter_map(|folder| folder.canonicalize().ok())
        .collect();
    let folders = folders(own.into_iter().chain(&real));
    let brain = Arc::new(Brain::open(&places.of_engine())?);
    let gardener = Arc::new(gardener::Gardener::open(
        brain.clone(),
        tender::Tender::new(tending, tools),
        at,
        setup.dir.join("tending.json"),
    ));
    let mut tasks = tokio::task::JoinSet::new();
    // A long history takes most of a second, which the first search would wait.
    let read = brain.clone();
    tasks.spawn_blocking(move || drop(read.changed_on(&[])));
    tasks.spawn(gardener.clone().keep_tending());
    Built::now(Server {
        judged: Arc::new(signs::Judged::new(setup.dir.join("signs.json"))),
        folders,
        data: setup.dir.clone(),
        backed_up: settings::Backup::succeeded(&setup.config)?,
        asker: Arc::new(asker),
        keyed: Arc::default(),
        summed: Arc::default(),
        brain,
        gardener,
        _tasks: tasks,
    })
}

fn meaning_fault(brain: &Brain) -> Option<String> {
    (brain.meaning_fault())
        .map(|why| format!("Questions are answered by their words alone: {why}."))
}

impl Area for Server {
    fn needs(&self) -> Vec<String> {
        let unpushed = self.brain.unpushed().map(|unpushed| unpushed.told());
        (unpushed.into_iter())
            .chain(meaning_fault(&self.brain))
            .chain(self.gardener.fault())
            .chain(taking_out::fault(&self.data))
            .chain(self.backed_up.as_deref().and_then(settings::Backup::fault))
            .collect()
    }

    fn agent_tools(&self) -> Option<AgentTools> {
        Some(agent::tools(self))
    }

    fn stopping(&self) {
        self.brain.close();
    }

    fn stop(&self) -> BoxFuture<'_, ()> {
        Box::pin(self.gardener.clone().stop())
    }

    fn commands(&self) -> Vec<Command> {
        vec![
            self.reads(|brain, asked: PageShow| {
                let shown = brain.show(&asked.page)?;
                let Some(name) = asked.section else {
                    return Ok(wire::shown(shown));
                };
                let text = shown.text.clone();
                let part = one_section(&text, &name, |before| {
                    format!("line {}", before.lines().count() + 1)
                })?;
                Ok(wire::shown_section(shown, part))
            }),
            self.reads(|brain, asked: PageSearch| {
                if !(1..=100).contains(&asked.limit.unwrap_or(1)) {
                    return Err(Error::new("bad_request", "limit is from 1 to 100"));
                }
                let results = brain.search(&wire::search(asked))?;
                let changed_on = changed_on(brain, &results.found);
                Ok(wire::found(results, changed_on))
            }),
            self.reads(|brain, _: NameList| Ok(wire::names(brain.names()?))),
            self.asks(|asked: QuestionAsk| asked.question),
            self.reads(|brain, asked: PageSync| {
                Ok(wire::synced(brain.since(&wire::mark(asked.after))?))
            }),
            self.reads(|brain, asked: RelationList| {
                let hops = asked.hops.unwrap_or(1);
                if ![1, 2].contains(&hops) {
                    return Err(Error::new("bad_request", "hops is 1 or 2"));
                }
                let direction = wire::direction(asked.direction);
                let (slug, steps) = brain.relations(&asked.page, direction, hops)?;
                Ok(RelationsListed {
                    slug,
                    relations: steps.into_iter().map(wire::step).collect(),
                })
            }),
            self.reads(|brain, asked: EntityList| {
                let entities = brain.entities(asked.entity.as_deref())?;
                Ok(EntitiesListed {
                    entities: wire::lines(&entities),
                })
            }),
            self.reads(|brain, asked: EntityShow| {
                let found = brain.entity(&asked.name, asked.entity.as_deref())?;
                Ok(EntitiesShown {
                    entities: found.into_iter().map(wire::entity).collect(),
                })
            }),
            self.reads(|brain, asked: MapShow| {
                Ok(MapShown {
                    text: brain.map(asked.facet.as_deref())?,
                })
            }),
            self.reads(|brain, asked: PageCheck| {
                let checked = brain.check(asked.paths.as_deref())?;
                Ok(PagesChecked {
                    problems: wire::findings(checked.problems),
                    warnings: wire::findings(checked.warnings),
                })
            }),
            self.runs(Effect::Writes, |brain, asked: PageCommit| {
                let paths = match (asked.all, asked.paths.is_empty()) {
                    (true, true) => None,
                    (false, false) => Some(asked.paths.as_slice()),
                    (true, false) => {
                        return Err(Error::new("bad_request", "name files or say all, not both"));
                    }
                    (false, true) => return Err(unnamed(brain)),
                };
                let text = by().signs(&asked.message);
                let done = brain.commit(message(&text, asked.local), paths)?;
                Ok(PagesCommitted {
                    commit: done.commit,
                    files: done.files,
                    problems: wire::findings(done.checked.problems),
                    warnings: wire::findings(done.checked.warnings),
                    unpushed: brain.unpushed().map(wire::unpushed),
                })
            }),
            self.runs(Effect::Writes, write),
            self.runs(Effect::Writes, edit),
            self.runs(Effect::Writes, |brain, asked: PageDelete| {
                let text = by().signs(&asked.message);
                let message = message(&text, asked.local);
                let done = brain.delete(&asked.page, message, asked.base.as_deref())?;
                Ok(wire::written(brain, done))
            }),
            self.runs(Effect::Writes, |brain, asked: PageMove| {
                let text = by().signs(&asked.message);
                let (message, base) = (message(&text, asked.local), asked.base.as_deref());
                let done = brain.move_page(&asked.page, &asked.to, message, base)?;
                Ok(wire::written(brain, done))
            }),
            self.runs(Effect::Writes, |brain, asked: PageNew| {
                let new = wire::new(asked.kind, asked.subject, asked.title, asked.about);
                Ok(made(brain, brain.create(&new)?, false))
            }),
            self.runs(Effect::Writes, |brain, asked: SourceAdd| {
                let title = asked.title.unwrap_or_default();
                let new = wire::new(String::new(), asked.subject, title, asked.about);
                let (path, was_there) = brain.add_source(&asked.target, &new, asked.external)?;
                Ok(made(brain, path, was_there))
            }),
            self.reads(|brain, asked: PageHistory| {
                let limit = asked.limit.unwrap_or(20);
                if !(1..=1000).contains(&limit) {
                    return Err(Error::new("bad_request", "limit is from 1 to 1000"));
                }
                let (path, versions) = brain.history(&asked.page, Some(limit))?;
                Ok(PageVersions {
                    path,
                    versions: versions.into_iter().map(wire::version).collect(),
                })
            }),
            self.reads(|brain, asked: PageVersionShow| {
                let (version, text) = brain.version(&asked.page, &asked.commit)?;
                Ok(PageVersionShown {
                    made: wire::version(version),
                    text,
                })
            }),
            self.reads(|brain, asked: DayList| {
                let (zone, worked) = match &asked.span {
                    Some(span) => brain.worked_in(wire::days(span))?,
                    None => (String::new(), brain.worked()?),
                };
                Ok(wire::worked(zone, worked))
            }),
            self.reads({
                let data = self.data.clone();
                move |brain, asked: SpanShow| {
                    let page = asked.page.as_deref();
                    let span = brain.span(wire::days(&asked.span), page)?;
                    Ok(wire::span(span, page.is_some(), &chat_names(&data)?))
                }
            }),
            sum_up::command(self),
            self.reads(|brain, asked: ChangeList| {
                let limit = asked.limit.unwrap_or(30);
                if !(1..=200).contains(&limit) {
                    return Err(Error::new("bad_request", "limit is from 1 to 200"));
                }
                let changes = brain.recent(limit)?.into_iter().map(wire::recent);
                Ok(ChangesListed {
                    changes: changes.collect(),
                })
            }),
            self.reads(|brain, _: FiledList| {
                Ok(FiledListed {
                    filed: brain.filed()?.into_iter().map(wire::filed).collect(),
                })
            }),
            self.reads(|brain, _: KeptList| {
                let (kept, stopped) = brain.kept()?;
                Ok(wire::kept(kept, stopped))
            }),
            self.reads({
                let judged = self.judged.clone();
                move |brain, _: SignList| judged.left(brain)
            }),
            self.runs(Effect::Writes, {
                let judged = self.judged.clone();
                move |brain, asked: SignJudge| judged.judge(brain, &asked)
            }),
            self.tends(Effect::Reads, {
                let data = self.data.clone();
                let backed_up = self.backed_up.clone();
                move |gardener, _: StatusShow| {
                    let brain = &gardener.brain;
                    let (kept, stopped) = brain.kept()?;
                    Ok(BrainStatus {
                        unpushed: brain.unpushed().map(wire::unpushed),
                        kept: wire::kept(kept, stopped),
                        lock_fault: brain.stuck_lock(),
                        maintenance_fault: brain.stuck_maintenance(),
                        meaning_fault: meaning_fault(brain),
                        tending_fault: gardener.fault(),
                        taking_out_fault: taking_out::fault(&data),
                        backup_fault: backed_up.as_deref().and_then(settings::Backup::fault),
                    })
                }
            }),
            self.tends(Effect::Reads, |gardener, _: TendingShow| {
                Ok(gardener.shown())
            }),
            self.tends(Effect::Writes, |gardener, asked: TendingRun| {
                gardener.tend(asked.job.as_deref(), asked.trial)
            }),
            self.runs(Effect::Writes, |brain, _: PagePull| {
                let (commits, checked) = brain.pull()?;
                Ok(PagesPulled {
                    commits,
                    warnings: wire::findings(checked.warnings),
                    unpushed: brain.unpushed().map(wire::unpushed),
                })
            }),
            self.runs(Effect::Writes, |brain, asked: KeptClear| {
                let cleared = brain.clear(asked.edit.as_deref())?;
                Ok(KeptCleared {
                    files: cleared.files,
                    bytes: cleared.bytes,
                    stayed: cleared.stayed,
                })
            }),
            self.runs(Effect::Writes, |brain, asked: WriteSettle| {
                let how = match asked.how {
                    Settling::Finish => Settle::Finish,
                    Settling::Undo => Settle::Undo,
                    Settling::Keep => Settle::Keep,
                };
                Ok(wire::written(
                    brain,
                    brain.settle(&asked.id, how, asked.local)?,
                ))
            }),
        ]
    }
}

impl Server {
    /// The command that has the user's coding agent answer. When nobody
    /// waits for the answer any more, the agent is ended.
    fn asks<C>(&self, question: fn(C) -> String) -> Command
    where
        C: TypedCommand<Output = QuestionAnswered> + JsonSchema + Send,
    {
        self.asking(move |asker, brain, asked| async move {
            asker.answer(brain, &question(asked)).await
        })
    }

    /// The command that `run` answers with the user's coding agent.
    fn asking<C, F, Fut>(&self, run: F) -> Command
    where
        C: TypedCommand + JsonSchema + Send,
        C::Output: JsonSchema,
        F: Fn(Arc<ask::Asker>, Arc<Brain>, C) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<C::Output, Error>> + Send + 'static,
    {
        let (brain, asker) = (self.brain.clone(), self.asker.clone());
        let folders = self.folders.clone();
        Command::for_request(Effect::Reads, move |asked: C| {
            let answer = run(asker.clone(), brain.clone(), asked);
            let folders = folders.clone();
            async move { answer.await.map_err(|error| told(error, &folders)) }
        })
        // The agent's model is not on this machine.
        .open_world()
        .with_error_status(status)
    }

    /// The command whose answer `run` reads from the pages.
    fn reads<C, F>(&self, run: F) -> Command
    where
        C: TypedCommand + JsonSchema + Send,
        C::Output: JsonSchema,
        F: Fn(&Brain, C) -> Result<C::Output, Error> + Send + Sync + 'static,
    {
        self.runs(Effect::Reads, run)
    }

    fn runs<C, F>(&self, effect: Effect, run: F) -> Command
    where
        C: TypedCommand + JsonSchema + Send,
        C::Output: JsonSchema,
        F: Fn(&Brain, C) -> Result<C::Output, Error> + Send + Sync + 'static,
    {
        runs(&self.brain, &self.folders, effect, run)
    }

    /// The command that `run` does with the gardener.
    fn tends<C, F>(&self, effect: Effect, run: F) -> Command
    where
        C: TypedCommand + JsonSchema + Send,
        C::Output: JsonSchema,
        F: Fn(&gardener::Gardener, C) -> Result<C::Output, Error> + Send + Sync + 'static,
    {
        runs(&self.gardener, &self.folders, effect, run)
    }
}

/// The command that `run` does with `of`, off the server's own threads. One
/// that began is done to its end, also when nobody waits for the answer.
fn runs<T, C, F>(of: &Arc<T>, folders: &Arc<[String]>, effect: Effect, run: F) -> Command
where
    T: Send + Sync + 'static,
    C: TypedCommand + JsonSchema + Send,
    C::Output: JsonSchema,
    F: Fn(&T, C) -> Result<C::Output, Error> + Send + Sync + 'static,
{
    let (of, folders, run) = (of.clone(), folders.clone(), Arc::new(run));
    Command::for_request(effect, move |asked: C| {
        let (of, folders, run) = (of.clone(), folders.clone(), run.clone());
        async move {
            // The chat that a call is from goes with it.
            mcp::blocking(move || run(&of, asked))
                .await
                .unwrap_or_else(|error| Err(Error::new("brain_failed", error.to_string())))
                .map_err(|error| told(error, &folders))
        }
    })
    .with_error_status(status)
}

/// The folders `own` and those above them that are more than a disk's top,
/// the longest first.
fn folders<'a>(own: impl Iterator<Item = &'a PathBuf>) -> Arc<[String]> {
    let mut all: Vec<String> = own
        .flat_map(|folder| {
            (folder.ancestors()).filter(move |it| {
                let is_own = it == folder && it.parent().is_some();
                is_own || it.components().count() > 2
            })
        })
        .map(|folder| folder.display().to_string())
        .collect();
    all.sort_by_key(|folder| std::cmp::Reverse(folder.len()));
    all.dedup();
    all.into()
}

/// `error` as its caller is told it: a chat outside this machine hears of no
/// folder on it.
fn told(mut error: Error, folders: &[String]) -> Error {
    if !mcp::through_connectors() {
        return error;
    }
    // These have what Git said, or how the user mends it on this machine.
    let words = match error.code.as_str() {
        GIT_BUSY => "nothing was changed: the brain is busy with another change; try again soon",
        STAGED_OTHERWISE => {
            "nothing was changed: somebody has begun another change to this page in Git; try again \
             once it is committed"
        }
        WRITE_STOPPED => {
            "nothing was changed: an earlier write to this page was stopped, and waits for the \
             user to settle it"
        }
        COMMIT_UNCLEAR => {
            "nothing was changed: an earlier commit was cut off, and waits for the user to settle it"
        }
        "no_repository" => "nothing was changed: the brain's pages are not in Git",
        _ => {
            for folder in folders {
                error.message = error.message.replace(folder, "…");
            }
            return error;
        }
    };
    Error::new(error.code, words)
}

fn write(brain: &Brain, asked: PageWrite) -> Result<PageWritten, Error> {
    let from = match (asked.new, &asked.base, asked.replace) {
        (true, None, false) => From::Nothing,
        (false, Some(base), false) => From::Version(base),
        (false, None, true) => From::Anything,
        (true, None, true) => From::AnythingOrNothing,
        (false, None, false) => From::Unsaid,
        _ => {
            let message = "say one of new, base and replace, or new with replace";
            return Err(Error::new("bad_request", message));
        }
    };
    let text = by().signs(&asked.message);
    let message = message(&text, asked.local);
    let done = brain.write(&asked.path, &asked.text, message, from)?;
    Ok(wire::written(brain, done))
}

fn edit(brain: &Brain, asked: PageEdit) -> Result<PageWritten, Error> {
    let edits: Vec<_> = (asked.edits.into_iter())
        .map(|edit| (edit.old_text, edit.new_text))
        .collect();
    let text = by().signs(&asked.message);
    let message = message(&text, asked.local);
    let done = brain.edit(&asked.page, &edits, message)?;
    Ok(wire::written(brain, done))
}

fn made(brain: &Brain, path: String, was_there: bool) -> PageMade {
    PageMade {
        file: brain.file(&path).display().to_string(),
        path,
        was_there,
    }
}

/// Who the current call is by: the chat of its token, the one Swarm says it
/// passes on, or the agent's session that the call says it is from.
fn by() -> By {
    let chat = mcp::connector_set().or_else(mcp::chat);
    let agent = match chat {
        Some(_) => None,
        None => ahjo_node_kit::from::sender().map(|session| session.label()),
    };
    By { chat, agent }
}

/// The section of `text` called `name`. Where not exactly one is, the refusal
/// lists those there are, each with what `place` says of the text before it.
fn one_section<'a>(
    text: &'a str,
    name: &str,
    place: impl Fn(&str) -> String,
) -> Result<Section<'a>, Error> {
    let all = match section(text, name) {
        Ok(one) => return Ok(one),
        Err(all) => all,
    };
    let named = all.iter().filter(|one| one.name == name.trim()).count();
    let has = match named {
        0 => format!("the page has no section \"{name}\""),
        named => format!("the page has {named} sections \"{name}\""),
    };
    let mut message = match all.len() {
        0 => format!("{has}, nor any other"),
        _ => format!("{has}; those it has:"),
    };
    for one in all.iter().take(LISTED) {
        message.push_str(&format!("\n{}  ({})", one.name, place(&text[..one.at])));
    }
    if all.len() > LISTED {
        message.push_str(&format!("\nand {} more", all.len() - LISTED));
    }
    Err(Error::new(SECTION_UNCLEAR, message))
}

/// When each page found was last changed. A search answers without it too.
fn changed_on(brain: &Brain, found: &[Found]) -> Vec<Option<String>> {
    let paths: Vec<&str> = found.iter().map(|one| one.page.path.as_str()).collect();
    (brain.changed_on(&paths)).unwrap_or_else(|_| vec![None; paths.len()])
}

fn message(text: &str, is_local: bool) -> Message<'_> {
    Message {
        text,
        is_local,
        is_trial: false,
    }
}

/// A commit that names nothing hears what there is to name.
fn unnamed(brain: &Brain) -> Error {
    let changed = brain.uncommitted().unwrap_or_default();
    let mut message = "name the paths you changed: brain commit -m <message> <paths>".to_owned();
    if !changed.is_empty() {
        message.push_str("\nchanged in the brain now (may include other agents' work):");
        for path in changed.iter().take(LISTED) {
            message.push_str(&format!("\n{path}"));
        }
        if changed.len() > LISTED {
            message.push_str(&format!("\nand {} more", changed.len() - LISTED));
        }
    }
    Error::new("bad_request", message)
}

/// How many changed files, or sections, a refusal names.
const LISTED: usize = 50;

/// Settles what an interrupted commit left in the brain at `places`, with no
/// server running, and says what that was.
pub fn repair(places: &Places) -> Result<Option<String>, Error> {
    ahjo_brain_engine::repair(&places.pages)
}

fn status(error: &Error) -> Option<StatusCode> {
    Some(match error.code.as_str() {
        UNKNOWN_PAGE | UNKNOWN_VERSION | UNKNOWN_EDIT | UNKNOWN_WRITE | UNKNOWN_SIGN => {
            StatusCode::NOT_FOUND
        }
        STAGED_OTHERWISE | GIT_BUSY | COMMIT_UNCLEAR | PAGE_CHANGED | PAGE_EXISTS | PAGE_EDITED
        | EDIT_UNCLEAR | SECTION_UNCLEAR | WRITE_STOPPED | "no_repository" | "no_remote"
        | "pull_refused" | "merge_conflict" | "tending" | NO_AGENT | JUDGED_UNREADABLE => {
            StatusCode::CONFLICT
        }
        "no_inbox" => StatusCode::CONFLICT,
        "no_source" => StatusCode::NOT_FOUND,
        CHECK_REFUSED => StatusCode::UNPROCESSABLE_ENTITY,
        BASE_REQUIRED => StatusCode::PRECONDITION_REQUIRED,
        AGENT_FAILED => StatusCode::BAD_GATEWAY,
        UNREADABLE_PAGE | "no_pages_folder" | "index_failed" | "brain_failed" | "git_failed"
        | "source_failed" | "commit_unfinished" => StatusCode::INTERNAL_SERVER_ERROR,
        _ => return None,
    })
}
