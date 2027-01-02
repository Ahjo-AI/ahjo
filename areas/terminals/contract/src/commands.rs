//! Requests and responses for session and project commands.

use std::num::{NonZeroU16, NonZeroUsize};

use ahjo_core::NodeId;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// List the sessions on this node with their harness, state, panes and activity.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionList {
    /// Only this project's: its folder, or a part of its name as project search takes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Only those in this state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<SessionState>,
    /// At most this many: all, for a chat 20.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// The next_cursor of the page before, with the same project and state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// In full.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full: Option<bool>,
}

impl SessionList {
    /// Every session whole, for an area that asks as part of another call: a
    /// chat's call would otherwise get a chat's page of lines.
    pub fn every() -> SessionList {
        SessionList {
            limit: Some(u32::MAX),
            full: Some(true),
            ..SessionList::default()
        }
    }
}

/// Read a pane's screen and input blocker, or with lines or all the scrollback too: an agent's whole answer, in parts for a chat.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionRead {
    /// A session id or name.
    pub session: String,
    /// A pane id. Defaults to the session's active pane.
    pub pane: Option<u32>,
    /// Keep this many of the newest lines, including scrollback.
    pub lines: Option<usize>,
    /// Return the whole scrollback and screen.
    pub all: Option<bool>,
    /// The next_cursor of the part before, or "answer" for the agent's whole last answer: goes on with the lines above it. Lines may come twice if the session writes meanwhile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

/// Paste text and normally press Enter, which is refused while the pane asks something: session_reply answers that. Waits up to a minute for the user to finish a half-written message, then is refused. The receipt confirms transport only.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionSend {
    /// A session id or name.
    pub session: String,
    /// The text to paste in one go. Text longer than the node's threshold (16 KiB unless configured) goes as a file, and a line naming it is pasted.
    pub text: String,
    /// A pane id. Defaults to the session's active pane.
    pub pane: Option<u32>,
    /// Press Enter after the paste. Defaults to true.
    pub enter: Option<bool>,
    /// Send only while a coding agent runs in the pane, not to the shell it leaves when it quits: refused with no_agent, and nothing is sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_only: Option<bool>,
    /// Wait up to a minute while the user has a message half written there, as what an agent sends always does, instead of being refused at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_for_draft: Option<bool>,
    /// The issue (a Bead) the text is about, named last in the line Ahjo puts first in what an agent sends an agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<String>,
    /// When the session was created, in seconds since 1970. One created at another time is refused: a restarted tmux server gives its ids out again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<i64>,
}

/// How long a launch with a brief waits in all for its agent to take it.
pub const LAUNCH_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// How long a caller waits for `session_launch`: the launch's own wait for
/// its agent, and the start before it.
pub const LAUNCH_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(LAUNCH_WAIT.as_secs() + 15);

/// Start a new session running a harness in a folder. With a brief, start a coding agent on it and wait up to a minute for it to begin.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionLaunch {
    /// An absolute folder, one under ~, or a fragment of a project's name as project search takes it.
    pub folder: String,
    /// The agent's first message, as to a colleague: what is wanted and why, what is known or unsure, and room to disagree.
    #[schemars(extend("x-ahjo-cli-positional" = true))]
    pub brief: Option<String>,
    /// The issue the session is started for; refused when there is no such issue. The session is marked with it, and a brief ends with it. Without a brief, an agent is told to lead the issue.
    pub issue: Option<String>,
    /// A harness from the node's launcher, by its id or its program's name, such as shell, claude, codex or grok. Defaults to the first agent in the launcher.
    pub harness: Option<String>,
    /// Letters, digits, _ and -, at most 50. Say what it is for after two letters for its harness (cc-scrollbar-fix). Defaults to those letters with the first words of the issue's title, else with the folder's name (cc-ahjo).
    pub name: Option<String>,
    /// The whole flag line. Defaults to the harness's configured flags.
    pub flags: Option<String>,
    /// Initial terminal columns. Supply with rows.
    pub cols: Option<NonZeroU16>,
    /// Initial terminal rows. Supply with cols.
    pub rows: Option<NonZeroU16>,
    /// Install hooks that report completion and requests for input. Defaults to true with a brief, else false.
    pub install_completion_hooks: Option<bool>,
    /// Whose tmux server runs it. Defaults to the node's own.
    pub user: Option<String>,
}

/// Copy a session's harness and folder on the same server under the next free name.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionCopy {
    /// A session id or name.
    pub session: String,
    /// Install completion hooks. Defaults to false.
    pub install_completion_hooks: Option<bool>,
    /// Initial terminal columns. Supply with rows.
    pub cols: Option<NonZeroU16>,
    /// Initial terminal rows. Supply with cols.
    pub rows: Option<NonZeroU16>,
}

/// Search all sessions' scrollback and return matching lines with their session names.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionSearch {
    /// Literal text. Case matters when the query contains a capital letter.
    pub query: String,
}

/// Press named keys or type literal text into a session's pane.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionSendKeys {
    /// A session id or name.
    pub session: String,
    /// Enter, Tab, Escape, BSpace, Space, arrows, Home, End, PageUp, PageDown, Delete, C-<letter>, or literal text.
    pub keys: Vec<String>,
    /// A pane id. Defaults to the session's active pane.
    pub pane: Option<u32>,
}

/// Rename a session, after checking that its tmux server has no session with that name, or say which issue it works on.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionEdit {
    /// A session id or name.
    pub session: String,
    /// Change it only if it was made then, as session_list says, and not another that got its id when tmux started again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<i64>,
    /// The new name with letters, digits, _ and -, at most 50.
    #[schemars(extend("x-ahjo-cli-positional" = true))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The issue it works on from now, or an empty text for none. Any other than the one it was started for makes it no longer dedicated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<String>,
}

/// End a session, its agent and everything running in it.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionDelete {
    /// A session id or name.
    pub session: String,
    /// End it only if it was made then, as session_list says, and not another that got its id when tmux started again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<i64>,
    /// End it only while it is dedicated to this issue, its agent is not working and it runs nothing but an agent or a shell. Otherwise it stays, and the answer says why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dedicated_to: Option<String>,
    /// Only say whether it would end.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub check: bool,
}

/// Set mouse mode on all tmux servers this node follows.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionEditMouse {
    /// On lets tmux scroll and select. Off passes the wheel and clicks to the program.
    pub mouse: MouseMode,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MouseMode {
    On,
    Off,
}

/// Mark a session's last report as seen.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionMarkSeen {
    /// A session id or name.
    pub session: String,
    /// The report's time (its `at`) when it was seen: a newer report stays unseen. Defaults to the latest report.
    pub at: Option<u64>,
}

/// Find project folders on this node by name or path, best match first. Retired projects are left out, and so is a Git worktree of a listed project.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectSearch {
    /// A fragment of the project's name or words in its path.
    pub query: String,
    /// Search the retired projects too.
    #[serde(default)]
    pub retired: bool,
}

/// Show where a session's agent is: working, needing input with its question, finished or idle, with its last report and the bottom of its screen.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionShow {
    /// A session id or name.
    pub session: String,
    /// Wait up to this many seconds while the agent works. Defaults to zero and is capped at 90.
    pub wait: Option<u64>,
    /// How many of the screen's bottom lines to return. Defaults to 40. session_read has the lines above.
    pub lines: Option<NonZeroUsize>,
}

/// Follow sessions' agents over time, for a program that shows them (a light, a dashboard): blocks until any one's state changes or its report is seen, then lists every state with a cursor to pass back next call. To look at one session now, use session_show.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionWait {
    /// Session ids or names to follow; every session on the node when none are given.
    #[serde(default)]
    pub session: Vec<String>,
    /// The cursor the last call returned. Without one the states come at once.
    pub since: Option<String>,
    /// How many seconds to wait for a change. Defaults to 60 and is capped at 90.
    pub seconds: Option<u64>,
}

/// Reply to an agent's menu with an option key or send the text as a follow-up, and wait to see the agent take it.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionReply {
    /// A session id or name.
    pub session: String,
    /// The option key or the text to paste and submit.
    pub text: String,
    /// The issue (a Bead) the text is about, named last in the line Ahjo puts first in what an agent sends an agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SessionsListed {
    pub node: NodeId,
    pub sessions: Vec<ListedSession>,
    /// How many sessions there are in all, on this page and the others.
    #[serde(default)]
    pub total: usize,
    /// Where the next page starts; absent on the last page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    /// The tmux servers that could not be listed now: their sessions are told
    /// as an earlier listing found them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unlisted: Vec<UnlistedServer>,
    /// What this summary leaves out, and what gives it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortened: Option<String>,
}

/// A tmux server that could not be listed.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
pub struct UnlistedServer {
    /// Whose it is; absent for the node's own user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    pub why: String,
    /// When it last was, in seconds since the Unix epoch; absent when never,
    /// and none of its sessions are then told.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_listed: Option<u64>,
}

impl std::fmt::Display for UnlistedServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.user {
            Some(user) => write!(f, "the sessions of {user} could not be listed")?,
            None => write!(f, "the node's own sessions could not be listed")?,
        }
        write!(f, " ({}), ", self.why)?;
        let Some(last) = self.last_listed else {
            return write!(f, "and never were");
        };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let ago = now.map_or(0, |now| now.as_secs().saturating_sub(last));
        write!(f, "and last were {ago} s ago")
    }
}

impl SessionsListed {
    /// The sessions listed whole, as all are to a caller that is no chat.
    pub fn whole(self) -> impl Iterator<Item = SessionSummary> {
        self.sessions.into_iter().filter_map(|listed| match listed {
            ListedSession::Full(session) => Some(*session),
            ListedSession::Line(_) => None,
        })
    }
}

/// A session as a list gives it: whole, or for a chat in a line.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum ListedSession {
    Full(Box<SessionSummary>),
    Line(SessionLine),
}

/// A session in short: what tells it apart and says how it is.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SessionLine {
    /// What session_show takes.
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    pub harness: SessionHarness,
    pub state: SessionState,
    /// Seconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_output: Option<u64>,
    /// The name of its project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// The issue it works on, as issue_show takes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<String>,
    /// What its agent reported last, while nobody has seen it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SessionSummary {
    pub id: String,
    pub name: String,
    /// When it was made, in seconds since the Unix epoch: with its id, what finds it after it is renamed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<i64>,
    pub user: Option<String>,
    pub active: bool,
    /// Seconds since the Unix epoch.
    pub last_output: Option<u64>,
    pub harness: SessionHarness,
    pub state: SessionState,
    pub panes: Vec<PaneSummary>,
    pub report: Option<SessionReport>,
    /// The folder it was started in, while known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_folder: Option<String>,
    /// The project holding that folder; left out in no project and until the node has found its projects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<crate::SessionProject>,
    /// The issue it works on, by its canonical reference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<String>,
    /// It was started for that issue alone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dedicated: bool,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum SessionHarness {
    ClaudeCode,
    OpenaiCodex,
    Pi,
    GrokBuild,
    Antigravity,
    Freehand,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum SessionState {
    Working,
    NeedsInput,
    Idle,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct PaneSummary {
    pub id: u32,
    pub cols: u16,
    pub rows: u16,
    pub waiting: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SessionReport {
    #[serde(flatten)]
    pub report: AgentReport,
    pub seen: bool,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SessionReadout {
    pub node: NodeId,
    pub session: String,
    pub pane: u32,
    /// Which lines these are, and what gives the others.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cut: Option<String>,
    /// Where the lines above these are; absent when there are none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    /// An active tmux pane mode or input-disabled, sampled when read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_blocked: Option<String>,
    /// Of an agent's answer: when it was given, in milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_at: Option<u64>,
    /// Why a later turn may have made that answer old.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maybe_old: Option<String>,
    pub text: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SessionSent {
    pub node: NodeId,
    pub session: String,
    pub pane: u32,
    pub sent: bool,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SessionLaunched {
    pub node: NodeId,
    pub session: String,
    pub name: String,
    /// The folder it started in, as the launcher was given it.
    pub folder: String,
    /// The launcher's id for the harness it runs.
    pub harness: String,
    pub warning: Option<String>,
    /// What came of the brief, when the launch had one.
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub brief: Option<BriefOutcome>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SessionsSearched {
    pub node: NodeId,
    pub matches: Vec<SessionMatch>,
    pub panes: u32,
    pub truncated: bool,
    /// The tmux servers that could not be listed now: their sessions are told
    /// as an earlier listing found them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unlisted: Vec<UnlistedServer>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SessionMatch {
    /// The name of the session holding the pane.
    pub session: String,
    pub pane: u32,
    pub line: u32,
    pub text: String,
    pub before: String,
    pub after: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SessionRenamed {
    pub node: NodeId,
    pub session: String,
    pub name: String,
    /// The issue given, by its canonical reference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<String>,
    /// Whether it is still dedicated to that issue; left out when no issue was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dedicated: Option<bool>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SessionKilled {
    pub node: NodeId,
    pub session: String,
    pub killed: bool,
    /// Why it stays, or would.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct MouseSet {
    pub node: NodeId,
    pub mouse: MouseMode,
    pub applied: usize,
    pub total: usize,
    pub failures: Vec<String>,
}

impl MouseSet {
    /// `mouse on, on 2 of 2 tmux servers`, then each failure.
    pub fn words(&self) -> String {
        let mut text = format!(
            "mouse {}, on {} of {} tmux servers",
            match self.mouse {
                MouseMode::On => "on",
                MouseMode::Off => "off",
            },
            self.applied,
            self.total
        );
        for failure in &self.failures {
            text.push_str("; ");
            text.push_str(failure);
        }
        text
    }
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SessionSeenResult {
    pub node: NodeId,
    pub session: String,
    /// A report was marked seen: false when the session has none, it was
    /// seen already, or a newer one came after `at`.
    pub report: bool,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ProjectsFound {
    pub node: NodeId,
    pub projects: Vec<ProjectSummary>,
    pub more: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub none: Option<String>,
}

/// A project: a folder holding a Beads store.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct ProjectSummary {
    pub path: String,
    /// The name its store gives (`custom.project.name`), else its folder's.
    pub name: String,
    /// As its store says (`custom.project.status`); none for an active
    /// project, or one whose store could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<ProjectStatus>,
    /// What the project is, in one line, as its store says
    /// (`custom.project.about`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
    /// The prefix of its issues' ids (`issue_prefix`, `ctx` for
    /// `ctx-rhn`), as its store says: how an issue finds its project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    /// The folder is a Git repository too.
    pub git: bool,
    /// Why its store could not be read: its name and status are unknown,
    /// and a launch must name its folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unreadable: Option<String>,
}

impl ProjectSummary {
    pub fn retired(&self) -> bool {
        self.status == Some(ProjectStatus::Retired)
    }
}

/// A project that is not active, as its store says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ProjectStatus {
    /// Set aside for now; still listed and launched.
    Paused,
    /// Done with: listed and found only when asked for.
    Retired,
}

impl ProjectStatus {
    pub fn word(self) -> &'static str {
        match self {
            Self::Paused => "paused",
            Self::Retired => "retired",
        }
    }
}

impl std::str::FromStr for ProjectStatus {
    type Err = String;

    /// `paused` or `retired`; any other word is refused, saying which
    /// there are.
    fn from_str(word: &str) -> Result<Self, String> {
        match word {
            "paused" => Ok(Self::Paused),
            "retired" => Ok(Self::Retired),
            other => Err(format!(
                "custom.project.status is {other:?}; it is paused or retired, or unset for an active project"
            )),
        }
    }
}

/// Where a session's agent is, as session show, launch and reply say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum AgentState {
    Working,
    NeedsInput,
    Finished,
    Idle,
    Gone,
}

impl AgentState {
    pub fn word(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::NeedsInput => "needs-input",
            Self::Finished => "finished",
            Self::Idle => "idle",
            Self::Gone => "gone",
        }
    }
}

/// What an agent said when it last stopped.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct AgentReport {
    pub kind: ReportKind,
    pub summary: String,
    pub at: u64,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum ReportKind {
    Finished,
    NeedsInput,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SessionShown {
    pub node: NodeId,
    pub session: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub state: AgentState,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub detail: Option<AgentDetail>,
    /// How much more there is above `screen`, and what reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub above: Option<String>,
    /// What to know of this answer: that the session has ended, or that its
    /// server could not be listed and how old what is told is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub say: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waited_seconds: Option<u64>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SessionsWaited {
    pub node: NodeId,
    /// Each session followed, in the order asked for, or the node's order.
    pub sessions: Vec<SessionWaited>,
    /// What to pass as `since` next time, to wait for the next change.
    pub cursor: String,
    /// Something differs from `since`; false when the wait ended first.
    pub changed: bool,
    /// The tmux servers that could not be listed now: their sessions are told
    /// as an earlier listing found them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unlisted: Vec<UnlistedServer>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SessionWaited {
    /// The session's id, or the id or name asked for when it is gone.
    pub session: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub state: AgentState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report: Option<SessionReport>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct AgentDetail {
    pub question: Option<String>,
    pub report: Option<AgentReport>,
    pub last_output_seconds_ago: Option<u64>,
    pub screen: Option<String>,
    /// The agent's last answer, for a chat, when the terminal keeps only the screen of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<SessionAnswer>,
}

/// An agent's answer as it wrote it, or the end of a long one.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SessionAnswer {
    /// When it was given, in milliseconds since the Unix epoch.
    pub answered_at: u64,
    /// Why a later turn may have made it old.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maybe_old: Option<String>,
    /// What is left out, and the call that reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<String>,
    pub text: String,
}

/// What came of a launch's brief: whether it was sent, and where the agent
/// is since.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct BriefOutcome {
    pub state: AgentState,
    #[serde(flatten)]
    pub detail: AgentDetail,
    /// Whether the harness got the brief: false when it was not sent, or
    /// when the harness quit as it went in.
    pub brief_sent: bool,
    pub say: String,
    pub follow: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SessionReplied {
    pub node: NodeId,
    pub session: String,
    pub name: String,
    pub state: AgentState,
    #[serde(flatten)]
    pub detail: AgentDetail,
    pub sent: ReplyKind,
    /// How to read what the agent answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReplyKind {
    Key,
    Text,
}

/// List a harness's available launch flags from its help output.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionListLaunchFlags {
    pub harness: String,
}

/// List the launcher's agent harnesses, in its order: a launch that names none starts the first.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListLauncher {}

/// List child folders of an absolute directory or one under `~/`.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionListFolders {
    pub path: String,
}

/// List the projects under the launcher's search roots: each folder holding a Beads store, with the name and status its store gives. Retired projects are left out, and so is a Git worktree of a listed project.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListProjects {
    /// List the retired projects too.
    #[serde(default)]
    pub retired: bool,
}

/// List the windows and active panes of a session.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionListWindows {
    /// A session name or id from session list.
    pub session: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct TerminalWindow {
    pub index: u32,
    pub name: String,
    pub pane: u32,
    pub cwd: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SessionLaunchFlagsListed {
    pub flags: Vec<crate::Flag>,
}
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct LauncherListed {
    pub harnesses: Vec<LauncherHarness>,
}

/// An agent harness as the launcher starts it.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct LauncherHarness {
    /// What a launch names it by, such as claude-code or codex.
    pub id: String,
    /// The program it runs.
    pub command: String,
    /// The flag line it starts with: its model and effort, as configured.
    pub flags: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SessionFoldersListed {
    pub folders: Vec<String>,
}
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ProjectsListed {
    pub projects: Vec<ProjectSummary>,
}
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SessionWindowsListed {
    pub windows: Vec<TerminalWindow>,
}

ahjo_core::typed_commands! {
    names NAMES;
    SessionRead => "session_read", SessionReadout;
    SessionSend => "session_send", SessionSent;
    SessionListLaunchFlags => "session_list_launch_flags", SessionLaunchFlagsListed;
    SessionListFolders => "session_list_folders", SessionFoldersListed;
    ListLauncher => "launcher_list", LauncherListed;
    ListProjects => "project_list", ProjectsListed;
    SessionListWindows => "session_list_windows", SessionWindowsListed;
    SessionList => "session_list", SessionsListed;
    SessionLaunch => "session_launch", SessionLaunched, timeout LAUNCH_TIMEOUT;
    SessionCopy => "session_copy", SessionLaunched;
    SessionSearch => "session_search", SessionsSearched;
    SessionSendKeys => "session_send_keys", SessionSent;
    SessionEdit => "session_edit", SessionRenamed;
    SessionDelete => "session_delete", SessionKilled;
    SessionEditMouse => "session_edit_mouse", MouseSet;
    SessionMarkSeen => "session_mark_seen", SessionSeenResult;
    SessionShow => "session_show", SessionShown;
    SessionWait => "session_wait", SessionsWaited;
    SessionReply => "session_reply", SessionReplied;
    ProjectSearch => "project_search", ProjectsFound;
}
