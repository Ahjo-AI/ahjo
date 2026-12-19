//! The ask `desk ask` posts, from its flags or its `--file`. What the file
//! holds that is no ask at all is refused here; what makes a good one, the
//! server knows.

use ahjo_desk_contract::{AskCreate, OptionDraft, Tmux};
use serde_json::{Map, Value, json};

use ahjo_node_kit::product::Args;

use crate::Failed;

pub const FLAGS: &[&str] = &[
    "--file=",
    "--round=",
    "--bead=",
    "--kind=",
    "--title=",
    "--question=",
    "--recommend=",
    "--asked-by=",
    "--session=",
    "--option=",
    "--no-review",
];

/// The flags that are fields of the ask, by the file's names for them.
const FIELDS: [(&str, &str); 7] = [
    ("--bead", "bead"),
    ("--kind", "kind"),
    ("--title", "title"),
    ("--question", "question"),
    ("--recommend", "recommend"),
    ("--asked-by", "asked_by"),
    ("--session", "session"),
];

/// Fields of an ask this desk does not take yet: refused, so that nothing
/// the user was to see is left out unsaid.
const LATER: [&str; 6] = ["media", "doc", "text", "questions", "replies", "compare"];

pub fn read(args: &Args) -> Result<AskCreate, Failed> {
    let mut fields = match args.value("--file") {
        Some(file) => {
            let text = std::fs::read_to_string(file)
                .map_err(|error| Failed::said(format!("{file}: {error}")))?;
            match serde_json::from_str(&text) {
                Ok(Value::Object(fields)) => fields,
                Ok(_) => return Err(Failed::said("Ask must be an object")),
                Err(error) => return Err(Failed::said(format!("{file} is not JSON: {error}"))),
            }
        }
        None => Map::new(),
    };
    for (flag, field) in FIELDS {
        let Some(value) = args.value(flag) else {
            continue;
        };
        // Who asks and from where go with a file that does not say; the rest
        // of an ask is in one place.
        let is_who = ["asked_by", "session"].contains(&field);
        if args.has("--file") && !is_who {
            return Err(Failed::said(format!(
                "{flag} and --file both say what is asked: put it in the file"
            )));
        }
        let is_said =
            (fields.get(field)).is_some_and(|said| !matches!(said.as_str(), Some("") | None));
        if !is_said {
            fields.insert(field.into(), json!(value));
        }
    }
    let options: Vec<Value> = args.values("--option").map(option).collect();
    if !options.is_empty() {
        if args.has("--file") {
            return Err(Failed::said(
                "--option and --file both say what is asked: put it in the file",
            ));
        }
        fields.insert("options".into(), options.into());
    }
    request(&fields, args.value("--round"))
}

/// `NAME — WHY`.
fn option(given: &str) -> Value {
    let (name, why) = given.split_once(" — ").unwrap_or((given, ""));
    json!({"name": name, "why": why})
}

fn request(fields: &Map<String, Value>, round_of: Option<&str>) -> Result<AskCreate, Failed> {
    const LONG: usize = 100_000;
    let title = text(fields, "title", "Title", 2000)?;
    let bead = text(fields, "bead", "Bead", 200)?;
    let question = text(fields, "question", "question", LONG)?;
    let recommend = text(fields, "recommend", "recommend", LONG)?;
    let project = text(fields, "project", "project", LONG)?;
    let asked_by = text(fields, "asked_by", "asked_by", LONG)?;
    let session = match fields.get("session") {
        None | Some(Value::Null) => None,
        _ => text(fields, "session", "Session", 200)?.filter(|session| !session.is_empty()),
    };
    let tmux = match fields.get("tmux") {
        None => None,
        Some(given) => match (&session, read_tmux(given)) {
            (Some(_), Some(tmux)) => Some(tmux),
            _ => {
                return Err(Failed::said(
                    "tmux is the session's socket, id, created and pane, beside its name",
                ));
            }
        },
    };
    let kind = match fields.get("kind") {
        None => None,
        Some(Value::String(kind)) => Some(kind.clone()),
        // Refused in the server's words for a kind it does not know.
        Some(other) => Some(other.to_string()),
    };
    let is_later = matches!(kind.as_deref(), Some("grill" | "hands" | "completion"));
    if !is_later {
        not_its_kind(fields, round_of)?;
    }
    let options = match fields.get("options") {
        None => Vec::new(),
        Some(Value::Array(options)) => {
            let read = options.iter().map(|given| {
                let given = (given.as_object())
                    .ok_or_else(|| Failed::said("Each option must be an object"))?;
                let name = text(given, "name", "Option name", 2000)?;
                let why = text(given, "why", "Option reason", LONG)?;
                later(given, &["media"])?;
                Ok(OptionDraft { name, why })
            });
            read.collect::<Result<_, Failed>>()?
        }
        Some(_) => return Err(Failed::said("Options must be a list")),
    };
    Ok(AskCreate {
        desk: None,
        round_of: round_of.map(str::to_owned),
        bead,
        kind,
        title,
        question,
        recommend,
        project,
        // A round keeps the one who asked.
        asked_by: asked_by.or_else(|| match round_of {
            Some(_) => None,
            None => std::env::var("USER").ok(),
        }),
        session,
        tmux,
        options,
    })
}

/// What finds a session, when it is all there and nothing else is.
fn read_tmux(given: &Value) -> Option<Tmux> {
    let given = given.as_object().filter(|given| given.len() == 4)?;
    let text = |field| Some(given.get(field)?.as_str()?.to_owned());
    Some(Tmux {
        socket: text("socket")?,
        id: text("id")?,
        created: given.get("created")?.as_i64()?,
        pane: text("pane")?,
    })
}

/// Refuses fields that belong to another kind of ask, or to one this desk
/// does not take yet.
fn not_its_kind(fields: &Map<String, Value>, round_of: Option<&str>) -> Result<(), Failed> {
    let notice: Vec<&str> = ["ending", "outcome", "evidence", "retro", "follows"]
        .into_iter()
        .filter(|field| fields.contains_key(*field))
        .collect();
    if !notice.is_empty() {
        return Err(Failed::said(format!(
            "Only a completion notice has {}",
            notice.join(", ")
        )));
    }
    if fields.contains_key("folder") {
        return Err(Failed::said("Only a hands ask has a job folder"));
    }
    if round_of.is_none() && fields.contains_key("replies") {
        return Err(Failed::said(
            "Replies answer the marks of the round before: post them with --round",
        ));
    }
    later(fields, &LATER)
}

fn later(fields: &Map<String, Value>, later: &[&str]) -> Result<(), Failed> {
    let is_empty = |value: &Value| match value {
        Value::Null => true,
        Value::Array(items) => items.is_empty(),
        _ => false,
    };
    match later
        .iter()
        .find(|field| fields.get(**field).is_some_and(|value| !is_empty(value)))
    {
        Some(field) => Err(Failed::said(format!(
            "This desk does not take {field} with an ask yet"
        ))),
        None => Ok(()),
    }
}

/// The text in `field`, which `called` names in a refusal.
fn text(
    fields: &Map<String, Value>,
    field: &str,
    called: &str,
    limit: usize,
) -> Result<Option<String>, Failed> {
    match fields.get(field) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(Failed::said(format!(
            "{called} must be text up to {limit} characters"
        ))),
    }
}
