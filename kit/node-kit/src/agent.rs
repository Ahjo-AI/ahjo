//! One question to the user's own coding agent, answered as JSON of a given
//! shape. What it reads may be written by somebody else, so it is given
//! nothing of the user's: no files, no shell, none of their settings,
//! connectors or other MCP servers. All it can use are the tools of the one
//! MCP server it is given, if any, and that server decides what those do.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::process::Command;

use crate::program::{self, Ran};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Claude,
    Codex,
}

impl Kind {
    /// The program's name.
    pub fn program(self) -> &'static str {
        match self {
            Kind::Claude => "claude",
            Kind::Codex => "codex",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Agent {
    pub kind: Kind,
    /// The agent's own choice when left out.
    pub model: Option<String>,
    pub effort: Option<String>,
    /// How long it may take.
    pub within: Duration,
}

/// The one MCP server it may use, over HTTP, and all of whose tools it may.
#[derive(Clone, Debug)]
pub struct Tools {
    /// Lowercase letters, as it names the tools with it.
    pub name: &'static str,
    pub url: String,
}

/// Why an agent gave no answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failed {
    /// For whoever asked. It may have the agent's own words.
    pub why: String,
    /// For the server's log: nothing that was asked, read or answered.
    pub logged: String,
    /// It met a limit of the user's plan, or one it did not name, so another
    /// agent may do.
    pub at_limit: bool,
}

impl Failed {
    /// One whose reason has nothing of the question in it.
    fn plain(why: String) -> Failed {
        Failed {
            logged: why.clone(),
            why,
            at_limit: false,
        }
    }
}

/// What Codex could use beside the tools it is given. Its defaults, and not
/// the user's settings, count in such a run, so each is turned off by name.
/// `apps` are the connectors of the user's ChatGPT account, which reach past
/// its sandbox.
const CODEX_OFF: &[&str] = &[
    "apps",
    "browser_use",
    "browser_use_external",
    "browser_use_full_cdp_access",
    "computer_use",
    "goals",
    "hooks",
    "image_generation",
    "in_app_browser",
    "multi_agent",
    "plugin_sharing",
    "plugins",
    "remote_plugin",
    "shell_tool",
    "sleep_tool",
    "tool_suggest",
    "unified_exec",
    "view_image",
];

/// What Claude Code reads beside its tools: a file that the prompt names
/// with an `@`, CLAUDE.md files, and what it remembers.
const CLAUDE_OFF: &[&str] = &[
    "CLAUDE_CODE_DISABLE_ATTACHMENTS",
    "CLAUDE_CODE_DISABLE_FILE_MENTIONS",
    "CLAUDE_CODE_DISABLE_AUTO_MEMORY",
    "CLAUDE_CODE_DISABLE_CLAUDE_MDS",
];

/// All that Codex is lent of the user's own Codex folder: the login, and what
/// its programs lock while one of them renews it. With that folder itself it
/// would also be given the user's AGENTS.md, which no setting turns off.
const CODEX_LENT: &[&str] = &["auth.json", "auth.json.lock", "auth.lock"];

/// What names the user's home folder, on Unix and on Windows.
const HOMES: &[&str] = &["HOME", "USERPROFILE"];

/// What Codex writes its answer to, in its folder.
const ANSWER: &str = "answer.json";

impl Agent {
    /// What it answers to `prompt`, in the shape of `schema`, or why it did
    /// not.
    pub async fn ask<T: DeserializeOwned>(
        &self,
        prompt: &str,
        schema: &Value,
        tools: Option<&Tools>,
    ) -> Result<T, Failed> {
        let folder = tempfile::Builder::new()
            .prefix("ahjo-agent-")
            .tempdir()
            .map_err(|error| Failed::plain(format!("no folder for the agent: {error}")))?;
        let folder = folder.path();
        let name = self.kind.program();
        let mut command = match self.kind {
            Kind::Claude => self.claude(schema, tools),
            Kind::Codex => self.codex(schema, tools, folder).map_err(Failed::plain)?,
        };
        command.current_dir(folder);
        let Ran {
            status,
            said,
            complained,
        } = (program::run(command, name, prompt.as_bytes(), self.within).await)
            .map_err(Failed::plain)?;
        let log = Log::read(&said, tools);
        // Claude Code tells its model whose account it is and has no setting
        // against it. Where the agent read the address too, it may say it.
        let email = (self.kind == Kind::Claude).then(account_email).flatten();
        // An address that it sent to a tool may only have come back.
        let is_read = |email: &String| has(&log.read, email) && !has(&log.sent, email);
        let email = email.filter(|email| !has(prompt, email) && !is_read(email));
        let withheld = |text: &str| match &email {
            Some(email) => withhold(text, email),
            None => text.to_owned(),
        };
        if let Some(other) = log.other {
            return Err(Failed {
                why: format!(
                    "{name} used {other}, which it was not given, so its answer is not used"
                ),
                logged: format!("{name} used a tool that it was not given"),
                at_limit: false,
            });
        }
        if let Some(limit) = log.limit.filter(|_| !status.success()) {
            let limit = match limit {
                Limit::UsedUp => format!("the limit of {name} is used up"),
                Limit::Met => format!("{name} met a limit"),
            };
            let own = withheld(&log.reason.unwrap_or_default());
            let own: String = own.chars().take(300).collect();
            return Err(Failed {
                why: format!("{limit}: {own}"),
                logged: limit,
                at_limit: true,
            });
        }
        let answer = match self.kind {
            Kind::Claude => log.answer,
            Kind::Codex => std::fs::read(folder.join(ANSWER))
                .ok()
                .and_then(|text| serde_json::from_slice(&text).ok()),
        };
        if let Some(tools) = tools.filter(|_| status.success() && !log.used) {
            return Err(Failed::plain(format!(
                "{name} read nothing with the tools of {}, so its answer is not used",
                tools.name
            )));
        }
        answer
            .filter(|_| status.success())
            .and_then(|mut answer| {
                each_text(&mut answer, &|text| *text = withheld(text));
                serde_json::from_value(answer).ok()
            })
            .ok_or_else(|| {
                let said = match log.reason {
                    Some(reason) => [complained, reason.into_bytes()].concat(),
                    None => [complained, said].concat(),
                };
                let said = String::from_utf8_lossy(&said);
                let lines: Vec<&str> = said.trim().lines().collect();
                let last = lines[lines.len().saturating_sub(3)..].join(" | ");
                let last: String = withheld(&last).chars().take(600).collect();
                let failed = format!("{name} gave no answer ({status})");
                Failed {
                    why: format!("{failed}: {last}"),
                    logged: failed,
                    at_limit: false,
                }
            })
    }

    fn claude(&self, schema: &Value, tools: Option<&Tools>) -> Command {
        let mut command = Command::new(found(self.kind.program()));
        command.args(["-p", "--output-format", "stream-json", "--verbose"]);
        command.args(["--tools", ""]);
        command.args(["--setting-sources", "", "--strict-mcp-config"]);
        command.args(["--no-session-persistence", "--disable-slash-commands"]);
        command.args(["--permission-mode", "dontAsk"]);
        command.args(["--json-schema", &schema.to_string()]);
        if let Some(Tools { name, url }) = tools {
            let servers = json!({"mcpServers": {*name: {"type": "http", "url": url}}});
            command.args(["--mcp-config", &servers.to_string()]);
            command.args(["--allowedTools", &format!("mcp__{name}")]);
        }
        if let Some(model) = &self.model {
            command.args(["--model", model]);
        }
        if let Some(effort) = &self.effort {
            command.args(["--effort", effort]);
        }
        for name in CLAUDE_OFF {
            command.env(name, "1");
        }
        command
    }

    fn codex(
        &self,
        schema: &Value,
        tools: Option<&Tools>,
        folder: &Path,
    ) -> Result<Command, String> {
        let file = folder.join("schema.json");
        std::fs::write(&file, schema.to_string())
            .map_err(|error| format!("{}: {error}", file.display()))?;
        let mut command = Command::new(found(self.kind.program()));
        if let Some(own) = codex_home() {
            command.env("CODEX_HOME", lend(&own, folder)?);
        }
        // It looks for skills in the home folder too, and a prompt that has
        // `$name` would be given that one whole.
        for home in HOMES {
            command.env(home, folder);
        }
        command.args(["exec", "--ephemeral", "--ignore-user-config"]);
        command.args(["--ignore-rules", "--skip-git-repo-check", "--json"]);
        let mut set: Vec<(String, Value)> = (CODEX_OFF.iter())
            .map(|feature| (format!("features.{feature}"), json!(false)))
            .collect();
        set.push(("skills.include_instructions".into(), json!(false)));
        set.push(("approval_policy".into(), json!("never")));
        set.push(("web_search".into(), json!("disabled")));
        // Should one of its own tools be left, it finds nothing to read and
        // nowhere to write. `--sandbox` would put this out of force.
        set.push(("default_permissions".into(), json!("closed")));
        set.push(("permissions.closed.network.enabled".into(), json!(false)));
        if let Some(Tools { name, url }) = tools {
            set.push((format!("mcp_servers.{name}.url"), json!(url)));
        }
        if let Some(effort) = &self.effort {
            set.push(("model_reasoning_effort".into(), json!(effort)));
        }
        for (key, value) in set {
            command.args(["-c", &format!("{key}={value}")]);
        }
        command.args([
            "-c",
            "permissions.closed.filesystem={\":minimal\"=\"read\"}",
        ]);
        if let Some(model) = &self.model {
            command.args(["--model", model]);
        }
        command.arg("--output-schema").arg(&file);
        command.args(["--output-last-message", ANSWER, "-"]);
        Ok(command)
    }
}

/// A limit that ended a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Limit {
    /// That of the user's plan, by the program's own word.
    UsedUp,
    /// One it did not name: that of the plan, or of requests in a short time.
    Met,
}

/// What an agent's own log of a run, a JSON event a line, says of it.
#[derive(Default)]
struct Log {
    /// Claude's answer; Codex writes its own to a file.
    answer: Option<Value>,
    /// What it ended with in words, such as why it could not answer.
    reason: Option<String>,
    /// The limit it ended at.
    limit: Option<Limit>,
    /// It used one of the tools it was given.
    used: bool,
    /// A tool it used and was not given: a release may bring one that
    /// nothing here turns off.
    other: Option<String>,
    /// What its tools gave Claude to read, as the log has it.
    read: String,
    /// What Claude gave its tools.
    sent: String,
}

impl Log {
    fn read(log: &[u8], tools: Option<&Tools>) -> Log {
        let mut read = Log::default();
        for line in String::from_utf8_lossy(log).lines() {
            let Ok(mut event) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if let Some(answer) = event.get_mut("structured_output") {
                read.answer = Some(answer.take());
            }
            match event["type"].as_str() {
                Some("result") => {
                    let words = event["result"].as_str().filter(|words| !words.is_empty());
                    read.reason = words.map(str::to_owned);
                    // Releases before `api_error` have the status alone.
                    let limit = match event["api_error"].as_str() {
                        Some("usage_limit_reached") => Some(Limit::UsedUp),
                        None if event["api_error_status"] == 429 => Some(Limit::Met),
                        _ => None,
                    };
                    read.limit = limit.filter(|_| event["is_error"] == true);
                }
                Some("turn.failed") => {
                    let words = event["error"]["message"].as_str();
                    // Codex tells it in words alone.
                    read.limit = words
                        .filter(|words| words.contains("hit your usage limit"))
                        .map(|_| Limit::UsedUp);
                    read.reason = words.map(str::to_owned);
                }
                Some("user") => read.read.push_str(line),
                Some("assistant") => read.sent.push_str(&calls_in(&event)),
                _ => {}
            }
            let parts = event["message"]["content"].as_array();
            let calls = parts.into_iter().flatten().chain([&event["item"]]);
            for (server, tool) in calls.filter_map(call) {
                match tools.is_some_and(|tools| tools.name == server) {
                    true => read.used = true,
                    false => read.other = read.other.or(Some(tool)),
                }
            }
        }
        read
    }
}

/// What Claude gave its tools in `event`.
fn calls_in(event: &Value) -> String {
    let parts = event["message"]["content"].as_array();
    let calls = (parts.into_iter().flatten()).filter(|part| part["type"] == "tool_use");
    calls.map(|call| call["input"].to_string()).collect()
}

/// The MCP server of a tool call in either agent's log, empty for a tool of
/// the agent's own, and what the call is named in a refusal. None for what
/// is known to be no call, and for what only gives the answer or runs other
/// calls. A kind that is not known here counts as a tool of its own.
fn call(part: &Value) -> Option<(String, String)> {
    let text = |name: &str| part[name].as_str().unwrap_or_default().to_owned();
    match text("type").as_str() {
        "tool_use" => {
            let name = text("name");
            let server = (name.strip_prefix("mcp__"))
                .and_then(|rest| Some(rest.split_once("__")?.0.to_owned()));
            (name != "StructuredOutput").then(|| (server.unwrap_or_default(), name))
        }
        "mcp_tool_call" => {
            let server = text("server");
            let named = format!("{} of {server}", text("tool"));
            Some((server, named))
        }
        // Codex runs its MCP calls inside one of these, and logs them too.
        "tool_call" if part["tool"] == "exec" => None,
        // No part at all, then Claude's, then Codex's.
        "" | "text" | "thinking" | "redacted_thinking" | "tool_result" => None,
        "agent_message" | "reasoning" | "todo_list" | "error" => None,
        kind => Some((String::new(), kind.replace('_', " "))),
    }
}

/// The email address of the account Claude Code is signed in with.
fn account_email() -> Option<String> {
    let folder = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(home)?;
    let text = std::fs::read(folder.join(".claude.json")).ok()?;
    let all: Value = serde_json::from_slice(&text).ok()?;
    let email = all["oauthAccount"]["emailAddress"].as_str()?;
    Some(email.to_owned()).filter(|email| !email.is_empty())
}

/// The user's home folder.
fn home() -> Option<PathBuf> {
    HOMES.iter().find_map(std::env::var_os).map(PathBuf::from)
}

/// The user's own Codex folder.
fn codex_home() -> Option<PathBuf> {
    let named = std::env::var_os("CODEX_HOME").filter(|named| !named.is_empty());
    let own = || Some(home()?.join(".codex"));
    named.map(PathBuf::from).or_else(own)
}

/// A Codex folder in `folder` with nothing but the login of `own`. Links, so
/// that a login which is renewed meanwhile is renewed for the user too.
fn lend(own: &Path, folder: &Path) -> Result<PathBuf, String> {
    let home = folder.join("codex");
    let link = |name: &&str| {
        let (from, to) = (own.join(name), home.join(name));
        #[cfg(unix)]
        return std::os::unix::fs::symlink(from, to);
        #[cfg(windows)]
        return std::os::windows::fs::symlink_file(from, to);
    };
    (std::fs::create_dir(&home).and_then(|()| CODEX_LENT.iter().try_for_each(link)))
        .map_err(|error| format!("Codex cannot be lent its login: {error}"))?;
    Ok(home)
}

fn has(text: &str, email: &str) -> bool {
    text.to_ascii_lowercase()
        .contains(&email.to_ascii_lowercase())
}

/// `text` without the address `email`.
fn withhold(text: &str, email: &str) -> String {
    let (mut text, email) = (text.to_owned(), email.to_ascii_lowercase());
    // Lower case of the same length, so that places in it are the text's.
    while let Some(at) = text.to_ascii_lowercase().find(&email) {
        text.replace_range(at..at + email.len(), "[account address withheld]");
    }
    text
}

fn each_text(value: &mut Value, does: &impl Fn(&mut String)) {
    match value {
        Value::String(text) => does(text),
        Value::Array(all) => all.iter_mut().for_each(|one| each_text(one, does)),
        Value::Object(all) => all.values_mut().for_each(|one| each_text(one, does)),
        _ => {}
    }
}

/// Whether the agent's program is on this machine.
pub fn is_here(kind: Kind) -> bool {
    found(kind.program()).is_absolute()
}

/// The program `name`: on PATH, or where its own installer puts it, as a
/// service's PATH may lack that folder.
fn found(name: &str) -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let own = std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/bin"));
    let files = std::env::split_paths(&path).chain(own).map(|dir| {
        dir.join(name)
            .with_extension(std::env::consts::EXE_EXTENSION)
    });
    (files.into_iter())
        .find(|file| file.is_absolute() && file.is_file())
        .unwrap_or_else(|| name.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(kind: Kind) -> Agent {
        Agent {
            kind,
            model: Some("small".into()),
            effort: None,
            within: Duration::from_secs(1),
        }
    }

    fn brain() -> Tools {
        Tools {
            name: "brain",
            url: "http://127.0.0.1:1/mcp/read".into(),
        }
    }

    fn words(command: &Command) -> Vec<String> {
        (command.as_std().get_args())
            .map(|word| word.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn claude_is_given_the_one_server_and_nothing_else() {
        let command = agent(Kind::Claude).claude(&json!({}), Some(&brain()));
        let words = words(&command);
        let after = |flag: &str| {
            let at = words.iter().position(|word| word == flag).unwrap();
            words[at + 1].as_str()
        };
        assert_eq!((after("--tools"), after("--setting-sources")), ("", ""));
        assert_eq!(after("--allowedTools"), "mcp__brain");
        assert!(after("--mcp-config").contains("/mcp/read"));
        assert!(words.iter().any(|word| word == "--strict-mcp-config"));
        // A question may name a file with an @.
        for name in CLAUDE_OFF {
            let set = (command.as_std().get_envs()).any(|(key, value)| {
                key.to_str() == Some(name) && value.is_some_and(|value| value == "1")
            });
            assert!(set, "{name}");
        }
    }

    #[test]
    fn codex_has_every_way_out_closed() {
        let folder = tempfile::tempdir().unwrap();
        let command = agent(Kind::Codex).codex(&json!({}), Some(&brain()), folder.path());
        let command = command.unwrap();
        for home in HOMES {
            let is_own = (command.as_std().get_envs())
                .any(|(name, value)| name == *home && value == Some(folder.path().as_os_str()));
            assert!(is_own, "{home}");
        }
        let words = words(&command).join(" ");
        for part in [
            "--ignore-user-config",
            "features.apps=false",
            "features.shell_tool=false",
            "features.unified_exec=false",
            "web_search=\"disabled\"",
            "default_permissions=\"closed\"",
            "permissions.closed.filesystem={\":minimal\"=\"read\"}",
            "mcp_servers.brain.url=\"http://127.0.0.1:1/mcp/read\"",
        ] {
            assert!(words.contains(part), "{part}: {words}");
        }
        for feature in CODEX_OFF {
            let off = format!("features.{feature}=false");
            assert!(words.contains(&off), "{off}");
        }
        // It would put the closed profile out of force.
        assert!(!words.contains("--sandbox"), "{words}");
    }

    #[test]
    fn codex_is_lent_the_login_and_nothing_else_of_the_users() {
        let dir = tempfile::tempdir().unwrap();
        let own = dir.path().join("own");
        std::fs::create_dir(&own).unwrap();
        for name in ["auth.json", "AGENTS.md", "config.toml"] {
            std::fs::write(own.join(name), name).unwrap();
        }
        let home = lend(&own, dir.path()).unwrap();
        assert_eq!(
            std::fs::read_to_string(home.join("auth.json")).unwrap(),
            "auth.json"
        );
        assert!(!home.join("AGENTS.md").exists() && !home.join("config.toml").exists());
        // What it writes there is the user's, also what was not there yet.
        std::fs::write(home.join("auth.json"), "renewed").unwrap();
        std::fs::write(home.join("auth.lock"), "").unwrap();
        assert_eq!(
            std::fs::read_to_string(own.join("auth.json")).unwrap(),
            "renewed"
        );
        assert!(own.join("auth.lock").exists());
    }

    #[test]
    fn what_claude_gave_a_tool_is_told_from_what_it_read() {
        let call =
            json!({"type": "tool_use", "name": "mcp__brain__show", "input": {"page": "a@b.c"}});
        let said = json!({"type": "assistant", "message": {"content": [call, {"type": "text", "text": "d@e.f"}]}});
        let back = json!({"type": "user", "message": {"content": [{"type": "tool_result", "content": "g@h.i"}]}});
        let log = Log::read(format!("{said}\n{back}").as_bytes(), Some(&brain()));
        assert!(has(&log.sent, "A@b.c") && !has(&log.sent, "d@e.f"));
        assert!(has(&log.read, "g@h.i") && !has(&log.read, "a@b.c"));
    }

    /// The events are those of Claude Code 2.1.358 and Codex 0.179.0, asked
    /// of a server that refused them so.
    #[test]
    fn a_limit_that_is_used_up_is_told_from_other_failures() {
        let limit = |event: Value| Log::read(event.to_string().as_bytes(), None).limit;
        let claude = |status: u16, more: Value| {
            let mut event = json!({"type": "result", "subtype": "success", "is_error": true,
                "api_error_status": status, "result": "You've hit your limit"});
            for (key, value) in more.as_object().unwrap() {
                event[key] = value.clone();
            }
            event
        };
        let named = |name: &str| json!({"api_error": name});
        let used_up = claude(429, named("usage_limit_reached"));
        assert_eq!(limit(used_up), Some(Limit::UsedUp));
        assert_eq!(limit(claude(429, json!({}))), Some(Limit::Met));
        assert_eq!(limit(claude(429, named("something_else"))), None);
        assert_eq!(limit(claude(401, json!({}))), None);
        assert_eq!(limit(claude(429, json!({"is_error": false}))), None);
        let codex = |message: &str| json!({"type": "turn.failed", "error": {"message": message}});
        let used_up = codex("You\u{2019}ve hit your usage limit. Try again at 4:45 PM.");
        assert_eq!(limit(used_up), Some(Limit::UsedUp));
        assert_eq!(limit(codex("stream disconnected")), None);
        // What an agent says is no word of its program.
        let said = json!({"type": "agent_message", "text": "You have hit your usage limit"});
        let said = json!({"type": "item.completed", "item": said});
        assert_eq!(limit(said), None);
    }

    #[test]
    fn an_answer_made_with_a_tool_that_was_not_given_is_known() {
        let brain = brain();
        let codex = |server: &str| {
            let item = json!({"type": "mcp_tool_call", "server": server, "tool": "show"});
            json!({"type": "item.completed", "item": item})
        };
        let claude = |name: &str| {
            let call = json!({"type": "tool_use", "name": name});
            json!({"type": "assistant", "message": {"content": [call]}})
        };
        let read = |event: Value, tools| {
            let log = Log::read(format!("noise\n{event}\n").as_bytes(), tools);
            (log.used, log.other)
        };
        let some = |name: &str| (false, Some(name.to_owned()));
        for given in [codex("brain"), claude("mcp__brain__show")] {
            assert_eq!(read(given.clone(), Some(&brain)), (true, None));
            assert!(read(given, None).1.is_some());
        }
        assert_eq!(
            read(codex("codex_apps"), Some(&brain)),
            some("show of codex_apps")
        );
        assert_eq!(read(claude("Read"), Some(&brain)), some("Read"));
        assert_eq!(
            read(claude("StructuredOutput"), Some(&brain)),
            (false, None)
        );
        // Also of a kind that a later release brings.
        for (kind, name) in [
            ("command_execution", "command execution"),
            ("new_tool", "new tool"),
        ] {
            let ran = json!({"item": {"type": kind}});
            assert_eq!(read(ran, Some(&brain)), some(name));
            let ran = json!({"message": {"content": [{"type": kind}]}});
            assert_eq!(read(ran, Some(&brain)), some(name));
        }
        // What both log beside their calls.
        for item in [
            json!({"type": "agent_message", "text": "a"}),
            json!({"type": "tool_call", "tool": "exec"}),
        ] {
            assert_eq!(read(json!({"item": item}), Some(&brain)), (false, None));
        }
        let thought = json!({"message": {"content": [{"type": "thinking"}, {"type": "text"}]}});
        assert_eq!(read(thought, Some(&brain)), (false, None));
        let refused = json!({"type": "result", "result": "Not logged in"}).to_string();
        let log = Log::read(refused.as_bytes(), None);
        assert_eq!(log.reason.as_deref(), Some("Not logged in"));
        assert_eq!(log.limit, None);
        let last = json!({"type": "result", "structured_output": {"a": 1}}).to_string();
        assert_eq!(
            Log::read(last.as_bytes(), None).answer,
            Some(json!({"a": 1}))
        );
    }
}
