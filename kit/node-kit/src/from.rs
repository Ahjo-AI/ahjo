//! Where text put into a session came from (/srv/AGENTS.md, Messages
//! between agents): text an agent sends through Ahjo into another agent
//! starts with one line naming its sender,
//! `[from <session> (<id>) · <harness> · <model> · <effort> · <Bead>]`, so
//! the user's own prompts, which carry none, stay apart from agents'
//! messages in transcripts.
//!
//! The command line inside an agent's tmux pane says who it is
//! ([`Session::here`]) in the call's `_meta` ([`META`]). The node keeps that
//! as the call's [`sender`], and the commands that put text into an
//! agent's pane write the line with [`stamped`]. A call from the app,
//! another area, a command line outside an agent, or a connector (whose
//! tool set marks its own line, [`crate::mcp::ToolSet::mark`]) has no
//! sender, and its text goes as it is. A field that cannot be read is left
//! out, never guessed.

use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::http::{HeaderMap, HeaderValue};
use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::identity::Identity;
use crate::private::{PrivateList, PrivateRoots};

/// The key in a `tools/call` request's `_meta` that names the calling
/// session.
pub const META: &str = "ahjo/from";

/// The header of a typed command that names the calling session, as JSON
/// ([`Session::as_header`]). Only a product's server reads it.
pub(crate) const HEADER: &str = "ahjo-from";

/// What the sender line starts with.
const OPENS: &str = "[from ";

/// What separates the line's fields.
const BETWEEN: &str = " · ";

/// The agent session a call came from, as its command line reads it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    /// The tmux session's name.
    pub name: String,
    /// The tmux session's id, `$190`.
    pub id: String,
    /// The harness in the pane, by `session list`'s words: `claude-code`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    /// The model the harness answers with: `Opus 5.5`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The harness's reasoning effort: `medium`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// Whether what leaves the machine for good may name it: its own machine
    /// says that its folders are in no private workspace, nor is it named
    /// after one. One that does not say so may be in one.
    #[serde(default)]
    pub is_open: bool,
}

tokio::task_local! {
    static SENDER: Option<Session>;
    static BY_USER: bool;
}

/// Whether the current command's call says that the user pressed it in
/// another app ([`ahjo_core::view::BY_USER`]); a call that says nothing is
/// an agent's.
pub fn by_user() -> bool {
    BY_USER.try_with(|by_user| *by_user).unwrap_or(false)
}

/// `work` run as a call that says so, or not.
pub(crate) async fn scope_by_user<F: std::future::Future>(by_user: bool, work: F) -> F::Output {
    BY_USER.scope(by_user, work).await
}

/// The agent session the current command's call came from; none outside a
/// call, or when the caller named none.
pub fn sender() -> Option<Session> {
    SENDER.try_with(Clone::clone).ok().flatten()
}

/// `work` run with `sender` as its call's sender.
pub(crate) async fn scope<F: std::future::Future>(sender: Option<Session>, work: F) -> F::Output {
    SENDER.scope(sender, work).await
}

/// As [`scope`], for work on a thread that may block.
pub(crate) fn sync_scope<R>(sender: Option<Session>, work: impl FnOnce() -> R) -> R {
    SENDER.sync_scope(sender, work)
}

/// `work` under the current call's sender, for work moved to a task of its
/// own, where task-locals do not follow.
pub(crate) fn carry<F: std::future::Future>(
    work: F,
) -> impl std::future::Future<Output = F::Output> {
    let (sender, by_user) = (sender(), by_user());
    async move { BY_USER.scope(by_user, SENDER.scope(sender, work)).await }
}

impl Session {
    /// The line naming the session, with `issue` last when given.
    pub fn line(&self, issue: Option<&str>) -> String {
        let issue = (issue.map(one_line)).filter(|issue| !issue.is_empty());
        let issue = issue.map_or_else(String::new, |issue| format!("{BETWEEN}{issue}"));
        format!("{OPENS}{}{issue}]", self.label())
    }

    /// The session as its line names it: `lead ($3) · claude-code · Opus 5.5`.
    pub fn label(&self) -> String {
        let mut fields = vec![self.named()];
        fields.extend(
            [&self.harness, &self.model, &self.effort]
                .into_iter()
                .flatten()
                .map(String::as_str)
                .map(one_line),
        );
        fields.join(BETWEEN)
    }

    /// The session as a record that leaves the machine names it, such as a
    /// commit: its [`Session::label`], or no more than its harness and model
    /// where it may be in a private workspace. Empty where those are not known.
    pub fn signature(&self) -> String {
        if self.is_open {
            return self.label();
        }
        let known = [&self.harness, &self.model].into_iter().flatten();
        let known: Vec<String> = known.map(|field| one_line(field)).collect();
        known.join(BETWEEN)
    }

    /// The value of [`HEADER`]; none where a header cannot hold it.
    pub(crate) fn as_header(&self) -> Option<HeaderValue> {
        HeaderValue::from_bytes(&serde_json::to_vec(self).ok()?).ok()
    }

    /// The session that a request's [`HEADER`] names.
    pub(crate) fn of_header(headers: &HeaderMap) -> Option<Session> {
        serde_json::from_slice(headers.get(HEADER)?.as_bytes()).ok()
    }

    /// The first field: `lead ($3)`.
    fn named(&self) -> String {
        format!("{} ({})", one_line(&self.name), one_line(&self.id))
    }

    /// Whether `line` is this session's own sender line.
    fn owns(&self, line: &str) -> bool {
        line.strip_prefix(&format!("{OPENS}{}", self.named()))
            .is_some_and(|rest| rest.starts_with(']') || rest.starts_with(BETWEEN))
    }
}

/// `text` as the current call's sender sends it: with the sender's line
/// first. Text that already starts with the sender's own line (an agent
/// that wrote it by hand, or a retry) goes as it is; text that starts with
/// another sender's line is being passed on, and gets this sender's line
/// above it. Without a sender, `text` as it is.
pub fn stamped(text: String, issue: Option<&str>) -> String {
    match sender() {
        Some(sender) if !split(&text).is_some_and(|(first, _)| sender.owns(first)) => {
            format!("{}\n{text}", sender.line(issue))
        }
        _ => text,
    }
}

/// The sender line `text` starts with, and the rest after it.
pub fn split(text: &str) -> Option<(&str, &str)> {
    let first = text.lines().next()?;
    if !(first.starts_with(OPENS) && first.trim_end().ends_with(']')) {
        return None;
    }
    let rest = text[first.len()..]
        .strip_prefix("\r\n")
        .or_else(|| text[first.len()..].strip_prefix('\n'))
        .unwrap_or("");
    Some((first, rest))
}

/// The Bead or issue a session's sender line names, its last field: one
/// word, a prefix and an id (`ahjo-c6l9`), and no harness's name. The
/// line's other fields never look so: the session and the model have a
/// space, and an effort no `-`.
pub fn issue_of(line: &str) -> Option<&str> {
    let inside = line.strip_prefix(OPENS)?.strip_suffix(']')?;
    let fields: Vec<&str> = inside.split(BETWEEN).collect();
    let (first, last) = match fields.as_slice() {
        [first, .., last] => (*first, *last),
        _ => return None,
    };
    let issue = first.ends_with(')')
        && !HARNESSES.iter().any(|(_, name)| *name == last)
        && last.split_once('-').is_some_and(|(prefix, id)| {
            !prefix.is_empty()
                && !id.is_empty()
                && prefix.bytes().all(|b| b.is_ascii_alphanumeric())
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        });
    issue.then_some(last)
}

/// Whether `text` is typed to a harness as keys, not said to its agent: a
/// menu's answer (`1`, `y`) or a slash command (`/compact`), which must
/// stay first for the harness to take it.
pub fn is_keys(text: &str) -> bool {
    let text = text.trim();
    let menu = text.parse::<usize>().is_ok()
        || (text.len() == 1 && text.bytes().all(|b| b.is_ascii_alphanumeric()));
    let command = text
        .split_whitespace()
        .next()
        .and_then(|word| word.strip_prefix('/'))
        .is_some_and(|name| !name.is_empty() && !name.contains('/'));
    menu || command
}

/// A field without line breaks or brackets that would end the line early.
fn one_line(field: &str) -> String {
    field
        .chars()
        .map(|c| match c {
            '\n' | '\r' | ']' => ' ',
            c => c,
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

/// How long the command line waits for tmux to name its session.
const TMUX_WAIT: Duration = Duration::from_secs(2);

/// How much of the end of a Claude Code transcript is read for its model.
const TRANSCRIPT_TAIL: u64 = 256 * 1024;

impl Session {
    /// The agent session this process runs in: the tmux pane `TMUX_PANE`
    /// names, when the program in its foreground is a coding agent's
    /// harness. A shell (the user typing `ahjo`) is no agent, and nor is
    /// a process outside tmux: neither has a sender.
    pub async fn here() -> Option<Session> {
        Session::of(&|name: &str| std::env::var(name).ok()).await
    }

    /// As [`Session::here`], reading the environment through `var`.
    pub async fn of(var: &(dyn Fn(&str) -> Option<String> + Sync)) -> Option<Session> {
        let pane = var("TMUX_PANE").filter(|p| p.starts_with('%'))?;
        let socket = var("TMUX")
            .and_then(|tmux| tmux.split(',').next().map(str::to_owned))
            .filter(|s| !s.is_empty())?;
        let program = var("AHJO_TMUX").unwrap_or_else(|| "tmux".into());
        let asked = tokio::process::Command::new(program)
            // Without -u a folder's letters outside ASCII are told as `_`.
            .args(["-u", "-S", &socket, "display-message", "-p", "-t", &pane])
            .arg(format!(
                "#{{session_name}}\t#{{session_id}}\t#{{pane_current_command}}\t{FOLDERS}"
            ))
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .output();
        let output = tokio::time::timeout(TMUX_WAIT, asked).await.ok()?.ok()?;
        if !output.status.success() {
            return None;
        }
        let said = String::from_utf8(output.stdout).ok()?;
        let mut fields = said.trim_end_matches(['\r', '\n']).split('\t');
        let (name, id, command) = (fields.next()?, fields.next()?, fields.next()?);
        let folders: Vec<&str> = fields.collect();
        // Freehand runs as `python` and its commands under their own
        // names; each of them has its session folder in the environment.
        let freehand = var("FREEHAND_SESSION").filter(|dir| !dir.is_empty());
        let harness = harness(command).or(freehand.as_ref().map(|_| FREEHAND))?;
        let (model, effort) = match harness {
            CLAUDE_CODE => (claude_model(var), var("CLAUDE_EFFORT")),
            FREEHAND => freehand.map_or((None, None), |dir| freehand_settings(Path::new(&dir))),
            _ => (None, None),
        };
        Some(Session {
            name: name.to_owned(),
            id: id.to_owned(),
            harness: Some(harness.to_owned()),
            model,
            effort: effort.filter(|e| !e.trim().is_empty()),
            is_open: are_open(name, &folders, Identity::config_dir().ok().as_deref()),
        })
    }
}

/// The folders tmux tells of a session: where it was started, where its pane
/// was, and where the pane is now.
const FOLDERS: &str = "#{session_path}\t#{pane_start_path}\t#{pane_current_path}";

/// Whether none of a session's `folders`, as tmux told them, is in a private
/// workspace, nor has its `name` the name of one, by the lists that the node's
/// settings in `config` name. What cannot be told, such as a list that does
/// not read or a folder that is gone, may be in one.
fn are_open(name: &str, folders: &[&str], config: Option<&Path>) -> bool {
    let Some(lists) = config.and_then(private_lists) else {
        return false;
    };
    let read: Vec<PrivateRoots> = lists.iter().map(PrivateList::read).collect();
    let is_open = |folder: &&str| {
        std::fs::canonicalize(folder).is_ok_and(|real| {
            let held = |roots: &PrivateRoots| roots.holds(Path::new(folder)) || roots.holds(&real);
            !read.iter().any(held)
        })
    };
    folders.len() == FOLDERS.split('\t').count()
        && folders.iter().all(is_open)
        && !read.iter().any(|roots| roots.in_name(name))
}

/// The lists of private workspaces that the node's settings in the folder
/// `config` name; none where those do not read. A node runs with defaults
/// until it has settings, so there it has no list; without either, nothing
/// here says what is private.
fn private_lists(config: &Path) -> Option<Vec<PrivateList>> {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Names {
        private_workspaces: Option<PathBuf>,
    }
    let file = config.join(crate::config::FILE);
    if !file.exists() && !Identity::made_in(config) {
        return None;
    }
    let config = Config::load(&file).ok()?;
    let mut lists = Vec::new();
    for area in ["host", "terminals"] {
        if let Some(list) = config.section::<Names>(area).ok()?.private_workspaces {
            lists.push(PrivateList {
                list: Some(config.path(&list)),
                home: crate::config::home(),
            });
        }
    }
    Some(lists)
}

const CLAUDE_CODE: &str = "claude-code";
const FREEHAND: &str = "freehand";

/// The model and effort of a Freehand session now: its `config.json`,
/// which `/model` and `/effort` rewrite.
fn freehand_settings(dir: &Path) -> (Option<String>, Option<String>) {
    let config: serde_json::Value = std::fs::read(dir.join("config.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let field = |key: &str| {
        config[key]
            .as_str()
            .filter(|v| !v.trim().is_empty())
            .map(str::to_owned)
    };
    (field("model"), field("reasoning_effort"))
}

/// The harnesses Ahjo tells apart by the program a pane runs, each with
/// its name in `session list`: the program's name holds `claude` or
/// `codex`, or is one of the others.
const HARNESSES: &[(&str, &str)] = &[
    ("claude", CLAUDE_CODE),
    ("codex", "openai-codex"),
    ("pi", "pi"),
    ("grok", "grok-build"),
    ("agy", "antigravity"),
    ("freehand", FREEHAND),
    ("antigravity", "antigravity"),
];

/// The coding agent's harness a program is (a pane's command, a
/// launcher's), by `session list`'s words; `None` for anything else, a
/// shell included. The terminals area tells harnesses apart by this too.
pub fn harness(command: &str) -> Option<&'static str> {
    let program = command
        .trim()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let program = program.strip_suffix(".exe").unwrap_or(&program);
    HARNESSES
        .iter()
        .find(|(word, _)| match *word {
            "claude" | "codex" => program.contains(*word),
            word => program == word,
        })
        .map(|(_, name)| *name)
}

/// The model Claude Code last answered with in this session: the newest
/// `model` in its transcript (`CLAUDE_CODE_SESSION_ID`, under
/// `CLAUDE_CONFIG_DIR` or `~/.claude`). It follows a `/model` change, as
/// a launch flag would not.
fn claude_model(var: &(dyn Fn(&str) -> Option<String> + Sync)) -> Option<String> {
    let id = var("CLAUDE_CODE_SESSION_ID").filter(|id| {
        !id.is_empty()
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    })?;
    let config = var("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| var("HOME").map(|home| Path::new(&home).join(".claude")))?;
    let file = format!("{id}.jsonl");
    let transcript = std::fs::read_dir(config.join("projects"))
        .ok()?
        .filter_map(Result::ok)
        .map(|project| project.path().join(&file))
        .find(|path| path.is_file())?;
    last_model(&tail(&transcript, TRANSCRIPT_TAIL)?).map(|model| model_name(&model))
}

/// The last `bytes` of the file at `path`, as text.
fn tail(path: &Path, bytes: u64) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(bytes)))
        .ok()?;
    let mut read = Vec::new();
    file.read_to_end(&mut read).ok()?;
    Some(String::from_utf8_lossy(&read).into_owned())
}

/// The model of the newest assistant message in a transcript's text, one
/// JSON record a line. Only an assistant record's own `message.model`
/// counts: a tool's input or output may say `"model"` too.
fn last_model(text: &str) -> Option<String> {
    text.lines().rev().find_map(|line| {
        let record: serde_json::Value = serde_json::from_str(line).ok()?;
        if record["type"] != "assistant" {
            return None;
        }
        let model = record["message"]["model"].as_str()?;
        (!model.is_empty() && !model.starts_with('<')).then(|| model.to_owned())
    })
}

/// A Claude model id as people say it: `claude-opus-5-5` is `Opus 5.5`,
/// `claude-sonnet-4-5-20250929` is `Sonnet 4.5`. Any other id is kept.
fn model_name(id: &str) -> String {
    let Some(rest) = id.strip_prefix("claude-") else {
        return id.to_owned();
    };
    let words: Vec<&str> = rest.split('-').collect();
    let family = words
        .iter()
        .find(|w| w.chars().all(|c| c.is_ascii_alphabetic()) && !w.is_empty());
    let version: Vec<&str> = words
        .iter()
        .copied()
        .filter(|w| w.len() <= 2 && !w.is_empty() && w.bytes().all(|b| b.is_ascii_digit()))
        .collect();
    match family {
        Some(family) if !version.is_empty() => {
            let mut letters = family.chars();
            let first = letters.next().map(|c| c.to_ascii_uppercase());
            format!(
                "{}{} {}",
                first.into_iter().collect::<String>(),
                letters.as_str(),
                version.join(".")
            )
        }
        _ => id.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> Session {
        Session {
            name: "srv-lead".into(),
            id: "$190".into(),
            harness: Some("claude-code".into()),
            model: Some("Opus 5.5".into()),
            effort: Some("medium".into()),
            is_open: true,
        }
    }

    #[test]
    fn a_session_is_named_for_good_only_by_a_machine_that_calls_it_open() {
        assert_eq!(session().signature(), session().label());
        let private = Session {
            is_open: false,
            ..session()
        };
        assert_eq!(private.signature(), "claude-code · Opus 5.5");
        // One from before this was said.
        let said = r#"{"name":"tavern-books","id":"$3","harness":"grok-build"}"#;
        let older: Session = serde_json::from_str(said).unwrap();
        assert_eq!(older.signature(), "grok-build");
    }

    #[cfg(unix)]
    #[test]
    fn a_session_with_a_folder_in_a_private_workspace_is_not_open() {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().canonicalize().unwrap();
        for folder in ["työ/deep", "open", "node"] {
            std::fs::create_dir_all(at.join(folder)).unwrap();
        }
        std::os::unix::fs::symlink(at.join("työ/deep"), at.join("open/link")).unwrap();
        let config = at.join("node");
        let is_open = |folders: [&str; 3]| {
            let folders = folders.map(|folder| at.join(folder).display().to_string());
            are_open(
                "lead",
                &folders.each_ref().map(String::as_str),
                Some(&config),
            )
        };
        let open = ["open"; 3];
        // No node here, so nothing says what is private.
        assert!(!is_open(open));
        // One that runs without settings, and settings that name no list.
        std::fs::write(config.join("node"), "").unwrap();
        assert!(is_open(open));
        std::fs::remove_file(config.join("node")).unwrap();
        std::fs::write(config.join("config.toml"), "").unwrap();
        assert!(is_open(open) && is_open(["työ"; 3]));
        let list = at.join("list.json");
        std::fs::write(
            &list,
            format!(r#"{{"roots": [{{"path": {:?}}}]}}"#, at.join("työ")),
        )
        .unwrap();
        for area in ["host", "terminals"] {
            let named = format!("[{area}]\nprivate_workspaces = {list:?}\n");
            std::fs::write(config.join("config.toml"), named).unwrap();
            assert!(is_open(open), "{area}");
            let (at, config) = (at.join("open").display().to_string(), Some(&*config));
            for (name, is_named) in [("työ", true), ("a-työ", true), ("työt", false)] {
                assert_eq!(
                    are_open(name, &[at.as_str(); 3], config),
                    !is_named,
                    "{name}"
                );
            }
            for private in ["työ", "työ/deep", "open/link", "gone"] {
                for place in 0..3 {
                    let mut folders = open;
                    folders[place] = private;
                    assert!(!is_open(folders), "{area}: {private} at {place}");
                }
            }
        }
        // What is not told, a list that does not read, and settings that do not.
        assert!(!are_open("lead", &[], Some(&config)));
        assert!(!are_open("lead", &["", "", ""], Some(&config)));
        assert!(!are_open("lead", &["/"; 3], None));
        std::fs::write(&list, "{").unwrap();
        assert!(!is_open(open));
        std::fs::write(config.join("config.toml"), "[host").unwrap();
        assert!(!is_open(open));
    }

    #[test]
    fn the_line_names_what_is_known_and_leaves_out_the_rest() {
        assert_eq!(
            session().line(Some("srv-umdj")),
            "[from srv-lead ($190) · claude-code · Opus 5.5 · medium · srv-umdj]"
        );
        let label = session().label();
        assert_eq!(label, "srv-lead ($190) · claude-code · Opus 5.5 · medium");
        let bare = Session {
            harness: Some("openai-codex".into()),
            model: None,
            effort: None,
            ..session()
        };
        assert_eq!(
            bare.line(Some(" ")),
            "[from srv-lead ($190) · openai-codex]"
        );
        assert_eq!(
            bare.line(Some("a]\nb")),
            "[from srv-lead ($190) · openai-codex · a  b]",
            "a field cannot end or break the line"
        );
    }

    #[test]
    fn a_header_holds_a_session_whatever_its_name() {
        let named = Session {
            name: "työ \"1\"\n".into(),
            ..session()
        };
        let headers = HeaderMap::from_iter([(
            axum::http::HeaderName::from_static(HEADER),
            named.as_header().unwrap(),
        )]);
        assert_eq!(Session::of_header(&headers), Some(named));
        let strange = HeaderValue::from_static("lead");
        let headers =
            HeaderMap::from_iter([(axum::http::HeaderName::from_static(HEADER), strange)]);
        assert_eq!(Session::of_header(&headers), None);
    }

    #[test]
    fn a_freehand_session_names_its_model_and_effort() {
        let dir = std::env::temp_dir().join(format!("ahjo-from-freehand-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("config.json"),
            r#"{"provider":"openai-responses","model":"gpt-6-luna","reasoning_effort":"high"}"#,
        )
        .unwrap();
        assert_eq!(
            freehand_settings(&dir),
            (Some("gpt-6-luna".into()), Some("high".into()))
        );
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(freehand_settings(&dir), (None, None));
        assert_eq!(harness("freehand"), Some("freehand"));
    }

    #[tokio::test]
    async fn text_is_stamped_once_and_only_with_a_sender() {
        assert_eq!(stamped("hello".into(), None), "hello", "no call, no sender");
        let sent = scope(Some(session()), async {
            stamped("hello".into(), Some("ahjo-c6l9"))
        })
        .await;
        assert_eq!(
            sent,
            "[from srv-lead ($190) · claude-code · Opus 5.5 · medium · ahjo-c6l9]\nhello"
        );
        let again = scope(Some(session()), async { stamped(sent.clone(), None) }).await;
        assert_eq!(again, sent, "the sender's own line is not written twice");
        let other = Session {
            name: "ops".into(),
            id: "$7".into(),
            harness: None,
            model: None,
            effort: None,
            is_open: true,
        };
        let passed_on = scope(Some(other), async { stamped(sent.clone(), None) }).await;
        assert_eq!(
            passed_on,
            format!("[from ops ($7)]\n{sent}"),
            "who passes another's message on is named above it"
        );
        let chat = "[from ChatGPT · Ahjo connector assistant · call 3f · 7 Dec 2026 16:57]\n\nhi";
        let forwarded = scope(Some(session()), async { stamped(chat.into(), None) }).await;
        assert!(
            forwarded.starts_with("[from srv-lead ($190)"),
            "{forwarded}"
        );
        let unsaid = scope(None, async { stamped("hi".into(), None) }).await;
        assert_eq!(unsaid, "hi");
    }

    #[test]
    fn a_session_lines_issue_is_its_last_field_when_it_reads_as_one() {
        assert_eq!(
            issue_of("[from lead ($1) · claude-code · Opus 5.5 · high · ahjo-c6l9]"),
            Some("ahjo-c6l9")
        );
        assert_eq!(
            issue_of("[from lead ($1) · claude-code · srv-umdj.2]"),
            Some("srv-umdj.2")
        );
        assert_eq!(
            issue_of("[from lead ($1) · claude-code]"),
            None,
            "a harness"
        );
        assert_eq!(issue_of("[from lead ($1) · openai-codex]"), None);
        assert_eq!(
            issue_of("[from lead ($1) · claude-code · Opus 5.5 · high]"),
            None
        );
        assert_eq!(issue_of("[from lead ($1)]"), None);
        assert_eq!(
            issue_of("[from ChatGPT · Ahjo connector assistant · call 3f · 7 Dec 2026 16:57]"),
            None
        );
    }

    #[test]
    fn keys_for_a_harness_are_told_from_words_for_its_agent() {
        for keys in ["1", " 12 ", "y", "/compact", "/model opus"] {
            assert!(is_keys(keys), "{keys}");
        }
        for words in ["Fix it", "/srv/ahjo fails", "yes", "/"] {
            assert!(!is_keys(words), "{words}");
        }
    }

    #[test]
    fn a_sender_line_is_split_from_its_text() {
        assert_eq!(
            split("[from x ($1)]\nbody\nmore"),
            Some(("[from x ($1)]", "body\nmore"))
        );
        assert_eq!(split("[from x ($1)]"), Some(("[from x ($1)]", "")));
        assert_eq!(
            split("[from x ($1)]\r\nbody"),
            Some(("[from x ($1)]", "body"))
        );
        assert_eq!(split("from x\nbody"), None);
        assert_eq!(split("[from an unclosed line\nbody]"), None);
    }

    #[test]
    fn a_claude_model_reads_as_people_say_it() {
        assert_eq!(model_name("claude-opus-5-5"), "Opus 5.5");
        assert_eq!(model_name("claude-sonnet-4-5-20250929"), "Sonnet 4.5");
        assert_eq!(model_name("claude-3-5-haiku-20241022"), "Haiku 3.5");
        assert_eq!(model_name("claude-fable-5"), "Fable 5");
        assert_eq!(model_name("gpt-5.5"), "gpt-5.5");
        let transcript = concat!(
            r#"{"type":"assistant","message":{"model":"claude-sonnet-4-5"}}"#,
            "\n",
            r#"{"type":"assistant","message":{"model":"claude-opus-5-5","content":"x"}}"#,
            "\n",
            r#"{"type":"assistant","message":{"model":"<synthetic>"}}"#,
            "\n",
            r#"{"type":"user","message":{"content":[{"input":{"model":"gpt-9"}}]}}"#,
            "\n",
            r#"{"type":"assistant","message":{"content":[{"input":{"model":"gpt-9"}}]}}"#,
            "\n",
        );
        assert_eq!(last_model(transcript).as_deref(), Some("claude-opus-5-5"));
    }

    #[test]
    fn a_pane_program_names_its_harness() {
        assert_eq!(harness("claude"), Some("claude-code"));
        assert_eq!(harness("/usr/bin/codex"), Some("openai-codex"));
        assert_eq!(harness("grok"), Some("grok-build"));
        assert_eq!(harness("bash"), None);
        assert_eq!(harness("ahjo"), None);
    }

    #[test]
    fn claudes_model_comes_from_its_session_transcript() {
        let dir = std::env::temp_dir().join(format!("ahjo-from-{}", std::process::id()));
        let project = dir.join("projects/-srv");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            project.join("abc-1.jsonl"),
            "{\"type\":\"assistant\",\"message\":{\"model\":\"claude-opus-5-5\"}}\n",
        )
        .unwrap();
        let config = dir.display().to_string();
        let var = |name: &str| match name {
            "CLAUDE_CODE_SESSION_ID" => Some("abc-1".to_owned()),
            "CLAUDE_CONFIG_DIR" => Some(config.clone()),
            _ => None,
        };
        assert_eq!(claude_model(&var).as_deref(), Some("Opus 5.5"));
        let elsewhere = |name: &str| match name {
            "CLAUDE_CODE_SESSION_ID" => Some("../abc-1".to_owned()),
            _ => var(name),
        };
        assert_eq!(claude_model(&elsewhere), None, "an id is no path");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
