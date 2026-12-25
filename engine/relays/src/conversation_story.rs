//! A harness's conversation told as a story: what the agent said, and under
//! each thing it said, the actions it took before it said more, each summed
//! up as a tool and what it acted on, with the file it read or changed and
//! the change it made. Claude Code's and Codex's own files are read; the
//! harness's own reasoning, and what a tool answered, are left in the raw
//! files. A line in a shape not known here is counted, not dropped quietly.

use ahjo_relay_model::{Action, Said, Speaker};
use serde_json::Value;
use std::collections::HashMap;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// The longest one thing said carries; the rest is in the raw files.
const TEXT_MAX: usize = 16 << 10;
/// The longest target an action carries.
const TARGET_MAX: usize = 240;
/// The longest change an action carries.
const DIFF_MAX: usize = 8 << 10;
/// The most one story carries, in bytes of text, before it is cut.
const STORY_MAX: usize = 1 << 20;

/// When the story starts and ends: only rows at or after `from` and before
/// `until` count.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Window {
    pub from: Option<OffsetDateTime>,
    pub until: Option<OffsetDateTime>,
}

impl Window {
    /// A row without a time belongs with the one before it.
    fn holds(&self, at: Option<OffsetDateTime>) -> bool {
        let Some(at) = at else {
            return true;
        };
        self.from.is_none_or(|from| at >= from) && self.until.is_none_or(|until| at < until)
    }
}

pub(crate) fn parse(at: &str) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(at, &Rfc3339).ok()
}

fn unix_ms(at: OffsetDateTime) -> u64 {
    u64::try_from(at.unix_timestamp_nanos() / 1_000_000).unwrap_or(0)
}

/// The text under `key` of a JSON object, or nothing.
fn text_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

/// What one tool use amounts to, before it joins the story.
#[derive(Default)]
struct Did {
    tool: String,
    target: String,
    path: String,
    diff: String,
}

impl Did {
    fn of(tool: &str, target: &str) -> Self {
        Did {
            tool: tool.to_owned(),
            target: target.to_owned(),
            ..Did::default()
        }
    }
}

/// The story so far.
#[derive(Default)]
pub(crate) struct Story {
    pub said: Vec<Said>,
    pub truncated: bool,
    /// Lines in a shape not known here, left out.
    pub skipped: u32,
    bytes: usize,
    /// The folder paths are told from, when one is under it.
    cwd: String,
    /// The node's home folder, told as `~`.
    home: Option<String>,
    /// The last row's time, for a row without one.
    last_ms: u64,
    /// Open actions by their call id: where they are, when they began and
    /// whether they ask for room.
    open: HashMap<String, (usize, usize, u64, bool)>,
    /// Whether the last action asks for room.
    last_asks: bool,
}

impl Story {
    /// A story that tells paths under `home` from `~`.
    pub(crate) fn told_from(home: Option<String>) -> Self {
        Story {
            home,
            ..Story::default()
        }
    }

    /// Whether `more` bytes still fit. Once one thing does not, the story
    /// stops there: nothing later is added, so nothing in it is a hole.
    fn room(&mut self, more: usize) -> bool {
        if self.truncated || self.bytes + more > STORY_MAX {
            self.truncated = true;
            return false;
        }
        self.bytes += more;
        true
    }

    /// The time of a row that holds `at`, or of the one before it.
    fn at_ms(&mut self, at: Option<OffsetDateTime>) -> u64 {
        if let Some(at) = at {
            self.last_ms = unix_ms(at);
        }
        self.last_ms
    }

    fn say(&mut self, at_ms: u64, by: Speaker, text: &str) {
        let text = cap(text.trim(), TEXT_MAX);
        if text.is_empty() || !self.room(text.len()) {
            return;
        }
        // The agent's words in a row, with nothing done between, are one.
        if let Some(last) = self.said.last_mut()
            && last.by == by
            && last.actions.is_empty()
            && !last.text.is_empty()
        {
            last.text.push_str("\n\n");
            last.text.push_str(&text);
            return;
        }
        self.said.push(Said {
            at_ms,
            by,
            text,
            actions: vec![],
        });
    }

    /// The agent took an action; `call` names it for its result.
    fn act(&mut self, at_ms: u64, call: &str, did: Did) {
        // Of the whole command: what is told of it is one line, cut.
        let asks = asks_for_room(&did.target);
        let target = self.told(&did.target);
        let diff = cap(&did.diff, DIFF_MAX);
        if !self.room(did.tool.len() + target.len() + did.path.len() + diff.len()) {
            return;
        }
        if self
            .said
            .last()
            .is_none_or(|last| last.by != Speaker::Agent)
        {
            self.said.push(Said {
                at_ms,
                by: Speaker::Agent,
                text: String::new(),
                actions: vec![],
            });
        }
        let i = self.said.len() - 1;
        let actions = &mut self.said[i].actions;
        // The same action again, straight after: counted, not repeated.
        let j = match actions.last_mut() {
            Some(last)
                if last.tool == did.tool
                    && last.target == target
                    && last.diff.is_empty()
                    && diff.is_empty() =>
            {
                last.times += 1;
                actions.len() - 1
            }
            _ => {
                actions.push(Action {
                    at_ms,
                    tool: did.tool,
                    target,
                    path: did.path,
                    diff,
                    took_ms: 0,
                    queued_ms: 0,
                    failed: false,
                    times: 1,
                });
                actions.len() - 1
            }
        };
        self.last_asks = asks;
        if !call.is_empty() {
            self.open.insert(call.to_owned(), (i, j, at_ms, asks));
        }
    }

    /// An action's result came: how long it took, whether it failed, and
    /// what it printed.
    fn ended(&mut self, call: &str, at_ms: u64, failed: bool, output: &str) {
        let Some((i, j, began, asks)) = self.open.remove(call) else {
            return;
        };
        let output = (output, asks);
        self.finish(i, j, at_ms.saturating_sub(began), failed, output);
    }

    /// `output` is with whether its command asks for room: one that prints
    /// an old log of a wait did not wait.
    fn finish(
        &mut self,
        i: usize,
        j: usize,
        took_ms: u64,
        failed: bool,
        (output, asks): (&str, bool),
    ) {
        if let Some(action) = self.said.get_mut(i).and_then(|s| s.actions.get_mut(j)) {
            action.took_ms += took_ms;
            if asks {
                // Jobs that waited side by side add up to more than it took.
                action.queued_ms += queue_ms(output).min(took_ms);
            }
            action.failed |= failed;
        }
    }

    /// The last action taken, to finish when its result is in the row
    /// that tells it.
    fn finish_last(&mut self, took_ms: u64, failed: bool, output: &str) {
        if let Some(i) = self.said.len().checked_sub(1)
            && let Some(j) = self.said[i].actions.len().checked_sub(1)
        {
            self.finish(i, j, took_ms, failed, (output, self.last_asks));
        }
    }

    /// A path in full: from the conversation's folder when it is relative.
    fn full_path(&self, path: &str) -> String {
        let path = path.strip_prefix("file://").unwrap_or(path);
        if path.is_empty() || path.starts_with('/') || self.cwd.is_empty() {
            path.to_owned()
        } else {
            format!("{}/{path}", self.cwd.trim_end_matches('/'))
        }
    }

    /// A path as the user reads it: inside the conversation's folder, from
    /// there; one line; not too long.
    fn told(&self, target: &str) -> String {
        let target = target.strip_prefix("file://").unwrap_or(target);
        let target = if self.cwd.is_empty() {
            target
        } else {
            target
                .strip_prefix(self.cwd.as_str())
                .and_then(|rest| rest.strip_prefix('/'))
                .filter(|rest| !rest.is_empty())
                .unwrap_or(target)
        };
        let line = target.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
        // The home folder, as a shell writes it.
        let line = match &self.home {
            Some(home) if home.len() > 1 => line.replace(home.as_str(), "~"),
            _ => line.to_owned(),
        };
        let mut told = cap(line.trim(), TARGET_MAX);
        if target.trim().lines().count() > 1 && !told.ends_with('…') {
            told.push_str(" …");
        }
        told
    }
}

/// Whether a command runs something through what gives out room: heavy,
/// Ahjo Host or the graphics card's wrapper.
fn asks_for_room(command: &str) -> bool {
    let mut before = "";
    command
        .split(|c: char| c.is_whitespace() || "\"'`();&|".contains(c))
        .filter(|word| !word.is_empty())
        .any(|word| {
            let name = word.rsplit('/').next().unwrap_or(word);
            let asks =
                name == "run_gpu_job.sh" || (name == "run" && matches!(before, "heavy" | "host"));
            before = name;
            asks
        })
}

/// How long heavy or Ahjo Host held a command before it began, from the line
/// each prints for a job that waited (`[heavy] admitted after 240s: <note>`,
/// `ahjo host: it waited 240 s for room`); 0 when there is none. Several
/// (nested or repeated jobs) add up.
fn queue_ms(output: &str) -> u64 {
    let told = |before: &str, after: &str| -> u64 {
        output
            .match_indices(before)
            .filter_map(|(at, _)| {
                let rest = &output[at + before.len()..];
                let digits = rest.find(|c: char| !c.is_ascii_digit())?;
                (rest[digits..].starts_with(after))
                    .then(|| rest[..digits].parse::<u64>().ok())
                    .flatten()
            })
            .sum()
    };
    (told("[heavy] admitted after ", "s") + told("ahjo host: it waited ", " s for room")) * 1000
}

/// Cuts at a character boundary, marking the cut.
fn cap(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let end = text.floor_char_boundary(max);
    format!("{}…", &text[..end])
}

/// Each line of `text` marked with `mark`: a file's lines removed or added.
fn marked(mark: char, text: &str) -> String {
    text.lines()
        .map(|line| format!("{mark}{line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// One replacement as diff lines: what went, then what came.
fn replaced(old: &str, new: &str) -> String {
    [marked('-', old), marked('+', new)]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Text blocks of a message's content, or the content itself.
fn words(content: &Value) -> String {
    if let Some(text) = content.as_str() {
        return text.to_owned();
    }
    content
        .as_array()
        .map(|blocks| {
            blocks
                .iter()
                .filter(|b| {
                    matches!(
                        text_of(b, "type"),
                        "text" | "Text" | "input_text" | "output_text"
                    )
                })
                .map(|b| text_of(b, "text"))
                .collect::<Vec<_>>()
                .join("\n\n")
        })
        .unwrap_or_default()
}

/// What a harness puts in the user's place that the user did not type: its
/// own notices and commands, in tags.
fn typed(text: &str) -> bool {
    let text = text.trim_start();
    !text.is_empty() && !text.starts_with('<') && !text.starts_with("# AGENTS.md instructions")
}

/// Claude Code's conversation: rows of `user` and `assistant` messages,
/// a tool's use in the assistant's content and its result in the user's.
/// A helper agent's rows (`isSidechain`) are its own story. Rows of other
/// types are the harness's own bookkeeping.
pub(crate) fn claude(rows: &[Value], window: Window, story: &mut Story) {
    for r in rows {
        let at = parse(text_of(r, "timestamp"));
        if r["isSidechain"] == true || !window.holds(at) {
            continue;
        }
        let at = story.at_ms(at);
        if story.cwd.is_empty() {
            story.cwd = text_of(r, "cwd").to_owned();
        }
        let content = &r["message"]["content"];
        match text_of(r, "type") {
            "assistant" => {
                let Some(blocks) = content.as_array() else {
                    story.skipped += 1;
                    continue;
                };
                for block in blocks {
                    match text_of(block, "type") {
                        "text" => story.say(at, Speaker::Agent, text_of(block, "text")),
                        "tool_use" => {
                            let did = claude_action(text_of(block, "name"), &block["input"], story);
                            story.act(at, text_of(block, "id"), did)
                        }
                        "thinking" | "redacted_thinking" => {}
                        _ => story.skipped += 1,
                    }
                }
            }
            // Rows the harness wrote itself (`isMeta`), and the summary it
            // writes when it compacts the conversation, nobody sent.
            "user" if r["isMeta"] != true && r["isCompactSummary"] != true => {
                if let Some(text) = content.as_str() {
                    if typed(text) {
                        story.say(at, Speaker::User, text);
                    }
                    continue;
                }
                let Some(blocks) = content.as_array() else {
                    story.skipped += 1;
                    continue;
                };
                for block in blocks {
                    match text_of(block, "type") {
                        "tool_result" => story.ended(
                            text_of(block, "tool_use_id"),
                            at,
                            block["is_error"] == true,
                            &words(&block["content"]),
                        ),
                        "text" => {
                            if typed(text_of(block, "text")) {
                                story.say(at, Speaker::User, text_of(block, "text"))
                            }
                        }
                        "image" | "document" => {}
                        _ => story.skipped += 1,
                    }
                }
            }
            _ => {}
        }
    }
}

/// What a Claude Code tool use amounts to, from its input: what it acted
/// on, the file when it is one, and the change when it made one.
fn claude_action(tool: &str, input: &Value, story: &Story) -> Did {
    let first = |keys: &[&str]| {
        keys.iter()
            .map(|k| text_of(input, k))
            .find(|v| !v.is_empty())
            .unwrap_or("")
            .to_owned()
    };
    let file = first(&["file_path", "notebook_path"]);
    let mut did = Did::of(tool, "");
    match tool {
        "Read" | "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => {
            did.target = file.clone();
            did.path = story.full_path(&file);
        }
        "Grep" => {
            let path = text_of(input, "path");
            did.target = if path.is_empty() {
                text_of(input, "pattern").to_owned()
            } else {
                format!("{} in {}", text_of(input, "pattern"), story.told(path))
            };
        }
        "Agent" | "Task" => did.target = first(&["description", "subagent_type", "prompt"]),
        "TodoWrite" => {}
        _ => {
            did.target = first(&[
                "path",
                "command",
                "pattern",
                "url",
                "query",
                "skill",
                "description",
                "prompt",
            ])
        }
    }
    did.diff = match tool {
        "Edit" => replaced(text_of(input, "old_string"), text_of(input, "new_string")),
        "MultiEdit" => input["edits"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|edit| replaced(text_of(edit, "old_string"), text_of(edit, "new_string")))
            .collect::<Vec<_>>()
            .join("\n@@\n"),
        "Write" => marked('+', text_of(input, "content")),
        "NotebookEdit" => marked('+', text_of(input, "new_source")),
        _ => String::new(),
    };
    did
}

/// Codex's conversation. Codex records each item it finished
/// (`item_completed`): the agent's messages, the commands it ran with how
/// long each took and its exit code, the files it changed, the pictures it
/// looked at. An older Codex wrote only the model's own items
/// (`response_item`), which are read when there are no finished items.
pub(crate) fn codex(rows: &[Value], window: Window, story: &mut Story) {
    if story.cwd.is_empty() {
        story.cwd = rows
            .iter()
            .find(|r| text_of(r, "type") == "session_meta")
            .map(|r| text_of(&r["payload"], "cwd").to_owned())
            .unwrap_or_default();
    }
    let items = rows.iter().any(|r| {
        text_of(r, "type") == "event_msg" && text_of(&r["payload"], "type") == "item_completed"
    });
    for r in rows {
        let at = parse(text_of(r, "timestamp"));
        if !window.holds(at) {
            continue;
        }
        let at = story.at_ms(at);
        let p = &r["payload"];
        if items {
            if text_of(r, "type") == "event_msg" && text_of(p, "type") == "item_completed" {
                codex_item(at, &p["item"], story);
            }
        } else if text_of(r, "type") == "response_item" {
            codex_response(at, p, story);
        }
    }
}

fn codex_item(at: u64, item: &Value, story: &mut Story) {
    match text_of(item, "type") {
        "AgentMessage" => story.say(at, Speaker::Agent, &words(&item["content"])),
        "UserMessage" => {
            let text = words(&item["content"]);
            if typed(&text) {
                story.say(at, Speaker::User, &text);
            }
        }
        "CommandExecution" => {
            let took = item["duration"]["secs"].as_u64().unwrap_or(0) * 1000
                + item["duration"]["nanos"].as_u64().unwrap_or(0) / 1_000_000;
            // The row is written when the command ended.
            let did = codex_command(item, story);
            story.act(at.saturating_sub(took), "", did);
            let failed = item["exit_code"].as_i64().is_some_and(|code| code != 0)
                || text_of(item, "status") == "failed";
            story.finish_last(took, failed, text_of(item, "aggregated_output"));
        }
        "FileChange" => {
            let changes: Vec<(String, Value)> = item["changes"]
                .as_object()
                .map(|c| c.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                .unwrap_or_default();
            for (path, change) in changes {
                let (tool, diff) = match text_of(&change, "type") {
                    "add" => ("Write", marked('+', text_of(&change, "content"))),
                    "delete" => ("Delete", marked('-', text_of(&change, "content"))),
                    _ => ("Edit", text_of(&change, "unified_diff").to_owned()),
                };
                let mut did = Did::of(tool, &path);
                did.path = story.full_path(&path);
                did.diff = diff;
                story.act(at, "", did);
            }
        }
        "ImageView" => {
            let mut did = Did::of("View", text_of(item, "path"));
            did.path = story.full_path(text_of(item, "path"));
            story.act(at, "", did);
        }
        "Extension" => {
            let kind = text_of(item, "kind");
            let target = match kind {
                "clock.sleep" => format!("{} s", item["durationMs"].as_u64().unwrap_or(0) / 1000),
                _ => text_of(item, "query").to_owned(),
            };
            let tool = match kind {
                "web.search" => "Web",
                "clock.sleep" => "Sleep",
                other => other,
            };
            story.act(at, "", Did::of(tool, &target));
        }
        "SubAgentActivity" => {
            if text_of(item, "kind") == "started" {
                story.act(at, "", Did::of("Agent", text_of(item, "agent_path")))
            }
        }
        "McpToolCall" => {
            let tool = format!("{}.{}", text_of(item, "server"), text_of(item, "tool"));
            story.act(at, "", Did::of(&tool, text_of(&item["arguments"], "title")));
            story.finish_last(0, text_of(item, "status") == "failed", "");
        }
        "CollabAgentToolCall" => story.act(at, "", Did::of("Agents", text_of(item, "tool"))),
        "Reasoning" => {}
        _ => story.skipped += 1,
    }
}

/// A command Codex ran, as the tool it amounts to: reading, searching or
/// listing files when Codex read it so, else the command line itself.
fn codex_command(item: &Value, story: &Story) -> Did {
    let parsed: Vec<&Value> = item["parsed_cmd"]
        .as_array()
        .into_iter()
        .flatten()
        .collect();
    let all = |kind: &str| !parsed.is_empty() && parsed.iter().all(|p| text_of(p, "type") == kind);
    let joined = |key: &str| {
        parsed
            .iter()
            .map(|p| text_of(p, key))
            .filter(|v| !v.is_empty())
            .collect::<Vec<_>>()
            .join(", ")
    };
    if all("read") {
        let mut did = Did::of("Read", &joined("path"));
        if let [one] = parsed.as_slice() {
            let path = text_of(one, "path");
            let cwd = text_of(item, "cwd");
            let cwd = cwd.strip_prefix("file://").unwrap_or(cwd);
            did.path = if path.starts_with('/') || cwd.is_empty() {
                story.full_path(path)
            } else {
                format!("{}/{path}", cwd.trim_end_matches('/'))
            };
        }
        return did;
    }
    if all("search") {
        return Did::of("Search", &joined("query"));
    }
    if all("list_files") {
        return Did::of("List", &joined("path"));
    }
    let command = item["command"].as_array();
    let line = match command.map(Vec::as_slice) {
        // `bash -lc <line>`: the line is what was run.
        Some([_, flag, line]) if flag.as_str().is_some_and(|f| f.starts_with('-')) => {
            line.as_str().unwrap_or("").to_owned()
        }
        Some(parts) => parts
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" "),
        None => text_of(item, "command").to_owned(),
    };
    Did::of("Bash", &line)
}

fn codex_response(at: u64, p: &Value, story: &mut Story) {
    match text_of(p, "type") {
        "message" => match text_of(p, "role") {
            "assistant" => story.say(at, Speaker::Agent, &words(&p["content"])),
            "user" => {
                let text = words(&p["content"]);
                if typed(&text) {
                    story.say(at, Speaker::User, &text);
                }
            }
            // The harness's own instructions to the model.
            _ => {}
        },
        "function_call" => {
            let args: Value = serde_json::from_str(text_of(p, "arguments")).unwrap_or(Value::Null);
            let target = match &args["command"] {
                Value::Array(parts) => parts
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" "),
                Value::String(line) => line.clone(),
                _ => ["cmd", "path", "query"]
                    .iter()
                    .map(|k| text_of(&args, k))
                    .find(|v| !v.is_empty())
                    .unwrap_or("")
                    .to_owned(),
            };
            story.act(
                at,
                text_of(p, "call_id"),
                Did::of(text_of(p, "name"), &target),
            );
        }
        "custom_tool_call" => story.act(
            at,
            text_of(p, "call_id"),
            Did::of(text_of(p, "name"), text_of(p, "input")),
        ),
        "function_call_output" | "custom_tool_call_output" => {
            story.ended(text_of(p, "call_id"), at, false, text_of(p, "output"))
        }
        "reasoning" | "agent_message" | "additional_tools" | "web_search_call"
        | "local_shell_call" => {}
        _ => story.skipped += 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(text: &str) -> Vec<Value> {
        text.lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }
    fn clock(ms: u64) -> String {
        let at = OffsetDateTime::from_unix_timestamp_nanos(ms as i128 * 1_000_000).unwrap();
        format!("{:02}:{:02}:{:02}", at.hour(), at.minute(), at.second())
    }
    fn lines(story: &Story) -> Vec<String> {
        let mut out = vec![];
        for said in &story.said {
            let by = match said.by {
                Speaker::Agent => "agent",
                Speaker::User => "user",
            };
            out.push(format!("{} {by}: {}", clock(said.at_ms), said.text));
            for a in &said.actions {
                let mut line = format!("  {} {} {}", clock(a.at_ms), a.tool, a.target);
                if a.times > 1 {
                    line += &format!(" ×{}", a.times);
                }
                if a.took_ms > 0 {
                    line += &format!(" {}ms", a.took_ms);
                }
                if a.failed {
                    line += " failed";
                }
                out.push(line);
            }
        }
        out
    }
    fn actions(story: &Story) -> Vec<&Action> {
        story.said.iter().flat_map(|s| &s.actions).collect()
    }

    #[test]
    fn claude_tells_its_words_with_its_actions_under_them() {
        let mut story = Story::default();
        claude(
            &rows(include_str!("../tests/fixtures/conversations/claude.jsonl")),
            Window::default(),
            &mut story,
        );
        assert_eq!(
            lines(&story),
            [
                "10:00:00 user: Read the file /w/brief.md and execute it exactly; it is your whole brief.",
                "10:00:02 agent: I'll read the brief first.",
                "  10:00:02 Read brief.md 1000ms",
                "  10:00:04 Bash cargo test -p x …",
                "10:00:10 agent: The test fails; I'll fix the loop.",
                "  10:00:10 Edit src/x.rs",
                "  10:00:11 Bash cargo test -p x ×2 4000ms failed",
                "  10:00:20 Grep fn main in src",
                "10:00:30 agent: Done. The test passes.",
            ]
        );
        let all = actions(&story);
        // The files it read and changed are there in full, with the change.
        assert_eq!(all[0].path, "/w/brief.md");
        assert_eq!(all[2].path, "/w/src/x.rs");
        assert!(all[2].diff.starts_with('-') && all[2].diff.contains("\n+"));
        assert_eq!((all[1].path.as_str(), all[1].diff.as_str()), ("", ""));
        assert!(!story.truncated);
        assert_eq!(story.skipped, 0);
    }

    #[test]
    fn codex_tells_its_finished_items() {
        let mut story = Story::default();
        codex(
            &rows(include_str!("../tests/fixtures/conversations/codex.jsonl")),
            Window::default(),
            &mut story,
        );
        assert_eq!(
            lines(&story),
            [
                "08:00:01 user: Read the file /w/brief.md and execute it exactly; it is your whole brief.",
                "08:00:03 agent: I’ll read the brief.",
                "  08:00:04 Read brief.md",
                "  08:00:05 Search TODO",
                "  08:00:06 Bash cargo build 14000ms",
                "08:00:30 agent: The build passes. Changing the file next.",
                "  08:00:31 Edit src/lib.rs",
                "  08:00:32 Bash false failed",
                "  08:00:33 View shot.png",
                "08:00:40 agent: Done.",
            ]
        );
        let all = actions(&story);
        assert_eq!(all[0].path, "/w/brief.md");
        assert_eq!(all[3].path, "/w/src/lib.rs");
        assert!(all[3].diff.contains("@@"), "{:?}", all[3].diff);
        assert_eq!(story.skipped, 0);
    }

    #[test]
    fn the_home_folder_is_told_as_a_tilde() {
        let mut story = Story::told_from(Some("/home/u".into()));
        story.act(0, "", Did::of("Bash", "cat /home/u/a /home/u/b"));
        assert_eq!(story.said[0].actions[0].target, "cat ~/a ~/b");
    }

    #[test]
    fn a_window_keeps_one_attempts_part() {
        let mut story = Story::default();
        claude(
            &rows(include_str!("../tests/fixtures/conversations/claude.jsonl")),
            Window {
                from: parse("2026-12-01T10:00:09Z"),
                until: parse("2026-12-01T10:00:25Z"),
            },
            &mut story,
        );
        let said: Vec<&str> = story.said.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(said, ["The test fails; I'll fix the loop."]);
    }

    #[test]
    fn an_older_codex_is_read_from_its_model_items() {
        let mut story = Story::default();
        codex(
            &rows(
                r#"{"timestamp":"2026-12-01T08:00:00Z","type":"session_meta","payload":{"cwd":"/w"}}
{"timestamp":"2026-12-01T08:00:01Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Looking."}]}}
{"timestamp":"2026-12-01T08:00:02Z","type":"response_item","payload":{"type":"function_call","name":"shell","arguments":"{\"command\":[\"bash\",\"-lc\",\"ls\"]}","call_id":"c1"}}
{"timestamp":"2026-12-01T08:00:05Z","type":"response_item","payload":{"type":"function_call_output","call_id":"c1","output":"x"}}"#,
            ),
            Window::default(),
            &mut story,
        );
        assert_eq!(
            lines(&story),
            [
                "08:00:01 agent: Looking.",
                "  08:00:02 shell bash -lc ls 3000ms"
            ]
        );
    }

    #[test]
    fn a_shape_not_known_here_is_counted() {
        let mut story = Story::default();
        claude(
            &rows(
                r#"{"type":"assistant","timestamp":"2026-12-01T10:00:00Z","message":{"content":[{"type":"hologram"},{"type":"text","text":"Hi."}]}}
{"type":"assistant","timestamp":"2026-12-01T10:00:01Z","message":{"content":"flat"}}
{"type":"file-history-snapshot","timestamp":"2026-12-01T10:00:02Z"}"#,
            ),
            Window::default(),
            &mut story,
        );
        assert_eq!(story.skipped, 2);
        assert_eq!(story.said.len(), 1);
        let mut story = Story::default();
        codex(
            &rows(
                r#"{"timestamp":"2026-12-01T08:00:00Z","type":"event_msg","payload":{"type":"item_completed","item":{"type":"Teleport"}}}
{"timestamp":"2026-12-01T08:00:01Z","type":"event_msg","payload":{"type":"item_completed","item":{"type":"Reasoning"}}}"#,
            ),
            Window::default(),
            &mut story,
        );
        assert_eq!(story.skipped, 1);
    }

    #[test]
    fn a_story_too_long_stops_where_it_is_full_and_leaves_no_hole() {
        let mut story = Story::default();
        let long = "a".repeat(TEXT_MAX * 2);
        let mut n = 0;
        while !story.truncated {
            story.say(n, Speaker::Agent, "Short.");
            story.act(n, "", Did::of("Bash", "x"));
            story.say(n, Speaker::Agent, &long);
            story.act(n, "", Did::of("Read", "y"));
            n += 1;
        }
        let kept = story.said.len();
        // A message that no longer fits ends the story; later short ones
        // are not added after the gap.
        story.say(n, Speaker::Agent, "After.");
        assert_eq!(story.said.len(), kept);
        assert!(story.said.iter().all(|s| s.text.len() <= TEXT_MAX + 3));
        assert!(story.said.last().unwrap().text != "After.");
    }
}

#[cfg(test)]
mod waits_for_room {
    use super::{Did, Story, asks_for_room, queue_ms};

    #[test]
    fn a_command_that_asks_for_room_is_known_wherever_it_does() {
        for asks in [
            "heavy run --memory 4 -- cargo test",
            "cd /srv/x\nexport A=1\n/srv/tools/heavy/heavy run -- make",
            "bash -lc 'ahjo host run --memory 4 -- make'",
            "cd x && /srv/gpu-lock/run_gpu_job.sh note train",
        ] {
            assert!(asks_for_room(asks), "{asks}");
        }
        for not in [
            "cat checks.log",
            "heavy status",
            "gh run watch 1",
            "ahjo host list",
        ] {
            assert!(!asks_for_room(not), "{not}");
        }
    }

    #[test]
    fn a_wait_is_told_of_a_command_that_asks_and_no_longer_than_it_took() {
        let mut story = Story::default();
        let line = "ahjo host: it waited 300 s for room\n";
        let script = "cd /srv/x\nahjo host run -- a & ahjo host run -- b; wait";
        story.act(0, "asks", Did::of("Bash", script));
        story.ended("asks", 400_000, false, &line.repeat(2));
        story.act(500_000, "prints", Did::of("Bash", "cat old.log"));
        story.ended("prints", 900_000, false, line);
        let waited: Vec<_> = (story.said.iter().flat_map(|said| &said.actions))
            .map(|action| action.queued_ms)
            .collect();
        assert_eq!(waited, [400_000, 0]);
    }

    /// Heavy's admission line says how long a command queued; several add up,
    /// and a job admitted at once says nothing.
    #[test]
    fn heavy_says_how_long_a_command_queued() {
        let output = "[heavy] waiting: slice full\n[heavy] admitted after 240s: cargo test\nok\n\
                      [heavy] admitted after 12s: nested";
        assert_eq!(queue_ms(output), 252_000);
        assert_eq!(queue_ms("[heavy] admitted after soon"), 0);
        assert_eq!(queue_ms("test result: ok"), 0);
        let output = "ahjo host: cargo waits: other jobs have the memory\nahjo host: it waited 75 s \
                      for room\nahjo host: cargo starts: 4 GiB of memory is reserved for it";
        assert_eq!(queue_ms(output), 75_000);
    }
}
