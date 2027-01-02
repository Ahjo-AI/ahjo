//! The session commands, each an MCP tool and an `ahjo session <verb>`,
//! through the hub: list, read a screen or the whole history, search, send
//! text or keys, launch or copy, rename, kill, mark a report seen, and turn
//! tmux's mouse mode on or off.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use ahjo_core::{Error, NodeId, TypedCommand};
use ahjo_node_kit::{Command, Effect};
use ahjo_terminals_contract::{
    COMMAND_FAILED, MAX_SEND, NO_AGENT, NO_PANE, NO_SESSION, NOT_SUBMITTED, PANE_INPUT_BLOCKED,
    commands::*,
};
use anyhow::{Context, Result, bail};
use futures_util::{StreamExt, stream};
use schemars::JsonSchema;

use crate::launch::Launch;
use crate::launcher::Launcher;
use crate::{agent, hub::Hub, hub::Meets};
use ahjo_term::control::PaneId;
use ahjo_term::engine::SessionInfo;
use ahjo_term::search::{self, Target};

/// What the commands reach.
pub(crate) struct Ctx {
    pub node: NodeId,
    pub hub: Arc<Hub>,
    pub launcher: Arc<Launcher>,
    pub projects: Arc<crate::projects::Projects>,
    pub flags: Arc<crate::flags::Catalogue>,
    pub timings: crate::Timings,
    /// The node's commands, to ask Files what a chat may reach.
    pub files: ahjo_node_kit::mcp::Commands,
    /// What says whether an issue is there; none while Issues is off.
    pub issues: Option<Arc<dyn ahjo_issue_contract::Resolver>>,
}

impl Ctx {
    /// The issue `written` names, refused when there is none.
    pub async fn issue(&self, written: &str) -> Result<ahjo_issue_contract::Found> {
        let issues = (self.issues.as_ref())
            .context("Issues is off on this node, so no session can be given an issue")?;
        (issues.existing(written.trim()).await).map_err(|error| anyhow::anyhow!(error.message))
    }
}

/// The command `C` names, run by `call` once the hub is ready.
fn command<C, Fut>(ctx: &Arc<Ctx>, effect: Effect, call: fn(Arc<Ctx>, C) -> Fut) -> Command
where
    C: TypedCommand + JsonSchema + Send + 'static,
    C::Output: JsonSchema,
    Fut: Future<Output = Result<C::Output>> + Send + 'static,
{
    let ctx = ctx.clone();
    Command::for_request(effect, move |args| {
        let ctx = ctx.clone();
        async move {
            ctx.hub.ready().await.map_err(failed)?;
            call(ctx, args).await.map_err(failed)
        }
    })
}

/// The error of naming a pane that the session of this name does not have.
#[derive(Debug)]
struct NoPane(String);

impl std::fmt::Display for NoPane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "session {} has no such pane", self.0)
    }
}

impl std::error::Error for NoPane {}

fn failed(error: anyhow::Error) -> Error {
    let code = if error.is::<ahjo_term::engine::PaneInputBlocked>()
        || error.is::<ahjo_term::engine::Asked>()
        || error.is::<ahjo_term::engine::Drafted>()
    {
        PANE_INPUT_BLOCKED
    } else if error.is::<ahjo_term::engine::NotSubmitted>() {
        NOT_SUBMITTED
    } else if error.is::<ahjo_term::engine::HarnessGone>() {
        NO_AGENT
    } else if error.is::<ahjo_term::NoSession>() {
        NO_SESSION
    } else if error.is::<NoPane>() {
        NO_PANE
    } else {
        COMMAND_FAILED
    };
    Error::new(code, format!("{error:#}"))
}

pub(crate) fn commands(ctx: &Arc<Ctx>) -> Vec<Command> {
    vec![
        session_list_launch_flags(ctx),
        session_list_folders(ctx),
        launcher_list(ctx),
        project_list(ctx),
        session_list_windows(ctx),
        command(ctx, Effect::Reads, list_sessions),
        command(ctx, Effect::Reads, read),
        command(ctx, Effect::Writes, send_text),
        // It adds a session and overwrites nothing. That the agent may then
        // do anything is not what an effect says (SECURITY.md).
        command(ctx, Effect::Writes, agent::launch),
        command(ctx, Effect::Writes, copy),
        command(ctx, Effect::Reads, search),
        command(ctx, Effect::Writes, keys),
        command(ctx, Effect::Sets, edit),
        command(ctx, Effect::Destroys, kill),
        command(ctx, Effect::Sets, mouse),
        command(ctx, Effect::Sets, seen),
        command(ctx, Effect::Reads, agent::show),
        command(ctx, Effect::Reads, agent::wait),
        command(ctx, Effect::Writes, agent::reply),
        command(ctx, Effect::Reads, agent::find_project),
    ]
}

fn session_list_launch_flags(ctx: &Arc<Ctx>) -> Command {
    let catalogue = ctx.flags.clone();
    Command::for_request(Effect::Reads, move |args: SessionListLaunchFlags| {
        let catalogue = catalogue.clone();
        async move {
            crate::flags::get_flags(&catalogue, &args.harness)
                .await
                .map(|flags| SessionLaunchFlagsListed { flags })
        }
    })
}

fn launcher_list(ctx: &Arc<Ctx>) -> Command {
    let launcher = ctx.launcher.clone();
    Command::for_request(Effect::Reads, move |_: ListLauncher| {
        let launcher = launcher.get();
        async move { Ok(harnesses(&launcher)) }
    })
}

/// The launcher's agents in its order: every harness but the shell.
fn harnesses(launcher: &crate::launch::Config) -> LauncherListed {
    LauncherListed {
        harnesses: launcher
            .harnesses
            .iter()
            .filter(|h| h.id != crate::launch::SHELL)
            .map(|h| LauncherHarness {
                id: h.id.clone(),
                command: h.command.clone(),
                flags: h.flags.clone(),
            })
            .collect(),
    }
}

fn session_list_folders(ctx: &Arc<Ctx>) -> Command {
    let home = ctx.hub.home().map(ToOwned::to_owned);
    let files = ctx.files.clone();
    Command::for_request(Effect::Reads, move |args: SessionListFolders| {
        let (home, files) = (home.clone(), files.clone());
        async move {
            let listed = list_folders(&args.path, home.as_deref()).await?;
            served_to_this_call(&files, &args.path, home.as_deref(), listed).await
        }
    })
}

/// Through the connectors' door, a folder is listed only where Files
/// would serve it to that call: under its roots and not withheld from
/// connectors, and only the folders in it Files would serve too
/// (ahjo-2vrb). Asked of Files as `file_stat`, which runs as part of this
/// call.
async fn served_to_this_call(
    files: &ahjo_node_kit::mcp::Commands,
    path: &str,
    home: Option<&Path>,
    listed: SessionFoldersListed,
) -> Result<SessionFoldersListed, Error> {
    if !ahjo_node_kit::mcp::through_connectors() {
        return Ok(listed);
    }
    let folder = crate::launch::resolve_folder(path.trim(), home, false)
        .map_err(|e| Error::new(COMMAND_FAILED, format!("{e:#}")))?;
    let mut paths = vec![folder.to_string_lossy().into_owned()];
    paths.extend(
        (listed.folders.iter()).map(|name| folder.join(name).to_string_lossy().into_owned()),
    );
    let stated = files
        .call(
            "terminals",
            &ahjo_files_contract::commands::FileStat { paths },
        )
        .await?;
    if !matches!(stated.times.first(), Some(Some(_))) {
        // Files says why.
        let path = Some(folder.to_string_lossy().into_owned());
        let list = ahjo_files_contract::commands::FileList {
            path,
            ..Default::default()
        };
        files.call("terminals", &list).await?;
    }
    let folders = (listed.folders.into_iter())
        .zip(stated.times.into_iter().skip(1))
        .filter_map(|(name, time)| time.map(|_| name))
        .collect();
    Ok(SessionFoldersListed { folders })
}

/// The folders in `path`, absolute or under `~`, sorted by name.
async fn list_folders(path: &str, home: Option<&Path>) -> Result<SessionFoldersListed, Error> {
    let path = match path.trim() {
        "" => return Err(Error::new(COMMAND_FAILED, "A folder is required")),
        p => crate::launch::resolve_folder(p, home, false)
            .map_err(|e| Error::new(COMMAND_FAILED, format!("{e:#}")))?,
    };
    let result = async {
        let mut entries = tokio::fs::read_dir(&path).await?;
        let mut names = Vec::new();
        while let Some(entry) = entries.next_entry().await? {
            if tokio::fs::metadata(entry.path())
                .await
                .is_ok_and(|m| m.is_dir())
            {
                names.push(entry.file_name().to_string_lossy().into_owned());
            }
        }
        names.sort();
        Ok::<_, std::io::Error>(names)
    }
    .await;
    result
        .map(|folders| SessionFoldersListed { folders })
        .map_err(|error| {
            Error::new(
                COMMAND_FAILED,
                format!("Cannot list {}: {error}", path.display()),
            )
        })
}

fn project_list(ctx: &Arc<Ctx>) -> Command {
    let projects = ctx.projects.clone();
    Command::for_request(Effect::Reads, move |args: ListProjects| {
        let projects = projects.clone();
        async move {
            let projects = projects.list().await;
            Ok(ProjectsListed {
                projects: projects
                    .iter()
                    .filter(|p| args.retired || !p.retired())
                    .cloned()
                    .collect(),
            })
        }
    })
}

fn session_list_windows(ctx: &Arc<Ctx>) -> Command {
    let ctx = ctx.clone();
    Command::for_request(Effect::Reads, move |args: SessionListWindows| {
        let ctx = ctx.clone();
        async move {
            let session = find(&ctx, &args.session)
                .map_err(|error| Error::new(COMMAND_FAILED, format!("{error:#}")))?;
            ctx.hub
                .windows(&session.id)
                .await
                .map(|windows| {
                    let windows = windows
                        .into_iter()
                        .map(|w| TerminalWindow {
                            index: w.index,
                            name: w.name,
                            pane: w.pane,
                            cwd: w.cwd,
                        })
                        .collect::<Vec<_>>();
                    SessionWindowsListed { windows }
                })
                .map_err(|error| Error::new(COMMAND_FAILED, format!("{error:#}")))
        }
    })
}

async fn copy(ctx: Arc<Ctx>, args: SessionCopy) -> Result<SessionLaunched> {
    let source = find(&ctx, &args.session)?;
    let facts = source
        .facts
        .as_ref()
        .context("session facts are not yet available")?;
    if facts.path.trim().is_empty() {
        bail!("Working directory unavailable");
    }
    let launcher = ctx.launcher.get();
    let index = ahjo_terminals_contract::session_copy::harness_index(
        &facts.command,
        launcher.harnesses.iter().map(|h| h.command.as_str()),
    )
    .context("Running command is not a recognized harness")?;
    let harness = &launcher.harnesses[index];
    let sessions = ctx.hub.sessions();
    let taken: Vec<&str> = sessions
        .iter()
        .filter(|s| s.user == source.user)
        .map(|s| s.name.as_str())
        .collect();
    let name = ahjo_terminals_contract::session_copy::next_name(&source.name, &taken);
    let launch = Launch {
        harness: harness.id.clone(),
        folder: facts.path.clone(),
        name: name.clone(),
        flags: harness.flags.clone(),
        user: source.user.unwrap_or_default(),
        install_completion_hooks: args.install_completion_hooks.unwrap_or_default(),
        size: crate::agent::grid(args.cols, args.rows)?,
        issue: None,
    };
    let (session, warning) = ctx.hub.launch(&launcher, &launch).await?;
    Ok(SessionLaunched {
        node: ctx.node.clone(),
        session,
        name,
        folder: launch.folder,
        harness: launch.harness,
        warning,
        brief: None,
    })
}

async fn list_sessions(ctx: Arc<Ctx>, args: SessionList) -> Result<SessionsListed> {
    let mut listed = ctx.hub.sessions();
    ctx.hub.read_places(&listed).await;
    if let Some(project) = &args.project {
        let project = agent::project(&ctx, project).await?;
        listed.retain(|info| {
            let place = ctx.hub.place(info);
            place.project.is_some_and(|p| p.folder == project)
        });
    }
    let limit = match args.limit {
        Some(0) => bail!("limit is how many sessions a page holds: at least 1"),
        Some(limit) => limit as usize,
        None if ahjo_node_kit::mcp::through_connectors() => CHAT_PAGE,
        None => usize::MAX,
    };
    // A page starts after the session its cursor names, wherever that
    // session's state has taken it since.
    let start = match &args.cursor {
        None => 0,
        Some(cursor) => match listed.iter().position(|info| info.id == *cursor) {
            Some(at) => at + 1,
            None => bail!(
                "{cursor:?} is not a cursor this listing gave, or its session is gone; list \
                 again without cursor"
            ),
        },
    };
    // Reading a state reads a screen, so only a listing by state reads all.
    let every = listed.len();
    if args.state.is_none() {
        listed.drain(..start);
        listed.truncate(limit);
    }
    let mut reports = ctx.hub.events(&listed);
    let mut sessions: Vec<SessionSummary> = stream::iter(listed.into_iter().map(|info| {
        let report = reports.remove(&info.id);
        let ctx = &ctx;
        async move { session_summary(ctx, info, report).await }
    }))
    .buffered(8)
    .collect()
    .await;
    let (total, more) = match args.state {
        None => (every, start + sessions.len() < every),
        Some(state) => {
            let total = sessions.iter().filter(|s| s.state == state).count();
            sessions.drain(..start);
            sessions.retain(|s| s.state == state);
            let more = sessions.len() > limit;
            sessions.truncate(limit);
            (total, more)
        }
    };
    let is_summary = ahjo_node_kit::mcp::summary(args.full);
    let mut sessions: Vec<ListedSession> = (sessions.into_iter())
        .map(|session| match is_summary {
            true => ListedSession::Line(line(session)),
            false => ListedSession::Full(Box::new(session)),
        })
        .collect();
    let is_cut =
        is_summary && args.limit.is_none() && ahjo_node_kit::mcp::fit(&mut sessions, CHAT_BYTES);
    let more = more || is_cut;
    let last = sessions.last().map(|session| match session {
        ListedSession::Line(session) => session.id.clone(),
        ListedSession::Full(session) => session.id.clone(),
    });
    let left_out = [
        (is_summary && more).then(|| "more sessions: next_cursor as cursor, or limit".to_owned()),
        (is_summary && !sessions.is_empty()).then(|| {
            "panes, folders, created, active, dedicated, reports already seen and the ends of \
                 long ones: full"
                .to_owned()
        }),
    ];
    Ok(SessionsListed {
        node: ctx.node.clone(),
        sessions,
        total,
        next_cursor: last.filter(|_| more),
        unlisted: ctx.hub.unlisted(),
        shortened: ahjo_node_kit::mcp::shortened(left_out.into_iter().flatten()),
    })
}

/// A session in short, for a chat: 20 of them whole were 8 KB
/// (ahjo-k1dq.14).
fn line(session: SessionSummary) -> SessionLine {
    let unseen = session.report.filter(|report| !report.seen);
    SessionLine {
        id: session.id,
        name: session.name,
        user: session.user,
        harness: session.harness,
        state: session.state,
        last_output: session.last_output,
        project: session.project.map(|project| project.name),
        issue: (session.issue).map(|issue| ahjo_issue_contract::list::short(&issue)),
        report: unseen.map(|SessionReport { report, .. }| {
            let kind = match report.kind {
                ReportKind::Finished => "finished",
                ReportKind::NeedsInput => "needs input",
            };
            format!(
                "{kind}: {}",
                ahjo_node_kit::mcp::cut(&report.summary, REPORT)
            )
        }),
    }
}

/// The most characters of a report that a session's line gives.
const REPORT: usize = 80;

/// How many sessions a chat's connector gives at a time when the call names
/// no limit: a whole list was 27 KB to say whether anything runs
/// (ahjo-k1dq.10).
const CHAT_PAGE: usize = 20;

/// The most bytes they take in its answer, so that long names and reports
/// make a shorter page and no longer answer.
const CHAT_BYTES: usize = 4_700;

async fn session_summary(
    ctx: &Ctx,
    info: SessionInfo,
    report: Option<crate::agent_events::Event>,
) -> SessionSummary {
    let (harness, state) = agent::session_state(ctx, &info).await;
    let place = ctx.hub.place(&info);
    let (issue, dedicated) = info.facts.as_ref().map_or((None, false), |facts| {
        (facts.issue.clone(), facts.dedicated)
    });
    let panes = info
        .panes
        .iter()
        .map(|pane| PaneSummary {
            id: pane.id,
            cols: pane.cols,
            rows: pane.rows,
            waiting: info
                .waiting
                .iter()
                .find(|(id, _)| *id == pane.id)
                .map(|(_, question)| question.clone()),
        })
        .collect();
    let last_output = info
        .activity
        .last_output
        .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
        .map(|since| since.as_secs());
    SessionSummary {
        created: info.facts.as_ref().and_then(|facts| facts.created),
        id: info.id,
        name: info.name,
        user: info.user,
        active: info.activity.active,
        last_output,
        harness,
        state,
        panes,
        report: report.map(|event| SessionReport {
            report: agent::report_summary(&event),
            seen: event.seen,
        }),
        launch_folder: place.launch_folder,
        project: place.project,
        issue,
        dedicated,
    }
}

/// A pane's visible text, once the node has begun following it.
pub(crate) async fn visible(ctx: &Ctx, pane: PaneId) -> Result<String> {
    let mut changed = ctx.hub.watch();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if let Some(text) = ctx.hub.text(pane) {
                break Ok(text);
            }
            let (server, _) = ctx.hub.pane(pane).context("the pane went")?;
            server.answers()?;
            changed.changed().await.context("session stream closed")?;
        }
    })
    .await
    .context("the pane is still being read from tmux; try again")?
}

async fn read(ctx: Arc<Ctx>, args: SessionRead) -> Result<SessionReadout> {
    let all = args.all.unwrap_or_default();
    if all && args.lines.is_some() {
        bail!("give lines or all, not both");
    }
    let (session, pane) = target(&ctx, &args.session, args.pane).await?;
    let (server, own) = ctx.hub.pane(pane).context("the pane went")?;
    let input_blocked = server.engine.input_blocked(own).await?;
    let of_answer = (args.cursor.as_deref()).filter(|cursor| cursor.starts_with(ANSWER));
    let mut answered = None;
    let (cut, next_cursor, text) = if let Some(cursor) = of_answer {
        let (_, state) = agent::session_state(&ctx, &session).await;
        let asks = state == SessionState::NeedsInput;
        let answer = agent::kept_answer(&ctx, &session, asks)
            .await
            .map_err(|why| {
                anyhow::anyhow!("{}: {why}; read its screen without cursor", session.name)
            })?;
        let lines: Vec<_> = answer.text.trim_end().lines().collect();
        let cursor = Some(cursor).filter(|cursor| *cursor != ANSWER);
        let part = portion(&lines, &session, ANSWER, cursor, args.lines, 0)?;
        answered = Some((answer.at, agent::maybe_old(answer.at, &session.activity)));
        part
    } else if all || args.lines.is_some() || args.cursor.is_some() {
        let capture = search::capture(server.backend(), own).await?;
        let plain = strip_escapes(&capture);
        let lines: Vec<_> = plain.trim_end().lines().collect();
        let of = pane.to_string();
        portion(&lines, &session, &of, args.cursor.as_deref(), args.lines, 0)?
    } else {
        (None, None, visible(&ctx, pane).await?.trim_end().into())
    };
    Ok(SessionReadout {
        node: ctx.node.clone(),
        session: session.id,
        pane,
        cut,
        next_cursor,
        input_blocked,
        answered_at: answered.as_ref().map(|(at, _)| *at),
        maybe_old: answered.and_then(|(_, old)| old),
        text,
    })
}

/// The cursor of an agent's whole last answer, and what begins those of its
/// parts.
pub(crate) const ANSWER: &str = "answer";

/// The part of `lines` that ends at `cursor`, or at their end: what it leaves
/// out, the cursor of the lines above it, and its text. `of` says what the
/// lines are: a pane, or [`ANSWER`]; `taken` is what else is in a chat's
/// answer beside them, in bytes.
pub(crate) fn portion(
    lines: &[&str],
    session: &SessionInfo,
    of: &str,
    cursor: Option<&str>,
    count: Option<usize>,
    taken: usize,
) -> Result<(Option<String>, Option<String>, String)> {
    let total = lines.len();
    let whole = Place {
        line: total,
        byte: 0,
    };
    let end = match cursor {
        None => whole,
        Some(cursor) => Place::read(cursor, &session.id, of, lines).with_context(|| {
            format!(
                "cursor {cursor:?} fits nothing {} shows now: it is of another session or \
                 pane, or the lines have changed; start again {}",
                session.name,
                match of {
                    ANSWER => "with cursor \"answer\"",
                    _ => "without cursor",
                }
            )
        })?,
    };
    let is_chat = ahjo_node_kit::mcp::summary(None);
    let most = match is_chat {
        true => CHAT_PART.saturating_sub(taken).max(CHAT_PART / 10),
        false => usize::MAX,
    };
    let (start, text) = part(lines, end, count.unwrap_or(usize::MAX), most);
    let next = (start > Place::default()).then(|| start.cursor(&session.id, of, lines));
    let last = end.line + usize::from(end.byte > 0);
    let cut = (next.is_some() || end < whole).then(|| match (&next, cursor) {
        (_, None) if !is_chat => format!(
            "the newest {} of {total} lines; --lines <n> or --all for more",
            last - start.line
        ),
        (None, _) => format!("lines 1 to {last} of {total}: the first there are"),
        (Some(next), _) => format!(
            "lines {} to {last} of {total}{}; for what is above, the same call with cursor {next}",
            start.line + 1,
            match start.byte {
                0 => "",
                _ => ", the first of them from within: it begins in the part above",
            }
        ),
    });
    Ok((cut, next, text))
}

/// The most bytes of lines that a chat gets in one answer of `session read`:
/// its client cuts a long answer, and the whole scrollback was 70 KB
/// (ahjo-8zt8.10).
const CHAT_PART: usize = 10_000;

/// A place in a pane's lines, between two parts of them: so many whole lines
/// are above it, and so many bytes of the next.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Place {
    line: usize,
    byte: usize,
}

impl Place {
    /// The cursor of this place: what the lines are of, the place, and a hash of the
    /// session and every line above, by which [`Place::read`] knows
    /// whether they still stand there.
    fn cursor(self, session: &str, of: &str, lines: &[&str]) -> String {
        let above = &lines[..self.line];
        let within = lines.get(self.line).map_or("", |line| &line[..self.byte]);
        let mut hasher = DefaultHasher::new();
        (session, above, within).hash(&mut hasher);
        let hash = hasher.finish() as u32;
        format!("{of}.{}.{}.{hash:08x}", self.line, self.byte)
    }

    /// The place of `cursor`, if it is one of these lines as they are now.
    fn read(cursor: &str, session: &str, of: &str, lines: &[&str]) -> Option<Place> {
        let mut fields = cursor.trim().split('.').skip(1);
        let mut number = || fields.next()?.parse().ok();
        let (line, byte) = (number()?, number()?);
        let place = Place { line, byte };
        let is_in = match lines.get(line) {
            Some(line) => line.is_char_boundary(byte),
            None => line == lines.len() && byte == 0,
        };
        (is_in && place.cursor(session, of, lines) == cursor.trim()).then_some(place)
    }
}

/// The part of `lines` that ends at `end`: at most `count` lines that take at
/// most `most` bytes in an answer, and where it starts. A line too long for a
/// part of its own is split.
fn part(lines: &[&str], end: Place, count: usize, most: usize) -> (Place, String) {
    let mut start = end;
    let mut taken = 0;
    let mut pieces = Vec::new();
    while pieces.len() < count && start > Place::default() {
        let (line, piece) = match start.byte {
            0 => (start.line - 1, lines[start.line - 1]),
            byte => (start.line, &lines[start.line][..byte]),
        };
        // A string's quotes stand for the two bytes of its line break.
        let size = ahjo_node_kit::mcp::size(&piece);
        if size <= most - taken {
            taken += size;
            pieces.push(piece);
            start = Place { line, byte: 0 };
            continue;
        }
        if pieces.is_empty() {
            let mut left = most.saturating_sub(2);
            let fits = piece.char_indices().rev().take_while(|(_, c)| {
                let size = ahjo_node_kit::mcp::size(c) - 2;
                let fits = size <= left;
                left = left.saturating_sub(size);
                fits
            });
            let byte = fits.last().map_or(0, |(at, _)| at);
            pieces.push(&piece[byte..]);
            start = Place { line, byte };
        }
        break;
    }
    pieces.reverse();
    (start, pieces.join("\n"))
}

async fn send_text(ctx: Arc<Ctx>, args: SessionSend) -> Result<SessionSent> {
    let (session, pane) = target(&ctx, &args.session, args.pane).await?;
    if let Some(created) = args.created {
        let (server, id) = ctx.hub.session(&session.id)?;
        crate::launch::check_made(server.backend(), id, created).await?;
    }
    let enter = args.enter.unwrap_or(true);
    let agent_only = args.agent_only.unwrap_or(false);
    // Text left unsubmitted is a draft for whoever finishes it, unnamed.
    let to_agent = enter && agent::runs_agent(&ctx, pane).await?;
    let text = agent::said(args.text, args.issue.as_deref(), to_agent)?;
    if to_agent {
        // Not a press in an app, which says neither: the app waits seconds
        // for its answer, and would say of a later one that it failed.
        let waits = args.wait_for_draft.unwrap_or(false) || ahjo_node_kit::from::sender().is_some();
        if waits {
            agent::draft_gone(&ctx, pane).await?;
        }
    }
    // Enter alone sends what the user has half written: only their own press may.
    if to_agent && text.is_empty() && !ahjo_node_kit::from::by_user() {
        agent::spares_draft(&ctx, pane).await?;
    }
    let meets = match agent_only {
        true => Meets::Agent,
        false => Meets::Composer,
    };
    let sent = ctx.hub.deliver_as(pane, text, enter, meets, None).await?;
    sent.await?;
    Ok(SessionSent {
        node: ctx.node.clone(),
        session: session.id,
        pane,
        sent: true,
    })
}

async fn search(ctx: Arc<Ctx>, args: SessionSearch) -> Result<SessionsSearched> {
    let query = &args.query;
    if query.is_empty() {
        bail!("query is empty");
    }
    let sessions = ctx.hub.sessions();
    let panes = sessions
        .iter()
        .flat_map(|s| s.panes.iter().map(|pane| pane.id))
        .filter_map(|id| {
            let (server, pane) = ctx.hub.pane(id)?;
            // Its panes would take the others' turns; `unlisted` names it.
            if server.is_silent() {
                return None;
            }
            Some(Target {
                backend: server.engine.backend().clone(),
                pane,
                id,
            })
        })
        .collect();
    let (found, mut matches) = tokio::sync::mpsc::channel(64);
    let gather = async {
        let mut all = Vec::new();
        while let Some(found) = matches.recv().await {
            all.push(found);
        }
        all
    };
    let (summary, found) = tokio::join!(search::search(panes, query, found), gather);
    let matches = found
        .into_iter()
        .filter_map(|m| {
            let session = sessions
                .iter()
                .find(|s| s.panes.iter().any(|pane| pane.id == m.pane))?;
            Some(SessionMatch {
                session: session.name.clone(),
                pane: m.pane,
                line: m.line,
                text: strip_escapes(&m.context[1]),
                before: strip_escapes(&m.context[0]),
                after: strip_escapes(&m.context[2]),
            })
        })
        .collect();
    Ok(SessionsSearched {
        node: ctx.node.clone(),
        matches,
        panes: summary.panes,
        truncated: summary.truncated,
        unlisted: ctx.hub.unlisted(),
    })
}

async fn keys(ctx: Arc<Ctx>, args: SessionSendKeys) -> Result<SessionSent> {
    let (session, pane) = target(&ctx, &args.session, args.pane).await?;
    let bytes: Vec<_> = args.keys.iter().flat_map(|key| key_bytes(key)).collect();
    if bytes.len() > MAX_SEND {
        bail!("keys come to more than {MAX_SEND} bytes");
    }
    ctx.hub.send_input(pane, bytes).await?;
    Ok(SessionSent {
        node: ctx.node.clone(),
        session: session.id,
        pane,
        sent: true,
    })
}

/// When `session` was made, as the node has it listed or else as the caller
/// says; refused when they differ.
fn made(session: &SessionInfo, said: Option<i64>) -> Result<Option<i64>> {
    let listed = session.facts.as_ref().and_then(|facts| facts.created);
    if listed.is_some() && said.is_some() && said != listed {
        bail!(ahjo_term::NoSession(ahjo_term::NOT_THAT_SESSION.into()));
    }
    Ok(listed.or(said))
}

async fn kill(ctx: Arc<Ctx>, args: SessionDelete) -> Result<SessionKilled> {
    let session = find(&ctx, &args.session)?;
    // As listed, the caller's list before the node's: tmux may have started
    // again since either, and is asked as it ends the session.
    let created = made(&session, args.created)?;
    let kept = match &args.dedicated_to {
        Some(issue) => stays(&ctx, &session.id, issue).await?,
        None => None,
    };
    let killed = kept.is_none() && !args.check;
    if killed {
        let (server, id) = ctx.hub.session(&session.id)?;
        crate::launch::delete(server.backend(), id, created).await?;
    }
    Ok(SessionKilled {
        node: ctx.node.clone(),
        session: session.id,
        killed,
        kept,
    })
}

/// Why a session started for `issue` is not to end with it, asked of its
/// server now: the list lags a mark just changed or a program just started.
/// Refused when any of it cannot be read.
async fn stays(ctx: &Ctx, session: &str, issue: &str) -> Result<Option<String>> {
    let (server, id) = ctx.hub.session(session)?;
    let (held, dedicated) = crate::launch::marks(server.backend(), id).await?;
    if !dedicated || held.as_deref() != Some(issue) {
        return Ok(Some("it is no longer dedicated to the issue".into()));
    }
    let launcher = ctx.launcher.get();
    let harnesses = || launcher.harnesses.iter().map(|h| h.command.as_str());
    let panes = ctx.hub.programs(session).await?;
    for (_, program) in &panes {
        if ahjo_terminals_contract::session_copy::harness_index(program, harnesses()).is_none() {
            return Ok(Some(format!("it runs {program}")));
        }
    }
    for (pane, program) in panes {
        if agent::works(ctx, pane, &program).await? {
            return Ok(Some("its agent is working".into()));
        }
    }
    let writes = find(ctx, session)?.activity.active;
    Ok(writes.then(|| "its agent is working".into()))
}

async fn edit(ctx: Arc<Ctx>, args: SessionEdit) -> Result<SessionRenamed> {
    let session = find(&ctx, &args.session)?;
    if args.name.is_none() && args.issue.is_none() {
        bail!("nothing to change: give the session a name or an issue");
    }
    // All that can be refused comes before the first change: an issue that
    // is not there, then a name that is taken.
    let issue = match args.issue.as_deref().map(str::trim) {
        None => None,
        Some("") => Some(None),
        Some(written) => Some(Some(ctx.issue(written).await?.reference.to_string())),
    };
    if let Some(created) = made(&session, args.created)? {
        let (server, id) = ctx.hub.session(&session.id)?;
        crate::launch::check_made(server.backend(), id, created).await?;
    }
    if let Some(name) = &args.name {
        ctx.hub.rename(&session.id, name).await?;
    }
    let dedicated = match &issue {
        Some(issue) => {
            let set = ctx.hub.set_issue(&session.id, issue.as_deref()).await;
            Some(set.with_context(|| match &args.name {
                Some(name) => format!("the session is now named {name}, but its issue was not set"),
                None => "setting the session's issue".to_owned(),
            })?)
        }
        None => None,
    };
    Ok(SessionRenamed {
        node: ctx.node.clone(),
        session: session.id,
        name: args.name.unwrap_or(session.name),
        issue: issue.flatten(),
        dedicated,
    })
}

async fn mouse(ctx: Arc<Ctx>, args: SessionEditMouse) -> Result<MouseSet> {
    let on = matches!(args.mouse, MouseMode::On);
    let mouse = ctx.hub.mouse(on).await;
    let set = MouseSet {
        node: ctx.node.clone(),
        mouse: args.mouse,
        applied: mouse.applied(),
        total: mouse.total,
        failures: mouse.failures,
    };
    if set.applied == 0 {
        bail!("{}", set.words());
    }
    Ok(set)
}

async fn seen(ctx: Arc<Ctx>, args: SessionMarkSeen) -> Result<SessionSeenResult> {
    let session = find(&ctx, &args.session)?;
    let reports = ctx.hub.events(&ctx.hub.sessions());
    let marked = reports.get(&session.id).is_some_and(|report| {
        ctx.hub
            .event_seen(&session.id, args.at.unwrap_or(report.at))
    });
    Ok(SessionSeenResult {
        node: ctx.node.clone(),
        report: marked,
        session: session.id,
    })
}

/// What pressing `key` sends: a named key's sequence, else the text itself.
fn key_bytes(key: &str) -> Vec<u8> {
    let named: &[u8] = match key {
        "Enter" => b"\r",
        "Tab" => b"\t",
        "BTab" => b"\x1b[Z",
        "Escape" => b"\x1b",
        "BSpace" => b"\x7f",
        "Space" => b" ",
        "Up" => b"\x1b[A",
        "Down" => b"\x1b[B",
        "Right" => b"\x1b[C",
        "Left" => b"\x1b[D",
        "Home" => b"\x1b[H",
        "End" => b"\x1b[F",
        "PageUp" => b"\x1b[5~",
        "PageDown" => b"\x1b[6~",
        "Delete" => b"\x1b[3~",
        _ => {
            return match key.strip_prefix("C-").map(str::as_bytes) {
                Some(&[letter]) if letter.is_ascii_alphabetic() => {
                    vec![letter.to_ascii_lowercase() - b'a' + 1]
                }
                _ => key.as_bytes().to_vec(),
            };
        }
    };
    named.to_vec()
}

/// `text` without its terminal escapes (colours and attributes).
pub(crate) fn strip_escapes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        if chars.next() == Some('[') {
            for c in chars.by_ref() {
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
        }
    }
    out
}

/// The session `session` names, by id or else by name, and its pane
/// `pane`, or else its active one ([`Hub::active_pane`]).
pub(crate) async fn target(
    ctx: &Ctx,
    wanted: &str,
    pane: Option<PaneId>,
) -> Result<(SessionInfo, PaneId)> {
    let session = find(ctx, wanted)?;
    ctx.hub.session(&session.id)?;
    let pane = match pane {
        None => ctx.hub.active_pane(&session.id).await?,
        Some(pane) if session.panes.iter().any(|entry| entry.id == pane) => pane,
        Some(_) => bail!(NoPane(wanted.to_owned())),
    };
    Ok((session, pane))
}

/// The session `wanted` names, by id or else by unique name.
pub(crate) fn find(ctx: &Ctx, wanted: &str) -> Result<SessionInfo> {
    let none = || format!("no session named {wanted}; ahjo session list shows them");
    known(ctx, wanted)?.ok_or_else(|| ahjo_term::NoSession(none()).into())
}

/// The session `wanted` names; none when there is none. Refused when that is
/// not known, as several have the name or a server could not be listed.
pub(crate) fn known(ctx: &Ctx, wanted: &str) -> Result<Option<SessionInfo>> {
    let sessions = ctx.hub.sessions();
    if let Some(session) = sessions.iter().find(|s| s.id == wanted) {
        return Ok(Some(session.clone()));
    }
    let mut named = sessions.iter().filter(|s| s.name == wanted);
    match (named.next(), named.next()) {
        (Some(session), None) => Ok(Some(session.clone())),
        (Some(_), Some(_)) => {
            bail!("several sessions are named {wanted}; give its id, as ahjo session list shows it")
        }
        (None, _) => {
            let unlisted = ctx.hub.unlisted();
            if unlisted.is_empty() {
                return Ok(None);
            }
            let unlisted: Vec<String> = unlisted.iter().map(ToString::to_string).collect();
            bail!(
                "it is not known whether there is a session {wanted}: none that could be listed \
                 has the name, and {}",
                unlisted.join("; ")
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_named_or_typed() {
        assert_eq!(key_bytes("Enter"), b"\r");
        assert_eq!(key_bytes("C-c"), [3]);
        assert_eq!(key_bytes("C-D"), [4]);
        assert_eq!(key_bytes("Up"), b"\x1b[A");
        assert_eq!(key_bytes("y"), b"y");
        assert_eq!(key_bytes("C-cat"), b"C-cat");
    }

    /// The parts of `lines`, last first, and the places they start at.
    fn parts(lines: &[&str], most: usize) -> Vec<(Place, String)> {
        let mut end = Place {
            line: lines.len(),
            byte: 0,
        };
        let mut parts = Vec::new();
        while end > Place::default() {
            let (start, text) = part(lines, end, usize::MAX, most);
            assert!(start < end, "{start:?} is not above {end:?}");
            let cursor = start.cursor("$1", "7", lines);
            assert_eq!(Place::read(&cursor, "$1", "7", lines), Some(start));
            parts.push((start, text));
            end = start;
        }
        parts
    }

    #[test]
    fn a_line_too_long_for_a_part_is_split_and_nothing_is_lost() {
        let long = "sää \"quoted\" \\ ".repeat(500);
        let lines = ["first", &long, "", "last"];
        let mut whole = String::new();
        let parts = parts(&lines, 1000);
        assert!(parts.len() > 7, "{}", parts.len());
        for (start, text) in parts.iter().rev() {
            assert!(ahjo_node_kit::mcp::size(text) <= 1000);
            // Each part but the topmost goes on where the one above ended.
            if *start > Place::default() && start.byte == 0 {
                whole.push('\n');
            }
            whole.push_str(text);
        }
        assert_eq!(whole, lines.join("\n"));
    }

    #[test]
    fn a_cursor_fits_only_the_lines_it_came_from() {
        let lines: Vec<String> = (0..40).map(|n| format!("line {n}")).collect();
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let place = Place { line: 20, byte: 3 };
        let cursor = place.cursor("$1", "7", &lines);
        assert_eq!(Place::read(&cursor, "$1", "7", &lines), Some(place));
        assert_eq!(Place::read(&cursor, "$2", "7", &lines), None);
        assert_eq!(Place::read(&cursor, "$1", "8", &lines), None);
        // The oldest lines went, or new ones stand there.
        assert_eq!(Place::read(&cursor, "$1", "7", &lines[4..]), None);
        assert_eq!(Place::read(&cursor, "$1", "7", &lines[..10]), None);
        // One far above was drawn anew, those right above were not.
        let mut redrawn = lines.clone();
        redrawn[2] = "another";
        assert_eq!(Place::read(&cursor, "$1", "7", &redrawn), None);
        // Lines written below change nothing above it.
        assert_eq!(Place::read(&cursor, "$1", "7", &lines[..30]), Some(place));
        for bad in ["", "20", "7.20", "7.20.3", "7.99.0.00000000", "x.y.z.w"] {
            assert_eq!(Place::read(bad, "$1", "7", &lines), None, "{bad}");
        }
    }

    /// The Desk names what a fresh session starts by this list: the
    /// launcher's agents in its order, never the shell.
    #[test]
    fn the_harnesses_are_the_launcher_s_agents_in_its_order() {
        let launcher = crate::launch::Config::parse(
            "harness codex codex -m gpt-x\nharness claude-code claude --effort high\n",
        )
        .unwrap();
        let listed = harnesses(&launcher).harnesses;
        let ids: Vec<&str> = listed.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(ids, ["codex", "claude-code"]);
        assert_eq!(
            (listed[1].command.as_str(), listed[1].flags.as_str()),
            ("claude", "--effort high")
        );
    }

    #[tokio::test]
    async fn folders_list_under_home_as_under_a_path() {
        let home = std::env::temp_dir().join(format!("ahjo-list-folders-{}", std::process::id()));
        std::fs::create_dir_all(home.join("work/b")).unwrap();
        std::fs::create_dir_all(home.join("work/a")).unwrap();
        std::fs::write(home.join("work/file"), "").unwrap();
        let listed = list_folders("~/work/", Some(&home)).await.unwrap();
        assert_eq!(listed.folders, ["a", "b"], "folders only, by name");
        let path = home.join("work").display().to_string();
        assert_eq!(list_folders(&path, None).await.unwrap().folders, ["a", "b"]);
        assert!(list_folders("work", Some(&home)).await.is_err());
        assert!(list_folders("~/work", None).await.is_err(), "no home");
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn escapes_are_stripped() {
        assert_eq!(strip_escapes("\x1b[1;31mred\x1b[0m plain"), "red plain");
    }
}
