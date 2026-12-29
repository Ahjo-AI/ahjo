//! The agent in a session: start one with a brief, see where it is, answer
//! it, from a conversation elsewhere (ChatGPT through the node's MCP, or
//! another agent through `ahjo`). Built from what the other session
//! commands use: the launcher's project walk and harnesses, a launch with
//! notices on, the send that waits for a fresh pane to be ready, the
//! screen's waiting question and the agents' reports.
//!
//! Nothing runs between calls. `session launch` with a brief and `session
//! reply` wait a bounded time to see the agent take what they sent, and
//! `session show` waits only when asked, at most [`MAX_WAIT`]: each well
//! under the 120 s a ChatGPT tunnel request may take.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ahjo_issue_contract::IssueRef;
use ahjo_term::control::PaneId;
use ahjo_term::engine::{Activity, HarnessGone, NotReady, NotSubmitted, SessionInfo};
use ahjo_term::waiting::harness::{self, Harness};
use ahjo_term::waiting::{Choices, Takes, choices};
use ahjo_terminals_contract::session_name;
use ahjo_terminals_contract::{
    MAX_SEND,
    commands::{AgentState as State, *},
};
use anyhow::{Context, Result, bail};
use serde_json::json;
use tokio::time::{Instant, sleep, sleep_until, timeout};

use crate::agent_events::{Answer, Event, Kind};
use crate::commands::{ANSWER, Ctx, find, known, portion, target, visible};
use crate::launch::{Launch, SHELL, check_name};
use crate::projects;

/// How long `session launch` with a brief waits in all for the agent to take its brief.
const START_WAIT: Duration = ahjo_terminals_contract::commands::LAUNCH_WAIT;

/// The longest `session show` waits while the agent works.
const MAX_WAIT: u64 = 90;

/// How long `session reply` waits to see the agent take the reply.
const REPLY_WAIT: Duration = Duration::from_secs(20);
/// How long an agent's send waits for the user to send or clear what they
/// have half written.
const DRAFT_WAIT: Duration = Duration::from_secs(60);

/// How long after Ahjo typed or sent into a pane an idle screen does not
/// end a wait: the agent has not yet drawn what it made of the input
/// (Claude Code takes a moment to show its turn after Enter).
const ANSWER_GRACE: Duration = Duration::from_secs(3);

/// How many lines of the screen a status shows, from the bottom.
const TAIL: usize = 40;

/// The most projects `project search` lists.
const FOUND: usize = 12;

/// The waits of following an agent that a test may want shorter than a
/// person needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AgentTimings {
    /// How long a question must stay on a starting agent's screen before
    /// `session launch` stops waiting to send the brief and says so.
    pub asks_for: Duration,
    /// How often a wait looks again, besides when the sessions change.
    pub look_every: Duration,
}

impl Default for AgentTimings {
    fn default() -> AgentTimings {
        AgentTimings {
            asks_for: Duration::from_millis(1500),
            look_every: Duration::from_millis(500),
        }
    }
}

/// One look at a session.
struct Look {
    state: State,
    question: Option<String>,
    report: Option<Event>,
    /// The screen's text, trailing blank lines dropped.
    screen: Option<String>,
    last_output: Option<u64>,
}

/// The harness whose screens Ahjo can read, by the program's name.
pub(crate) fn kind_of(command: &str) -> Option<Harness> {
    match ahjo_node_kit::from::harness(command)? {
        "claude-code" => Some(Harness::Claude),
        "openai-codex" => Some(Harness::Codex),
        "pi" => Some(Harness::Pi),
        "grok-build" => Some(Harness::Grok),
        "antigravity" => Some(Harness::Antigravity),
        "freehand" => Some(Harness::Freehand),
        _ => None,
    }
}

/// Whether `pane` runs a coding agent's harness now, which can be told who
/// a message is from; a shell would run that line as a command.
pub(crate) async fn runs_agent(ctx: &Ctx, pane: PaneId) -> Result<bool> {
    Ok(kind_of(&ctx.hub.foreground(pane).await?).is_some())
}

/// What is sent for `text` from an agent's call: with the line naming the
/// sender first ([`ahjo_node_kit::from::stamped`]) when it is words for an
/// agent (`to_agent`, and no keys for its harness), refused when longer
/// than [`MAX_SEND`].
pub(crate) fn said(text: String, issue: Option<&str>, to_agent: bool) -> Result<String> {
    let text = match to_agent && !ahjo_node_kit::from::is_keys(&text) {
        true => ahjo_node_kit::from::stamped(text, issue),
        false => text,
    };
    if text.len() > MAX_SEND {
        bail!("text is longer than {MAX_SEND} bytes");
    }
    Ok(text)
}

/// `text` without the line that the connector it came by put first, and the
/// blank line after it ([`ahjo_node_kit::mcp::ToolSet::mark`]). A line like it
/// that the chat wrote stands below that one, and stays.
fn unmarked(text: &str) -> &str {
    let Some(set) = ahjo_node_kit::mcp::connector_set() else {
        return text;
    };
    match ahjo_node_kit::from::split(text) {
        Some((line, rest)) if line.contains(&format!(" · Ahjo connector {set} · call ")) => {
            rest.strip_prefix('\n').unwrap_or(rest)
        }
        _ => text,
    }
}

/// Where the agent in `session`'s `pane` is now. `kind` is its harness when
/// known, else read from what the pane runs; a harness Ahjo cannot read
/// counts as working while it writes.
fn look(ctx: &Ctx, session: &str, pane: PaneId, kind: Option<Harness>) -> Look {
    let sessions = ctx.hub.sessions();
    let Some(info) = sessions.iter().find(|s| s.id == session) else {
        return Look {
            state: State::Gone,
            question: None,
            report: None,
            screen: None,
            last_output: None,
        };
    };
    let report = ctx.hub.events(&sessions).remove(session);
    let (state, question, screen) = observe(
        ctx,
        info,
        Some(pane),
        kind.or_else(|| session_harness(info)),
        ctx.hub.text(pane),
    );
    let state = agent_state(state, report.as_ref());
    Look {
        state,
        question,
        report,
        screen,
        last_output: last_output(info),
    }
}

/// An idle agent whose last report says it finished is finished.
fn agent_state(state: SessionState, report: Option<&Event>) -> State {
    match state {
        SessionState::Working => State::Working,
        SessionState::NeedsInput => State::NeedsInput,
        SessionState::Idle if report.is_some_and(|r| r.kind == Kind::Finished) => State::Finished,
        SessionState::Idle => State::Idle,
    }
}

pub(crate) fn session_harness(info: &SessionInfo) -> Option<Harness> {
    info.facts
        .as_ref()
        .and_then(|facts| kind_of(&facts.command))
}

/// The active pane's harness and state, using the same screen recognition
/// as session show. Wait for the screen of a recognized harness on a cold node.
pub(crate) async fn session_state(ctx: &Ctx, info: &SessionInfo) -> (SessionHarness, SessionState) {
    let kind = session_harness(info);
    let pane = if kind.is_some() || !info.waiting.is_empty() {
        ctx.hub.active_pane(&info.id).await.ok()
    } else {
        None
    };
    let text = match (kind, pane) {
        (Some(_), Some(pane)) => visible(ctx, pane).await.ok(),
        _ => None,
    };
    let (state, _, _) = observe(ctx, info, pane, kind, text);
    let harness = match kind {
        Some(Harness::Claude) => SessionHarness::ClaudeCode,
        Some(Harness::Codex) => SessionHarness::OpenaiCodex,
        Some(Harness::Pi) => SessionHarness::Pi,
        Some(Harness::Grok) => SessionHarness::GrokBuild,
        Some(Harness::Antigravity) => SessionHarness::Antigravity,
        Some(Harness::Freehand) => SessionHarness::Freehand,
        None => SessionHarness::None,
    };
    (harness, state)
}

/// Whether the agent `program` names works in `pane`, by its screen; never
/// for a program that is no agent Ahjo knows.
pub(crate) async fn works(ctx: &Ctx, pane: PaneId, program: &str) -> Result<bool> {
    let Some(kind) = kind_of(program) else {
        return Ok(false);
    };
    visible(ctx, pane).await?;
    let screen = ctx.hub.read_screen(pane).context("the pane went")?;
    Ok(harness::working(kind, &screen))
}

/// A question on the active pane takes precedence over a running turn. When
/// its server cannot say which pane is active, any that asks counts, so an
/// agent that waits is never told as done. Without a harness screen, use the
/// engine's activity observation.
fn observe(
    ctx: &Ctx,
    info: &SessionInfo,
    pane: Option<PaneId>,
    kind: Option<Harness>,
    text: Option<String>,
) -> (SessionState, Option<String>, Option<String>) {
    let question = (info.waiting.iter())
        .find(|(id, _)| pane.is_none_or(|pane| *id == pane))
        .map(|(_, question)| question.clone())
        .or_else(|| ahjo_term::waiting::waiting(text.as_deref().unwrap_or_default().lines()));
    let working = kind
        .zip(pane)
        .and_then(|(kind, pane)| {
            let working = harness::working(kind, &ctx.hub.read_screen(pane)?);
            ctx.hub.observed(&info.id, working);
            Some(working)
        })
        .unwrap_or(info.activity.active);
    let state = if question.is_some() {
        SessionState::NeedsInput
    } else if working {
        SessionState::Working
    } else {
        SessionState::Idle
    };
    (state, question, text.map(|text| text.trim_end().to_owned()))
}

/// Seconds since the session last wrote, if known: none while it writes,
/// as the engine marks only when a burst of output starts and stops.
fn last_output(info: &SessionInfo) -> Option<u64> {
    if info.activity.active {
        return Some(0);
    }
    let at = info.activity.last_output?;
    Some(at.elapsed().map_or(0, |d| d.as_secs()))
}

/// Waits for the next change to the sessions or the next look, whichever
/// is first.
async fn next_look(ctx: &Ctx, changed: &mut tokio::sync::watch::Receiver<u64>) {
    let _ = timeout(ctx.timings.agent.look_every, changed.changed()).await;
}

/// Waits, at most [`DRAFT_WAIT`], while the user has something half written
/// in the pane's composer, so that most sends of an agent need no second try.
/// Anyone else is told at once: Desk says so to the user and tries again.
pub(crate) async fn draft_gone(ctx: &Ctx, pane: PaneId) -> Result<()> {
    if ahjo_node_kit::from::sender().is_none() {
        return Ok(());
    }
    let _follow = ctx.hub.subscribe(pane);
    let _ = visible(ctx, pane).await;
    let mut changed = ctx.hub.watch();
    let deadline = Instant::now() + DRAFT_WAIT;
    while ctx.hub.is_drafted(pane).await? && Instant::now() < deadline {
        next_look(ctx, &mut changed).await;
    }
    Ok(())
}

/// Refuses, as a send with words is refused, while the user has something
/// half written in the pane's composer.
pub(crate) async fn spares_draft(ctx: &Ctx, pane: PaneId) -> Result<()> {
    let _follow = ctx.hub.subscribe(pane);
    let _ = visible(ctx, pane).await;
    match ctx.hub.is_drafted(pane).await? {
        true => Err(ahjo_term::engine::Drafted.into()),
        false => Ok(()),
    }
}

/// The newest `lines` lines of a screen.
fn tail(screen: &str, lines: usize) -> String {
    let all: Vec<&str> = screen.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

pub(crate) fn report_summary(event: &Event) -> AgentReport {
    AgentReport {
        kind: match event.kind {
            Kind::Finished => ReportKind::Finished,
            Kind::NeedsInput => ReportKind::NeedsInput,
        },
        summary: event.summary.clone(),
        at: event.at,
    }
}

/// The menu on the agent's screen, as its options are told and chosen.
fn menu(look: &Look) -> Option<Choices> {
    choices(look.screen.as_deref()?.lines())
}

/// The options a number chooses, and what to do about any other.
fn offered(menu: Option<&Choices>, session: &str) -> String {
    let told: Vec<String> = (menu.iter().flat_map(|menu| &menu.told))
        .map(|choice| format!("{} {}", choice.number, choice.text))
        .collect();
    let mut said = Vec::new();
    if !told.is_empty() {
        said.push(format!("Options: {}.", told.join("; ")));
    }
    said.extend(menu.and_then(|menu| menu.left_out).map(str::to_owned));
    if told.is_empty() || said.len() > 1 {
        let which = if told.is_empty() { "one" } else { "another" };
        let keys = json!({ "session": session, "keys": ["Down"] });
        // A chat reaches it only through the command that changes things.
        let call = match ahjo_node_kit::mcp::summary(None) {
            true => format!(
                "command_change {}",
                json!({ "command": "session_send_keys", "arguments": keys })
            ),
            false => format!("session_send_keys {keys}"),
        };
        said.push(format!(
            "Choose {which} by hand: move the mark with {call}, look with session_show, then \
             send Enter."
        ));
    }
    said.join(" ")
}

/// Said of a question someone is writing an answer to.
const DRAFT: &str = "Someone has begun to write an answer in it, which a reply would be added to: \
                     leave it to them.";

/// What a waiting agent asks, its options, and the call that answers it, as
/// an answer says them after a sentence of its own; `None` when it asks
/// nothing. Which option is the user's to choose: nothing here chooses.
fn asks(look: &Look, session: &str) -> Option<String> {
    let question = look.question.as_ref()?;
    // A narrow screen cuts the question off.
    let question = match question.is_empty() {
        true => "It asks something; its screen shows what.".to_owned(),
        false => format!("It asks: {question:?}."),
    };
    let menu = menu(look);
    let words = match menu.as_ref().map(|menu| menu.takes) {
        Some(Takes::Words | Takes::Value) => Some(format!(
            "It takes words. Answer it with session_reply {}.",
            json!({ "session": session, "text": "<the answer>" })
        )),
        Some(Takes::Draft) => Some(DRAFT.to_owned()),
        Some(Takes::Choice) | None => None,
    };
    if let Some(words) = words {
        return Some(format!("{question} {words}"));
    }
    let offered = offered(menu.as_ref(), session);
    let answer = match menu.is_some_and(|menu| !menu.told.is_empty()) {
        true => format!(
            " Answer it with session_reply {}.",
            json!({ "session": session, "text": "<the option's number>" })
        ),
        false => String::new(),
    };
    Some(format!("{question} {offered}{answer}"))
}

/// What `session show` says beside the look: first that the look is an old
/// one, when the session's server could not be listed, then what it asks.
fn shown_says(unlisted: Option<String>, asks: Option<String>) -> Option<String> {
    let old = unlisted.map(|server| {
        format!("{server}: this is of the session as it was then, and it may have ended since.")
    });
    let said: Vec<_> = old.into_iter().chain(asks).collect();
    (!said.is_empty()).then(|| said.join(" "))
}

/// The details shared by each answer about a session's agent.
fn detail(look: &Look, lines: usize) -> AgentDetail {
    AgentDetail {
        question: look.question.clone(),
        report: look.report.as_ref().map(report_summary),
        last_output_seconds_ago: look.last_output,
        screen: look.screen.as_deref().map(|screen| tail(screen, lines)),
        answer: None,
    }
}

/// The agent's finished answer as `session show` gives it to a chat when its
/// program keeps nothing above the screen (ahjo-xc4x): whole, or the end of a
/// long one with the call that reads the part above. The `screen` beside it
/// takes its share of what a chat gets at once.
fn shown_answer(
    info: &SessionInfo,
    answer: &Answer,
    screen: Option<&str>,
) -> Option<SessionAnswer> {
    let rows: Vec<&str> = answer.text.trim_end().lines().collect();
    let taken = screen.map_or(0, |screen| ahjo_node_kit::mcp::size(&screen));
    let (_, next, text) = portion(&rows, info, ANSWER, None, None, taken).ok()?;
    let cut = next.map(|next| {
        format!(
            "the end of an answer of {} lines; what is above it: {}",
            rows.len(),
            read_call(json!({ "session": info.name, "cursor": next }))
        )
    });
    Some(SessionAnswer {
        answered_at: answer.at,
        maybe_old: maybe_old(answer.at, &info.activity),
        cut,
        text,
    })
}

/// The whole last answer of the session's agent, or why there is none.
/// An agent that `asks` is within a turn, and what is kept is of one before.
pub(crate) async fn kept_answer(
    ctx: &Ctx,
    info: &SessionInfo,
    asks: bool,
) -> Result<Answer, &'static str> {
    if asks {
        return Err("it has not finished its present turn");
    }
    let answer = ctx.hub.answer(&info.id).ok_or(
        "no whole answer of it is kept (this node keeps one from the agent's own notice, until \
         its next turn or a restart of the node)",
    )?;
    Ok(answer)
}

/// How long an agent may go on writing after its notice of a finished turn:
/// it draws the end of the answer and its prompt.
const DRAWS_ON: Duration = Duration::from_secs(10);

/// What says that the answer given at `at` may not be the last: a turn that
/// was started outside Ahjo and gave no notice is only seen to have written.
pub(crate) fn maybe_old(at: u64, activity: &Activity) -> Option<String> {
    let wrote = match activity.active {
        true => std::time::SystemTime::now(),
        false => activity.last_output?,
    };
    let answered = std::time::UNIX_EPOCH + Duration::from_millis(at);
    let after = wrote.duration_since(answered).ok()?;
    (after > DRAWS_ON).then(|| {
        format!(
            "the session wrote again {} s after this answer: if a turn began outside Ahjo since, \
             the answer is older than its screen",
            after.as_secs()
        )
    })
}

/// The `session_read` call as whoever asks makes it.
fn read_call(arguments: serde_json::Value) -> String {
    match ahjo_node_kit::mcp::summary(None) {
        true => format!(
            "command_read {}",
            json!({ "command": "session_read", "arguments": arguments })
        ),
        false => format!("session_read {arguments}"),
    }
}

/// Whether `pane` is on the alternate screen, and how many lines are above
/// it; `None` where the terminals' server does not say (the Windows holder,
/// or one that does not answer).
async fn history(ctx: &Ctx, pane: PaneId) -> Option<(bool, usize)> {
    let (server, own) = ctx.hub.pane(pane)?;
    server.answers().ok()?;
    let target = format!("%{own}");
    let format = "#{alternate_on} #{history_size}";
    let asked = ["display-message", "-p", "-t", &target, format];
    let told = server.backend().command(&asked).await.ok()?;
    let (alternate, history) = told.trim().split_once(' ')?;
    Some((alternate == "1", history.parse().ok()?))
}

/// `project search`: the project folders a fragment names.
pub async fn find_project(ctx: Arc<Ctx>, args: ProjectSearch) -> Result<ProjectsFound> {
    let query = &args.query;
    let projects = ctx.projects.list().await;
    let found = projects::matching(&projects, query, args.retired);
    let listed = found
        .iter()
        .take(FOUND)
        .map(|&(_, project)| project.clone())
        .collect();
    let none = found.is_empty().then(|| {
        let roots: Vec<_> = ctx
            .projects
            .roots()
            .iter()
            .map(|r| r.display().to_string())
            .collect();
        let retired = match args.retired {
            true => "",
            false => " (retired ones only with --retired)",
        };
        format!(
            "no project under {} matches {query:?}{retired}; give the folder's absolute path",
            roots.join(", ")
        )
    });
    Ok(ProjectsFound {
        node: ctx.node.clone(),
        projects: listed,
        more: found.len().saturating_sub(FOUND),
        none,
    })
}

/// The folder of the project `named` means: the project at a path, or the
/// one [`folder`] finds for a fragment.
pub async fn project(ctx: &Ctx, named: &str) -> Result<String> {
    let path = folder(ctx, named).await?;
    let path = crate::launch::resolve_folder(&path, ctx.hub.home(), false)?;
    let projects = ctx.projects.list().await;
    match projects.iter().find(|p| Path::new(&p.path) == path) {
        Some(project) => Ok(project.path.clone()),
        None => bail!(
            "{} is not a project's folder; project list names them",
            path.display()
        ),
    }
}

/// The folder `folder` names: a path as it is, else the one project the
/// walk ranks best for it. A retired project is named by its path, and so
/// is one whose store could not be read: whether it is retired is not
/// known.
async fn folder(ctx: &Ctx, folder: &str) -> Result<String> {
    let project = folder.trim();
    if project.starts_with('~') || Path::new(project).is_absolute() {
        return Ok(project.to_owned());
    }
    let projects = ctx.projects.list().await;
    let found = projects::matching(&projects, project, false);
    match found.as_slice() {
        [] => {
            let roots: Vec<_> = ctx
                .projects
                .roots()
                .iter()
                .map(|r| r.display().to_string())
                .collect();
            bail!(
                "no project under {} matches {project:?}; retired projects are left out \
                 (project search {project:?} --retired lists them) and go by their path",
                roots.join(", ")
            )
        }
        [(best, p), rest @ ..] if rest.first().is_none_or(|(next, _)| next > best) => {
            match &p.unreadable {
                Some(why) => bail!(
                    "{project:?} is {}, whose store could not be read ({why}); give its path to \
                     use it anyway",
                    p.path
                ),
                None => Ok(p.path.clone()),
            }
        }
        tied => {
            let best = tied[0].0;
            let paths: Vec<&str> = tied
                .iter()
                .take_while(|(rank, _)| *rank == best)
                .map(|(_, p)| p.path.as_str())
                .collect();
            bail!("{project:?} could be {}; give the path", paths.join(" or "))
        }
    }
}

/// A name for a session of `harness`, free on `user`'s server (none: the
/// node's own): from its issue's `title`, else its folder, by the rule the
/// launcher shares (`session_name`), with the projects the last walk found;
/// a launch never waits on a walk. Another user's `~` is not the node's, so
/// only the node's own reads it.
fn session_name(
    ctx: &Ctx,
    harness: session_name::Harness,
    title: Option<&str>,
    folder: &str,
    user: Option<&str>,
) -> String {
    let sessions = ctx.hub.sessions();
    let taken: Vec<&str> = sessions
        .iter()
        .filter(|s| s.user.as_deref() == user)
        .map(|s| s.name.as_str())
        .collect();
    if let Some(name) = title.and_then(|title| session_name::from_title(harness, title, &taken)) {
        return name;
    }
    let projects = ctx.projects.known();
    let projects: Vec<&str> = projects.iter().map(|p| p.path.as_str()).collect();
    let home = match user {
        None => ctx.projects.home().map(|h| h.display().to_string()),
        Some(_) => None,
    };
    session_name::from_folder(harness, folder, &projects, home.as_deref(), &taken)
}

/// An issue as an agent names it to its tracker.
fn short(issue: &IssueRef) -> String {
    match issue {
        IssueRef::Bead { id, .. } => id.clone(),
        IssueRef::Issue {
            owner,
            repo,
            number,
        } => format!("{owner}/{repo}#{number}"),
    }
}

/// What an agent started on an issue without a brief is told.
fn lead(issue: &str) -> String {
    format!(
        "You lead issue {issue}. Read it first, with its notes and comments, then claim it and \
         carry it through to its Completion notice."
    )
}

/// `session launch`: a session running a harness in a folder; with a
/// brief, a coding agent with notices on, given the brief as its first
/// message once it is ready, and followed until it has taken it.
pub async fn launch(ctx: Arc<Ctx>, args: SessionLaunch) -> Result<SessionLaunched> {
    let begun = Instant::now();
    let deadline = begun + START_WAIT;
    let size = grid(args.cols, args.rows)?;
    let launcher = ctx.launcher.get();
    let agents: Vec<&crate::launch::Harness> = launcher
        .harnesses
        .iter()
        .filter(|h| h.id != SHELL)
        .collect();
    let named = args.harness.as_deref().map(str::trim);
    let harness = match named {
        Some(id) => launcher.harness(id),
        None => Some(*agents.first().context(
            "the launcher has no agent harness; add one to launch.conf, or name a harness",
        )?),
    };
    let issue = match &args.issue {
        Some(written) => Some(ctx.issue(written).await?),
        None => None,
    };
    let short = issue.as_ref().map(|issue| short(&issue.reference));
    // The words of a brief the caller gave none of, for it to send if this
    // launch cannot.
    let lead_brief = (args.brief.is_none())
        .then(|| short.as_deref().map(lead))
        .flatten();
    let brief = match (args.brief.as_deref().map(str::trim), &short) {
        (Some(""), _) => bail!("brief is empty: say what the agent is to do"),
        (Some(brief), None) => Some(brief.to_owned()),
        (Some(brief), Some(issue)) => Some(format!("{brief}\n\nYour issue: {issue}")),
        // A shell takes no brief: its session is only marked.
        (None, Some(issue)) if harness.is_some_and(|h| h.id != SHELL) => Some(lead(issue)),
        (None, _) => None,
    }
    .map(|brief| said(brief, short.as_deref(), true))
    .transpose()
    .map_err(|_| anyhow::anyhow!("the brief is longer than {MAX_SEND} bytes"))?;
    // A brief is for an agent, which only a configured harness is known to be.
    let agent = match (&brief, harness) {
        (None, _) => None,
        (Some(_), Some(harness)) if harness.id != SHELL => Some(harness),
        (Some(_), _) => bail!("{}", harness_choice(named.unwrap_or_default(), &agents)),
    };
    // `session launch <harness> <folder> <name>` was the old order: a
    // harness where the folder goes is that mistake, not a project.
    let given = args.folder.trim();
    if let Some(mistaken) = launcher.harness(given) {
        bail!(
            "{given:?} is the harness {}, not a folder: the folder comes first, as in \
             session launch <folder> [<brief>] --harness {}",
            mistaken.id,
            mistaken.id
        );
    }
    let folder = folder(&ctx, given).await?;
    let user = args.user.unwrap_or_default();
    let name = match args.name {
        Some(name) => name,
        None => {
            let harness = session_name::Harness {
                id: harness.map_or("", |h| &h.id),
                command: harness.map_or("", |h| &h.command),
            };
            let title = issue.as_ref().map(|issue| issue.title.as_str());
            let user = Some(user.as_str()).filter(|u| !u.is_empty());
            session_name(&ctx, harness, title, &folder, user)
        }
    };
    check_name(&name)?;
    let mut flags = args
        .flags
        .unwrap_or_else(|| harness.map(|h| h.flags.clone()).unwrap_or_default());
    // A launcher line may start the harness through another command
    // (`agy agy-account run auto -- agy`, which switches agy's account and
    // then runs it); its id still says which.
    let kind = agent.and_then(|h| kind_of(&h.command).or_else(|| kind_of(&h.id)));
    if kind == Some(Harness::Codex) {
        flags = without_update_check(flags);
    }
    let launch = Launch {
        // A harness the launcher does not know goes to it as given, so its
        // error lists the harnesses it has.
        harness: harness.map_or_else(|| named.unwrap_or_default().to_owned(), |h| h.id.clone()),
        folder: folder.clone(),
        name: name.clone(),
        flags,
        user,
        install_completion_hooks: args.install_completion_hooks.unwrap_or(brief.is_some()),
        size,
        issue: issue.map(|issue| issue.reference.to_string()),
    };
    let (session, warning) = ctx.hub.launch(&launcher, &launch).await?;
    let (Some(brief), Some(harness)) = (brief, agent) else {
        return Ok(SessionLaunched {
            node: ctx.node.clone(),
            session,
            name,
            folder,
            harness: launch.harness,
            warning,
            brief: None,
        });
    };
    let info = find(&ctx, &session)?;
    let pane = ctx.hub.active_pane(&session).await?;

    // The brief goes in once the agent is ready for a paste. A question on
    // its screen meanwhile (trusting the folder, a sign-in) is the
    // user's to answer, so the brief waits for that, and is withdrawn
    // unsent if it stays. Once it is going in, what is on the screen may be
    // the brief itself, and only its delivery says what became of it.
    let mut changed = ctx.hub.watch();
    let delivering = ctx.hub.deliver_brief(pane, brief).await?;
    tokio::pin!(delivering);
    // The harness has quit, and its shell reads again.
    let mut quit = false;
    // The brief may be in the pane, its Enter not pressed.
    let mut pasted = false;
    let mut asked_since: Option<Instant> = None;
    let sent: Result<(), String> = loop {
        tokio::select! {
            delivered = &mut delivering => {
                break delivered.map_err(|error| {
                    quit = error.is::<HarnessGone>();
                    pasted = error.is::<NotSubmitted>();
                    if error.is::<NotReady>() {
                        "the agent was not ready for its brief in time".to_owned()
                    } else {
                        format!("{error:#}")
                    }
                });
            }
            () = next_look(&ctx, &mut changed) => {
                let now = look(&ctx, &session, pane, kind);
                match (now.state, asked_since) {
                    (State::Gone, _) => break Err("the session ended before it took the brief".into()),
                    (State::NeedsInput, Some(since)) if since.elapsed() >= ctx.timings.agent.asks_for => {
                        if delivering.withdraw() {
                            break Err("the agent asks something before it can take the brief".into());
                        }
                    }
                    (State::NeedsInput, None) => asked_since = Some(Instant::now()),
                    (State::NeedsInput, Some(_)) => {}
                    _ => asked_since = None,
                }
            }
            () = sleep_until(deadline), if !delivering.started() => {
                if delivering.withdraw() {
                    break Err("the agent was not ready for its brief in time".into());
                }
            }
        }
    };

    // Then until the agent has taken it: working, or already done. A
    // harness whose shell runs nothing again has quit, the brief untaken:
    // a question Ahjo did not read as one took the brief's Enter as its
    // answer (ahjo-iclt).
    let mut now = look(&ctx, &session, pane, kind);
    if sent.is_ok() {
        loop {
            quit = ctx.hub.shell_runs_nothing(pane).await == Some(true);
            if quit || now.state != State::Idle || Instant::now() >= deadline {
                break;
            }
            next_look(&ctx, &mut changed).await;
            now = look(&ctx, &session, pane, kind);
        }
    }
    if quit {
        // What it wrote as it quit says why: let the screen catch up.
        next_look(&ctx, &mut changed).await;
        now = look(&ctx, &session, pane, kind);
    }
    let follow = format!(
        "Follow it with session_show (session {}, wait up to {MAX_WAIT} seconds while it works) \
         and answer it with session_reply; from a shell, ahjo session show {} --wait 60.",
        info.name, info.name
    );
    let text = lead_brief.as_deref().unwrap_or("<the brief>");
    let mut again = json!({ "session": info.name, "text": text });
    if let Some(issue) = &short {
        again["issue"] = json!(issue);
    }
    let asks = asks(&now, &info.name).map_or_else(String::new, |asks| format!(" {asks}"));
    let said = match (&sent, &now.state) {
        (Err(_), _) if quit => format!(
            "Opened {} in Swarm, but {} quit before it took the brief, which was not sent. Its \
             screen says why; launch again once that is put right.",
            info.name, harness.id
        ),
        (Err(why), _) if pasted => format!("Opened {} in Swarm, but {why}.{asks}", info.name),
        (Ok(()), _) if quit => format!(
            "Opened {} in Swarm, but {} quit as the brief went in and did not take it: its \
             shell runs nothing again. Its screen says why; launch again once that is put right.",
            info.name, harness.id
        ),
        (Ok(()), State::Working | State::Finished) => format!(
            "Opened {} in Swarm: {} in {folder} took the brief and is {}.",
            info.name,
            harness.id,
            now.state.word()
        ),
        (Ok(()), _) => format!(
            "Opened {} in Swarm and sent {} the brief; it is {} after {} s.{asks}",
            info.name,
            harness.id,
            now.state.word(),
            begun.elapsed().as_secs()
        ),
        (Err(_), _) if now.question.is_some() => format!(
            "Opened {} in Swarm, but the brief was not sent: the agent asks something \
             first.{asks} Once it asks nothing more, send the brief with session_reply {again}.",
            info.name
        ),
        (Err(why), _) => format!(
            "Opened {} in Swarm, but the brief was not sent: {why}. Once session_show shows it \
             ready, send the brief with session_reply {again}.",
            info.name
        ),
    };
    Ok(SessionLaunched {
        node: ctx.node.clone(),
        session: info.id.clone(),
        name: info.name.clone(),
        folder,
        harness: harness.id.clone(),
        warning,
        brief: Some(BriefOutcome {
            state: now.state,
            detail: detail(&now, TAIL),
            brief_sent: sent.is_ok() && !quit,
            say: said,
            follow,
        }),
    })
}

/// Codex's flags with its check for a new version off, unless they set it: it
/// asks about one over a composer that already looks ready, and a brief's
/// Enter would choose to update (ahjo-jxtq). Relay seats start it so too.
fn without_update_check(flags: String) -> String {
    const CHECK: &str = "check_for_update_on_startup";
    if flags.contains(CHECK) {
        return flags;
    }
    format!("{flags} -c {CHECK}=false").trim_start().to_owned()
}

fn harness_choice(id: &str, agents: &[&crate::launch::Harness]) -> String {
    let ids: Vec<&str> = agents.iter().map(|h| h.id.as_str()).collect();
    format!(
        "a brief is for an agent, and {id:?} is no agent harness; the launcher has {}",
        ids.join(", ")
    )
}

/// `session show`: where the agent is; with `wait`, once it stops
/// working or the wait ends. Idle just after input is not yet an answer:
/// the wait goes on through [`ANSWER_GRACE`].
pub async fn show(ctx: Arc<Ctx>, args: SessionShow) -> Result<SessionShown> {
    let wait = args.wait.unwrap_or_default().min(MAX_WAIT);
    let lines = args.lines.map_or(TAIL, |lines| lines.get());
    let wanted = args.session;
    let Some(info) = known(&ctx, &wanted)? else {
        return Ok(SessionShown {
            node: ctx.node.clone(),
            say: Some(format!(
                "no session {wanted} on this node: it has ended, or never was; session_list shows those there are"
            )),
            session: wanted,
            name: None,
            state: State::Gone,
            detail: None,
            above: None,
            waited_seconds: None,
        });
    };
    let pane = ctx.hub.active_pane(&info.id).await?;
    let _follow = ctx.hub.subscribe(pane);
    let mut changed = ctx.hub.watch();
    let _ = visible(&ctx, pane).await;
    let begun = Instant::now();
    let deadline = begun + Duration::from_secs(wait);
    let mut now = look(&ctx, &info.id, pane, None);
    let answering = || {
        ctx.hub
            .input_at(pane)
            .is_some_and(|at| at.elapsed() < ANSWER_GRACE)
    };
    while (now.state == State::Working || now.state == State::Idle && answering())
        && Instant::now() < deadline
    {
        tokio::select! {
            () = next_look(&ctx, &mut changed) => {}
            () = sleep_until(deadline) => {}
        }
        now = look(&ctx, &info.id, pane, None);
    }
    let history = history(&ctx, pane).await;
    // Where the server does not count the lines, there may be none.
    let keeps_screen = history.is_none_or(|(is_alternate, _)| is_alternate);
    let is_agent = session_harness(&info).is_some() && now.state != State::Working;
    let answer = match keeps_screen && is_agent {
        true => Some(kept_answer(&ctx, &info, now.state == State::NeedsInput).await),
        false => None,
    };
    let mut detail = detail(&now, lines);
    if let Some(Ok(answer)) = &answer
        && ahjo_node_kit::mcp::summary(None)
    {
        // As it is after the wait.
        let info = find(&ctx, &info.id).unwrap_or_else(|_| info.clone());
        detail.answer = shown_answer(&info, answer, detail.screen.as_deref());
    }
    let answer = answer.map(|answer| answer.map(|_| ()));
    let mut unlisted = ctx.hub.unlisted().into_iter();
    let unlisted = unlisted.find(|server| server.user == info.user);
    Ok(SessionShown {
        node: ctx.node.clone(),
        above: history.and_then(|history| above(&info.name, &now, lines, history, answer)),
        detail: Some(detail),
        say: shown_says(
            unlisted.map(|server| server.to_string()),
            asks(&now, &info.name),
        ),
        name: Some(info.name.clone()),
        session: info.id,
        state: now.state,
        waited_seconds: (wait > 0).then(|| begun.elapsed().as_secs()),
    })
}

/// What `session show` says of the lines above the `lines` it gives, which an
/// answer longer than the screen starts in: how many there are and the call
/// that reads them (ahjo-8zt8.10). `None` where there are none, or where the
/// terminals' server does not count them (the Windows holder).
fn above(
    session: &str,
    look: &Look,
    lines: usize,
    (is_alternate, history): (bool, usize),
    answer: Option<Result<(), &'static str>>,
) -> Option<String> {
    let screen = look.screen.as_deref()?.lines().count();
    let left_out = screen.saturating_sub(lines);
    // A program on the alternate screen, as Codex is, keeps what it showed
    // before to itself; the history is the shell's from before it.
    let (rows, read) = match is_alternate {
        true => (left_out, json!({ "session": session })),
        false => (
            history + left_out,
            json!({ "session": session, "all": true }),
        ),
    };
    let call = read_call(read);
    let answer = match answer {
        None => String::new(),
        Some(Ok(())) if ahjo_node_kit::mcp::summary(None) => {
            "; its last answer is in answer".into()
        }
        Some(Ok(())) => format!(
            "; its whole last answer: {}",
            read_call(json!({ "session": session, "cursor": ANSWER }))
        ),
        Some(Err(why)) => format!("; {why}, so only the screen can be read"),
    };
    match (rows, is_alternate) {
        (0, false) => None,
        (0, true) => Some(format!(
            "nothing: its program keeps only this screen in the terminal{answer}"
        )),
        (_, false) => Some(format!(
            "{rows} more lines: {call}; next_cursor in its answer gives the ones above it"
        )),
        (_, true) => Some(format!(
            "{rows} more lines of this screen: {call}; its program keeps nothing above the screen \
             in the terminal{answer}"
        )),
    }
}

/// How long `session wait` waits for a change when not told.
const WAIT_DEFAULT: u64 = 60;

/// `session wait`: the states of the sessions asked for, once they differ
/// from what `since` stood for or the wait ends. They are looked at again
/// only when the sessions change (an agent's output starting or stopping,
/// a question, a report or its being seen, a session coming or going),
/// never on a timer, so a client that always waits costs the node nothing
/// while nothing happens (ahjo-y5sq).
pub async fn wait(ctx: Arc<Ctx>, args: SessionWait) -> Result<SessionsWaited> {
    let seconds = args.seconds.unwrap_or(WAIT_DEFAULT).min(MAX_WAIT);
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut changes = ctx.hub.watch();
    let mut now = waited(&ctx, &args.session).await?;
    let mut cursor = cursor_of(&now);
    while args.since.as_ref() == Some(&cursor) {
        tokio::select! {
            changed = changes.changed() => if changed.is_err() { break },
            () = sleep_until(deadline) => break,
        }
        now = waited(&ctx, &args.session).await?;
        cursor = cursor_of(&now);
    }
    Ok(SessionsWaited {
        node: ctx.node.clone(),
        sessions: now,
        changed: args.since.as_ref() != Some(&cursor),
        cursor,
        unlisted: ctx.hub.unlisted(),
    })
}

/// Where each session asked for is now; every session when none are. Refused,
/// as [`known`] does, when it is not known whether one of them is there.
async fn waited(ctx: &Ctx, wanted: &[String]) -> Result<Vec<SessionWaited>> {
    let sessions = ctx.hub.sessions();
    let mut reports = ctx.hub.events(&sessions);
    let chosen: Vec<Result<SessionInfo, &String>> = if wanted.is_empty() {
        sessions.iter().cloned().map(Ok).collect()
    } else {
        (wanted.iter())
            .map(|w| {
                let listed = sessions.iter().find(|s| &s.id == w || &s.name == w);
                let one = match listed {
                    Some(session) => Some(session.clone()),
                    None => known(ctx, w)?,
                };
                Ok(one.ok_or(w))
            })
            .collect::<Result<_>>()?
    };
    let mut out = Vec::with_capacity(chosen.len());
    for one in chosen {
        let Ok(info) = one else {
            out.push(SessionWaited {
                session: one.err().cloned().unwrap_or_default(),
                name: None,
                state: State::Gone,
                report: None,
            });
            continue;
        };
        let report = reports.remove(&info.id);
        // The pane is read only if the node already follows it: a wait
        // never starts reading a session's output.
        let pane = ctx.hub.active_pane(&info.id).await.ok();
        let text = pane.and_then(|pane| ctx.hub.text(pane));
        let (state, _, _) = observe(ctx, &info, pane, session_harness(&info), text);
        out.push(SessionWaited {
            session: info.id.clone(),
            name: Some(info.name.clone()),
            state: agent_state(state, report.as_ref()),
            report: report.map(|event| SessionReport {
                report: report_summary(&event),
                seen: event.seen,
            }),
        });
    }
    Ok(out)
}

/// What a wait compares: each session, its name, state and report.
fn cursor_of(sessions: &[SessionWaited]) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    for s in sessions {
        (&s.session, &s.name, s.state.word()).hash(&mut hash);
        (s.report.as_ref())
            .map(|r| (r.report.at, r.seen))
            .hash(&mut hash);
    }
    format!("{:016x}", hash.finish())
}

/// `session reply`: the text typed into the agent and submitted, or, while
/// its screen asks with a menu, the option's key pressed. A question that
/// takes words gets the text, and a connector's form the text alone.
pub async fn reply(ctx: Arc<Ctx>, args: SessionReply) -> Result<SessionReplied> {
    let text = args.text;
    if text.trim().is_empty() {
        bail!("text is empty");
    }
    if text.len() > MAX_SEND {
        bail!("text is longer than {MAX_SEND} bytes");
    }
    let (info, pane) = target(&ctx, &args.session, None).await?;
    let _follow = ctx.hub.subscribe(pane);
    // A node just started knows that it asks before it has the screen.
    visible(&ctx, pane).await?;
    let before = look(&ctx, &info.id, pane, None);
    let menu = menu(&before);
    let takes = menu.as_ref().map(|menu| menu.takes);
    let pressed = match (&before.state, &before.question) {
        (State::Gone, _) => bail!("{} has ended", info.name),
        (State::NeedsInput, Some(question)) if takes == Some(Takes::Draft) => {
            bail!("{} asks {question:?}. {DRAFT}", info.name)
        }
        // Its screen may be shown by another program, or left there by an
        // agent that was killed: a shell would run the words.
        (State::NeedsInput, Some(question))
            if matches!(takes, Some(Takes::Words | Takes::Value)) =>
        {
            if !runs_agent(&ctx, pane).await? {
                bail!(
                    "{} shows {question:?}, but no agent runs there to take an answer",
                    info.name
                );
            }
            if takes == Some(Takes::Value) {
                // The value is the connector's: no sender, and no file in
                // its place.
                let value = unmarked(&text).to_owned();
                ctx.hub.answer_whole(pane, value).await?.await?;
            } else {
                let text = said(text, args.issue.as_deref(), true)?;
                ctx.hub.answer_question(pane, text).await?.await?;
            }
            false
        }
        (State::NeedsInput, Some(question)) => {
            let key = text.trim();
            let number = key.parse::<usize>().ok();
            let keys = match (&menu, number) {
                (Some(menu), Some(n)) => {
                    let chosen = menu.told.iter().find(|choice| choice.number == n);
                    let chosen = chosen.with_context(|| {
                        format!(
                            "{} asks {question:?}, and {n} is no option of it that a number \
                             chooses. {}",
                            info.name,
                            offered(Some(menu), &info.name)
                        )
                    })?;
                    chosen.keys.clone()
                }
                (None, _) => bail!(
                    "{} asks {question:?}, but its options could not be read: look with \
                     session_show, then reply again",
                    info.name
                ),
                // It may be a draft that looks like options, and would take
                // the letter.
                (Some(menu), None) if menu.told.is_empty() => bail!(
                    "{} asks {question:?}, and the screen does not show for sure what a key \
                     does there. {}",
                    info.name,
                    offered(Some(menu), &info.name)
                ),
                _ if key.len() == 1 && key.bytes().all(|b| b.is_ascii_alphanumeric()) => {
                    key.as_bytes().to_vec()
                }
                _ => bail!(
                    "{} asks {question:?} and waits on its menu: reply with the number of an \
                     option, as session_show shows the screen",
                    info.name
                ),
            };
            ctx.hub.choose(pane, keys).await?;
            true
        }
        _ => {
            let text = said(text, args.issue.as_deref(), runs_agent(&ctx, pane).await?)?;
            draft_gone(&ctx, pane).await?;
            ctx.hub.deliver(pane, text, true).await?.await?;
            false
        }
    };
    // Until the agent has taken it: its screen changed from what it was.
    let mut changed = ctx.hub.watch();
    let deadline = Instant::now() + REPLY_WAIT;
    let mut now = look(&ctx, &info.id, pane, None);
    while (now.state == before.state && now.question == before.question)
        && now.state != State::Working
        && Instant::now() < deadline
    {
        next_look(&ctx, &mut changed).await;
        now = look(&ctx, &info.id, pane, None);
    }
    // A moment more for a menu's answer to be drawn over.
    if pressed && now.state == State::NeedsInput {
        sleep(ctx.timings.agent.look_every).await;
        now = look(&ctx, &info.id, pane, None);
    }
    Ok(SessionReplied {
        node: ctx.node.clone(),
        // No whole answer: what a chat's change answered is kept on disk.
        detail: detail(&now, TAIL),
        name: info.name.clone(),
        session: info.id,
        state: now.state,
        sent: if pressed {
            ReplyKind::Key
        } else {
            ReplyKind::Text
        },
        follow: Some(format!(
            "session_show {} waits for the agent and shows its screen, and its whole last answer \
             where this node has one to give",
            json!({ "session": info.name, "wait": MAX_WAIT })
        )),
    })
}

/// A launch's first terminal size: both or neither of cols and rows.
pub(crate) fn grid(
    cols: Option<std::num::NonZeroU16>,
    rows: Option<std::num::NonZeroU16>,
) -> Result<Option<(u16, u16)>> {
    match (cols, rows) {
        (None, None) => Ok(None),
        (Some(cols), Some(rows)) => Ok(Some((cols.get(), rows.get()))),
        _ => bail!("cols and rows must be supplied together"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_may_be_old_once_the_session_wrote_long_after_it() {
        let answered = std::time::SystemTime::now() - Duration::from_secs(100);
        let at = answered.duration_since(std::time::UNIX_EPOCH).unwrap();
        let at = at.as_millis() as u64;
        let wrote = |active, after| {
            let last_output = Some(answered + Duration::from_secs(after));
            maybe_old(
                at,
                &Activity {
                    active,
                    last_output,
                },
            )
        };
        assert_eq!(wrote(false, 0), None);
        assert_eq!(wrote(false, 3), None, "it drew the end of the answer");
        assert!(wrote(false, 60).unwrap().contains("wrote again"));
        assert!(wrote(true, 0).is_some(), "it writes now");
    }

    #[test]
    fn an_old_look_is_marked_before_what_the_session_asked() {
        let asks = || Some("It asks: \"Go on?\".".to_owned());
        let both = shown_says(Some("no list".into()), asks()).unwrap();
        assert!(both.starts_with("no list: this is of the session as it was then"));
        assert!(
            both.ends_with("ended since. It asks: \"Go on?\"."),
            "{both}"
        );
        assert_eq!(shown_says(None, asks()), asks());
        assert_eq!(shown_says(None, None), None);
    }

    #[test]
    fn a_briefed_codex_does_not_check_for_updates_unless_told_to() {
        let off = "-c check_for_update_on_startup=false";
        assert_eq!(without_update_check(String::new()), off);
        assert_eq!(
            without_update_check("--yolo".into()),
            format!("--yolo {off}")
        );
        let on = "-c check_for_update_on_startup=true";
        assert_eq!(without_update_check(on.into()), on);
    }

    #[test]
    fn a_harness_is_known_by_its_program() {
        assert_eq!(kind_of("claude"), Some(Harness::Claude));
        assert_eq!(kind_of("/usr/local/bin/codex"), Some(Harness::Codex));
        assert_eq!(kind_of("C:\\tools\\codex.exe"), Some(Harness::Codex));
        assert_eq!(kind_of("bash"), None);
        assert_eq!(kind_of("pi"), Some(Harness::Pi));
        assert_eq!(kind_of("/home/user/.local/bin/grok"), Some(Harness::Grok));
        assert_eq!(kind_of("grok.exe"), Some(Harness::Grok));
        assert_eq!(
            kind_of("/home/user/.local/bin/agy"),
            Some(Harness::Antigravity)
        );
        assert_eq!(kind_of("antigravity"), Some(Harness::Antigravity));
    }

    #[test]
    fn a_tail_is_the_newest_lines() {
        assert_eq!(tail("a\nb\nc", 2), "b\nc");
        assert_eq!(tail("a", 5), "a");
    }
}
