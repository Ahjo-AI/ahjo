//! The ask `desk ask` posts, from its flags or its `--file`. What the file
//! holds that is no ask at all is refused here; what makes a good one, the
//! server knows.

use std::path::Path;

use ahjo_desk_contract::{
    AskCreate, Draft, DraftChoice, DraftDoc, DraftMedia, DraftQuestion, DraftReply, Tmux,
};
use ahjo_node_kit::product::Args;
use serde_json::{Map, Value, json};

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
    "--media=+",
    "--caption=",
    "--text=",
    "--compare=",
    "--reply=2",
    "--done=",
    "--ending=",
    "--outcome=",
    "--evidence=",
    "--retro=",
    "--folder=",
    "--not-for-chats",
    "--no-review",
];

/// The flags that go with a file: who asks and from where, where it does not
/// say. The rest of an ask is in one place.
const BESIDE_A_FILE: [&str; 7] = [
    "--file",
    "--round",
    "--asked-by",
    "--session",
    "--no-review",
    "--json",
    "--project",
];

const LONG: usize = 100_000;

type Fields = Map<String, Value>;

pub fn read(args: &Args) -> Result<AskCreate, Failed> {
    let mut fields = match args.value("--file") {
        Some(file) => {
            if let Some((flag, _)) = args.flags().find(|(flag, _)| !BESIDE_A_FILE.contains(flag)) {
                return Err(Failed::said(format!(
                    "{flag} and --file both say what is asked: put it in the file"
                )));
            }
            from_file(file)?
        }
        None => from_flags(args)?,
    };
    for (flag, field) in [("--asked-by", "asked_by"), ("--session", "session")] {
        let is_said =
            (fields.get(field)).is_some_and(|said| !matches!(said.as_str(), Some("") | None));
        if let Some(value) = args.value(flag).filter(|_| !is_said) {
            fields.insert(field.into(), json!(value));
        }
    }
    let round_of = args.value("--round");
    let mut ask = draft(&fields)?;
    // A round keeps the one who asked.
    if ask.asked_by.is_none() && round_of.is_none() {
        ask.asked_by = std::env::var("USER").ok();
    }
    Ok(AskCreate {
        desk: None,
        round_of: round_of.map(str::to_owned),
        ask,
    })
}

fn from_file(file: &str) -> Result<Fields, Failed> {
    let text =
        std::fs::read_to_string(file).map_err(|error| Failed::said(format!("{file}: {error}")))?;
    match serde_json::from_str(&text) {
        Ok(Value::Object(fields)) => Ok(fields),
        Ok(_) => Err(Failed::said("Ask must be an object")),
        Err(error) => Err(Failed::said(format!("{file} is not JSON: {error}"))),
    }
}

/// The same fields a file holds, from the flags in the order given: a
/// picture after an option is that option's, and a caption is the last
/// picture's.
fn from_flags(args: &Args) -> Result<Fields, Failed> {
    let mut fields = Map::new();
    let (mut media, mut options) = (Vec::new(), Vec::<(Value, Vec<Value>)>::new());
    for (flag, value) in args.flags() {
        match flag {
            "--option" => {
                let (name, why) = value.split_once(" — ").unwrap_or((value, ""));
                options.push((json!({"name": name, "why": why}), Vec::new()));
            }
            "--media" | "--caption" => {
                let shown = match options.last_mut() {
                    Some((_, shown)) => shown,
                    None => &mut media,
                };
                if flag == "--media" {
                    shown.push(json!({"path": value}));
                } else if let Some(last) = shown.last_mut() {
                    last["caption"] = json!(value);
                } else {
                    return Err(Failed::usage("--caption follows the --media it describes"));
                }
            }
            "--bead" | "--kind" | "--title" | "--question" | "--recommend" | "--text"
            | "--compare" | "--ending" | "--outcome" | "--evidence" | "--retro" | "--folder" => {
                fields.insert(flag.trim_start_matches('-').into(), json!(value));
            }
            "--not-for-chats" => {
                fields.insert("not_for_chats".into(), json!(true));
            }
            _ => {}
        }
    }
    let options: Vec<Value> = (options.into_iter())
        .map(|(mut option, shown)| {
            option["media"] = shown.into();
            option
        })
        .collect();
    let said: Vec<&str> = args.values("--reply").collect();
    let mut done: Vec<&str> = args.values("--done").collect();
    let mut replies = Vec::new();
    for [to, text] in said.as_chunks::<2>().0 {
        let is_done = done.contains(to);
        done.retain(|mark| mark != to);
        replies.push(json!({"mark": to, "text": text, "done": is_done}));
    }
    if let Some(mark) = done.first() {
        return Err(Failed::said(format!(
            "--done marks a --reply done; give the reply to {mark} too"
        )));
    }
    for (field, items) in [("media", media), ("options", options), ("replies", replies)] {
        if !items.is_empty() {
            fields.insert(field.into(), items.into());
        }
    }
    Ok(fields)
}

fn draft(fields: &Fields) -> Result<Draft, Failed> {
    if fields.contains_key("follows") {
        return Err(Failed::said(
            "The desk itself says which notice one follows",
        ));
    }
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
    let given = |field| fields.get(field).filter(|value| !value.is_null());
    let doc = match (given("text"), given("doc")) {
        (Some(_), Some(_)) => {
            return Err(Failed::said(
                "\"text\" and \"doc\" both give a document: keep one",
            ));
        }
        (None, None) => None,
        (None, Some(Value::Object(doc))) => Some(DraftDoc {
            name: text(doc, "name", "Document name", 200)?,
            path: path(doc, "path", "Document path")?,
            text: text(doc, "text", "Document text", 200_000)?,
        }),
        (None, Some(_)) => {
            return Err(Failed::said("Document must be an object with its text"));
        }
        (Some(Value::String(file)), None) => Some(document(file)?),
        _ => return Err(Failed::said(NO_DOCUMENT)),
    };
    let questions = list(
        fields,
        "questions",
        "A grilling round needs a list of questions",
        "Each question must be an object",
        question,
    )?;
    if fields.contains_key("questions") && questions.is_empty() {
        return Err(Failed::said("A grilling round needs a list of questions"));
    }
    let replies = list(
        fields,
        "replies",
        "replies must be a list",
        "Each reply is an object: mark, text, done",
        reply,
    )?;
    Ok(Draft {
        bead: text(fields, "bead", "Bead", 200)?,
        kind,
        title: text(fields, "title", "Title", 2000)?,
        question: text(fields, "question", "question", LONG)?,
        recommend: text(fields, "recommend", "recommend", LONG)?,
        project: text(fields, "project", "project", LONG)?,
        asked_by: text(fields, "asked_by", "asked_by", LONG)?,
        session,
        tmux,
        media: media(fields)?,
        options: options(fields, "Options must be a list")?,
        doc,
        folder: path(fields, "folder", "Job folder")?,
        questions,
        compare: compare(fields)?,
        replies,
        // Refused in the server's words for what is no ending.
        ending: (fields.get("ending"))
            .filter(|ending| !ending.is_null())
            .map(|ending| {
                ending
                    .as_str()
                    .map_or_else(|| ending.to_string(), str::to_owned)
            }),
        outcome: text(fields, "outcome", "Outcome", LONG)?,
        evidence: text(fields, "evidence", "Evidence", LONG)?,
        retro: text(fields, "retro", "Retro", LONG)?,
        not_for_chats: match fields.get("not_for_chats") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(is_kept)) => *is_kept,
            // Never taken for no: the ask would be open to chats.
            Some(_) => return Err(Failed::said("not_for_chats is true or false")),
        },
    })
}

fn question(given: &Fields) -> Result<DraftQuestion, Failed> {
    Ok(DraftQuestion {
        title: text(given, "title", "Question title", 2000)?,
        question: text(given, "question", "Question question", LONG)?,
        recommend: text(given, "recommend", "Question recommend", LONG)?,
        media: media(given)?,
        options: options(given, "A question's options must be a list")?,
        compare: compare(given)?,
        was: match given.get("was") {
            None | Some(Value::Null) => None,
            Some(Value::String(was)) => Some(was.clone()),
            // Refused in the server's words for what names no question.
            Some(other) => Some(other.to_string()),
        },
    })
}

fn options(fields: &Fields, no_list: &str) -> Result<Vec<DraftChoice>, Failed> {
    list(
        fields,
        "options",
        no_list,
        "Each option must be an object",
        |given| {
            Ok(DraftChoice {
                name: text(given, "name", "Option name", 2000)?,
                why: text(given, "why", "Option reason", LONG)?,
                media: media(given)?,
            })
        },
    )
}

fn reply(given: &Fields) -> Result<DraftReply, Failed> {
    Ok(DraftReply {
        // Refused in the server's words for what names no mark.
        mark: given.get("mark").map(|mark| match mark {
            Value::String(mark) => mark.clone(),
            other => other.to_string(),
        }),
        text: text(given, "text", "Reply text", 8000)?,
        done: match given.get("done") {
            None => false,
            Some(Value::Bool(done)) => *done,
            Some(_) => return Err(Failed::said("A reply's done is true or false")),
        },
    })
}

/// The pictures in `fields`, each a path or an object with one. A path is
/// read from the folder this runs in.
fn media(fields: &Fields) -> Result<Vec<DraftMedia>, Failed> {
    let items = match fields.get("media") {
        None => return Ok(Vec::new()),
        Some(Value::Array(items)) => items,
        Some(_) => return Err(Failed::said("Media must be a list")),
    };
    let one = |item: &Value| match item {
        Value::String(path) => Ok(DraftMedia {
            path: Some(whole(path)?),
            ..DraftMedia::default()
        }),
        Value::Object(item) => Ok(DraftMedia {
            path: path(item, "path", "Media path")?,
            id: match item.get("id") {
                None => None,
                Some(Value::String(id)) => Some(id.clone()),
                Some(_) => return Err(Failed::said("Invalid media ID")),
            },
            root: path(item, "root", "Media root")?,
            caption: text(item, "caption", "Media caption", 2000)?,
            ..DraftMedia::default()
        }),
        _ => Err(Failed::said("Media must be a path or object")),
    };
    items.iter().map(one).collect()
}

const NO_DOCUMENT: &str = "\"text\" names a Markdown file to post, not the text itself";

/// The document in `file`, with where it came from.
fn document(file: &str) -> Result<DraftDoc, Failed> {
    if file.contains('\n') {
        return Err(Failed::said(NO_DOCUMENT));
    }
    let path = whole(file)?;
    let unread = |why: String| {
        Failed::said(format!(
            "\"text\" names a Markdown file to post; cannot read {path}: {why}"
        ))
    };
    let text = std::fs::read_to_string(&path).map_err(|error| unread(error.to_string()))?;
    let name = Path::new(&path).file_name();
    Ok(DraftDoc {
        name: name.map(|name| name.to_string_lossy().into_owned()),
        // A line ends the same way whatever wrote the file.
        text: Some(text.replace("\r\n", "\n").replace('\r', "\n")),
        path: Some(path),
    })
}

fn compare(fields: &Fields) -> Result<Option<String>, Failed> {
    match fields.get("compare") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(how)) => Ok(Some(how.clone())),
        Some(_) => Err(Failed::said("compare is swipe, fade or side")),
    }
}

/// `path` from the root, as the server reads it.
fn whole(path: &str) -> Result<String, Failed> {
    if path.trim().is_empty() {
        return Ok(path.to_owned());
    }
    let home = std::env::home_dir().unwrap_or_default();
    let path = match path.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => path.into(),
    };
    let whole = std::path::absolute(&path)
        .map_err(|error| Failed::said(format!("{}: {error}", path.display())))?;
    Ok(whole.to_string_lossy().into_owned())
}

fn path(fields: &Fields, field: &str, called: &str) -> Result<Option<String>, Failed> {
    text(fields, field, called, 4096)?
        .map(|path| whole(&path))
        .transpose()
}

/// What `read` makes of each object in the list `field`, if there is one.
fn list<T>(
    fields: &Fields,
    field: &str,
    no_list: &str,
    no_object: &str,
    read: impl Fn(&Fields) -> Result<T, Failed>,
) -> Result<Vec<T>, Failed> {
    match fields.get(field) {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| read(item.as_object().ok_or_else(|| Failed::said(no_object))?))
            .collect(),
        Some(_) => Err(Failed::said(no_list)),
    }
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

/// The text in `field`, which `called` names in a refusal.
fn text(
    fields: &Fields,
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
