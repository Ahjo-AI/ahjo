//! The check of an ask before it is posted: the user's own coding agent
//! reads its words against the workspace's rules, and looks in the
//! workspace's documents for what they already say about it. It decides
//! nothing: the one who asks reads what it found and posts again with
//! `--no-review`.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use ahjo_desk_contract::{Agent, Draft, DraftChoice, DraftMedia, Reader, Text};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

/// Most passages it is asked for.
const PASSAGES: usize = 5;

#[derive(Deserialize)]
struct Findings {
    findings: Vec<Finding>,
}

#[derive(Deserialize)]
struct Finding {
    quote: String,
    problem: String,
    fix: String,
}

#[derive(Deserialize)]
struct Passages {
    passages: Vec<Passage>,
}

#[derive(Deserialize)]
struct Passage {
    document: String,
    quote: String,
    bears: String,
}

/// What `reader` finds wrong with the words of `ask`, told; none when
/// nothing is.
pub async fn wording(reader: &Reader, ask: &Draft, user: &str) -> Result<Option<String>, String> {
    let prompt = format!(
        "An agent is about to ask {user} the question below. Read it once, as {user} will, and \
         judge it only by the rules below. Report only what breaks them, each with the exact \
         words it is about, why it is a problem, and the fix in a line. Do not report what you \
         would merely write differently. A question with nothing wrong gets no findings.\n\n\
         # The rules\n\n{}\n\n# The question\n\n{}\n",
        documents(&reader.texts),
        words(ask)
    );
    let schema = list_of("findings", &["quote", "problem", "fix"]);
    let Findings { findings } = read(reader, &prompt, &schema).await?;
    if findings.is_empty() {
        return Ok(None);
    }
    let mut told = format!("{} thing(s) to fix in the ask:", findings.len());
    for (at, found) in (1..).zip(findings) {
        let Finding {
            quote,
            problem,
            fix,
        } = found;
        told.push_str(&format!("\n{at}. \"{quote}\": {problem} Fix: {fix}"));
    }
    Ok(Some(told))
}

/// What the documents `reader` has already say that bears on `ask`, told;
/// none when nothing does.
pub async fn sources(reader: &Reader, ask: &Draft, user: &str) -> Result<Option<String>, String> {
    let words = words(ask);
    let prompt = format!(
        "An agent is about to ask {user} the question below. Find the passages in the documents \
         below that bear on it: a rule, a decision, a definition or a settled choice that it \
         depends on, repeats, contradicts or should name. Decide nothing. Return at most \
         {PASSAGES}, the most important first, each with its document's name as given, one to \
         three sentences copied from it word for word, and a line on how they bear on the \
         question. A passage that is only on the same subject does not count; return none if \
         nothing bears on it.\n\n# The question\n\n{words}\n\n# The documents\n\n{}\n",
        documents(&reader.texts)
    );
    let schema = list_of("passages", &["document", "quote", "bears"]);
    let Passages { passages } = read(reader, &prompt, &schema).await?;
    let asked = plain(&words);
    let found: Vec<Passage> = (passages.into_iter())
        .filter(|found| {
            let quote = plain(&found.quote);
            let is_there =
                |text: &Text| text.name == found.document && plain(&text.text).contains(&quote);
            // Only words that the document holds, and the ask does not.
            !quote.is_empty() && reader.texts.iter().any(is_there) && !asked.contains(&quote)
        })
        .take(PASSAGES)
        .collect();
    if found.is_empty() {
        return Ok(None);
    }
    let mut told = format!(
        "{} passage(s) already written bear on the ask; quote the ones that apply:",
        found.len()
    );
    for (at, one) in (1..).zip(found) {
        let Passage {
            document,
            quote,
            bears,
        } = one;
        told.push_str(&format!("\n{at}. {document}: \"{quote}\" ({bears})"));
    }
    Ok(Some(told))
}

/// Everything in the ask that the user reads.
fn words(ask: &Draft) -> String {
    let mut lines = Vec::new();
    let mut say = |name: &str, said: &Option<String>| {
        if let Some(said) = said.as_deref().filter(|said| !said.is_empty()) {
            lines.push(format!("{name}: {said}"));
        }
    };
    say("title", &ask.title);
    say("question", &ask.question);
    say("recommendation", &ask.recommend);
    say("outcome", &ask.outcome);
    say("evidence", &ask.evidence);
    say("retro", &ask.retro);
    lines.extend(choices("", &ask.media, &ask.options));
    for (at, question) in (1..).zip(&ask.questions) {
        let mut say = |name: &str, said: &Option<String>| {
            if let Some(said) = said.as_deref().filter(|said| !said.is_empty()) {
                lines.push(format!("question {at}{name}: {said}"));
            }
        };
        say("", &question.title);
        say(" in full", &question.question);
        say(" recommendation", &question.recommend);
        let of = format!("question {at} ");
        lines.extend(choices(&of, &question.media, &question.options));
    }
    for reply in &ask.replies {
        let text = reply.text.as_deref().unwrap_or_default();
        lines.push(format!("reply to a mark: {text}"));
    }
    if let Some(text) = ask.doc.as_ref().and_then(|doc| doc.text.as_deref()) {
        lines.push(format!("document to read and mark:\n{text}"));
    }
    lines.join("\n")
}

/// The options `of` the ask or one of its questions, and every caption.
fn choices(of: &str, media: &[DraftMedia], options: &[DraftChoice]) -> Vec<String> {
    let captions = |of: &str, media: &[DraftMedia]| -> Vec<String> {
        (media.iter())
            .filter_map(|item| Some(format!("{of}picture caption: {}", item.caption.as_deref()?)))
            .collect()
    };
    let mut lines = captions(of, media);
    for (at, option) in (1..).zip(options) {
        let name = option.name.as_deref().unwrap_or_default();
        lines.push(match option.why.as_deref().unwrap_or_default() {
            "" => format!("{of}option {at}: {name}"),
            why => format!("{of}option {at}: {name} — {why}"),
        });
        lines.extend(captions(&format!("{of}option {at} "), &option.media));
    }
    lines
}

fn documents(texts: &[Text]) -> String {
    let texts: Vec<String> = (texts.iter())
        .map(|one| format!("=== {}\n{}", one.name, one.text))
        .collect();
    texts.join("\n\n")
}

/// `text` without what copying changes.
fn plain(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    words.join(" ").to_lowercase()
}

/// An object with a list, `name`, of objects with these texts.
fn list_of(name: &str, fields: &[&str]) -> Value {
    let texts: serde_json::Map<String, Value> = (fields.iter())
        .map(|field| ((*field).to_owned(), json!({"type": "string"})))
        .collect();
    let one = json!({
        "type": "object",
        "properties": texts,
        "required": fields,
        "additionalProperties": false,
    });
    json!({
        "type": "object",
        "properties": {name: {"type": "array", "items": one}},
        "required": [name],
        "additionalProperties": false,
    })
}

/// What the agent answers to `prompt`, or why it did not.
async fn read<T: DeserializeOwned>(
    reader: &Reader,
    prompt: &str,
    schema: &Value,
) -> Result<T, String> {
    // It reads words another agent wrote, so it gets no tools of the
    // user's, and a folder with nothing in it.
    let folder = tempfile::Builder::new()
        .prefix("desk-check-")
        .tempdir()
        .map_err(|error| format!("no folder for the check: {error}"))?;
    let folder = folder.path();
    let name = match reader.agent {
        Agent::Claude => "claude",
        Agent::Codex => "codex",
    };
    let mut command = match reader.agent {
        Agent::Claude => claude(reader, schema),
        Agent::Codex => codex(reader, schema, folder)?,
    };
    command
        .current_dir(folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn().map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => format!("{name} is not on PATH"),
        _ => format!("{name} did not start: {error}"),
    })?;
    let group = Group(child.id());
    let mut input = child.stdin.take().expect("piped");
    let mut output = child.stdout.take().expect("piped");
    let mut errors = child.stderr.take().expect("piped");
    let (mut said, mut complained) = (Vec::new(), Vec::new());
    let answered = async {
        let asked = async {
            // One that ends without reading says why itself.
            let _ = input.write_all(prompt.as_bytes()).await;
            drop(input);
        };
        let ended = async {
            group.ended().await;
            // What it left running would hold its output open.
            drop(group);
            child.wait().await
        };
        let reads = (
            output.read_to_end(&mut said),
            errors.read_to_end(&mut complained),
        );
        let (_, out, err, status) = tokio::join!(asked, reads.0, reads.1, ended);
        out.and(err).and(status)
    };
    let status = tokio::select! {
        status = answered => status.map_err(|error| format!("{name}: {error}"))?,
        () = tokio::time::sleep(Duration::from_secs(reader.seconds)) => {
            return Err(format!("{name} did not answer within {} s", reader.seconds));
        }
    };
    let answer = match reader.agent {
        Agent::Claude => serde_json::from_slice(&said)
            .ok()
            .and_then(|mut all: Value| Some(all.get_mut("structured_output")?.take())),
        Agent::Codex => std::fs::read(folder.join(ANSWER))
            .ok()
            .and_then(|text| serde_json::from_slice(&text).ok()),
    };
    answer
        .filter(|_| status.success())
        .and_then(|answer| serde_json::from_value(answer).ok())
        .ok_or_else(|| {
            let said = [complained, said].concat();
            let said = String::from_utf8_lossy(&said);
            let lines: Vec<&str> = said.trim().lines().collect();
            let last = lines[lines.len().saturating_sub(3)..].join(" | ");
            let last: String = last.chars().take(600).collect();
            format!("{name} gave no answer ({status}): {last}")
        })
}

/// An agent and all it started, which may be the agent itself: some are
/// installed as a script that starts the program. They end with this.
struct Group(Option<u32>);

impl Group {
    /// Waits for the agent to end and leaves it to be collected, so that
    /// no other process can have its number when the group is killed.
    async fn ended(&self) {
        #[cfg(unix)]
        if let Some(id) = self.id() {
            use rustix::process::{WaitId, WaitIdOptions, waitid};
            let ended = move || {
                let only_look = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT;
                rustix::io::retry_on_intr(|| waitid(WaitId::Pid(id), only_look)).map(drop)
            };
            let _ = tokio::task::spawn_blocking(ended).await;
        }
    }

    #[cfg(unix)]
    fn id(&self) -> Option<rustix::process::Pid> {
        rustix::process::Pid::from_raw(i32::try_from(self.0?).ok()?)
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(id) = self.id() {
            // Most have ended already.
            let _ = rustix::process::kill_process_group(id, rustix::process::Signal::KILL);
        }
    }
}

fn claude(reader: &Reader, schema: &Value) -> Command {
    let mut command = Command::new("claude");
    command.args(["-p", "--output-format", "json", "--tools", ""]);
    command.args(["--setting-sources", "", "--strict-mcp-config"]);
    command.arg("--no-session-persistence");
    command.args(["--json-schema", &schema.to_string()]);
    if let Some(model) = &reader.model {
        command.args(["--model", model]);
    }
    if let Some(effort) = &reader.effort {
        command.args(["--effort", effort]);
    }
    command
}

/// What Codex writes its answer to, in its folder.
const ANSWER: &str = "answer.json";

fn codex(reader: &Reader, schema: &Value, folder: &Path) -> Result<Command, String> {
    let file = folder.join("schema.json");
    std::fs::write(&file, schema.to_string())
        .map_err(|error| format!("{}: {error}", file.display()))?;
    let mut command = Command::new("codex");
    command.args(["exec", "--ephemeral", "--ignore-user-config"]);
    command.args(["--ignore-rules", "--sandbox", "read-only"]);
    command.arg("--skip-git-repo-check");
    if let Some(model) = &reader.model {
        command.args(["--model", model]);
    }
    if let Some(effort) = &reader.effort {
        command.args(["-c", &format!("model_reasoning_effort={}", json!(effort))]);
    }
    command.arg("--output-schema").arg(&file);
    command.args(["--output-last-message", ANSWER, "-"]);
    Ok(command)
}
