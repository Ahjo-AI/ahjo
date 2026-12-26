//! The check of an ask before it is posted: the user's own coding agent
//! reads its words against the workspace's rules, and looks in the
//! workspace's documents for what they already say about it. It decides
//! nothing: the one who asks reads what it found and posts again with
//! `--no-review`.

use std::time::Duration;

use ahjo_desk_contract::{Agent, Draft, DraftChoice, DraftMedia, Reader, Text};
use ahjo_node_kit::agent;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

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
    let agent = agent::Agent {
        kind: match reader.agent {
            Agent::Claude => agent::Kind::Claude,
            Agent::Codex => agent::Kind::Codex,
        },
        model: reader.model.clone(),
        effort: reader.effort.clone(),
        within: Duration::from_secs(reader.seconds),
    };
    // The ask holds words another agent wrote, and it needs no tool to read
    // them.
    (agent.ask(prompt, schema, None).await).map_err(|failed| failed.why)
}
