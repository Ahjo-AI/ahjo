//! One-time conversions into saved agents: the roles and character setups,
//! then schema 1 files, whose track record was called `notes`.
use std::collections::{HashMap, HashSet};
use std::path::Path;

use ahjo_relay_model::{Effort, Harness, SAVED_AGENT_SCHEMA, SavedAgent, TrackRecordEntry};
use serde::Deserialize;

use crate::{Error, links};

/// The orchestrator starter's instructions, and what they said before
/// ahjo-b5j.13, which the upgrade puts right where nobody changed them.
const ORCHESTRATOR: &str = "Leads the other agents in its step: splits the work between them, orders what depends on what, and checks their results before the step ends.";
const OLD_ORCHESTRATOR: &str =
    "Coordinates role-specialized agents, dependencies, handoffs, and completion gates.";

const BUILTIN: &[(&str, &str, &str, &[&str])] = &[
    (
        "scout",
        "Scout",
        "Explores a codebase read-only before changes begin: maps files, callers, tests, risks and unknowns, and reports the evidence.",
        &["research", "inspect", "read-only"],
    ),
    (
        "planner",
        "Planner",
        "Turns grounded requirements into an ordered implementation plan with explicit verification.",
        &["planning", "design"],
    ),
    (
        "builder",
        "Builder",
        "Implements scoped changes, exercises them, and leaves a working artifact.",
        &["implement", "test"],
    ),
    (
        "judge",
        "Judge",
        "Judges work against its acceptance criteria, scope, safety and evidence, and returns a clear pass or fail verdict with the blocking findings.",
        &["judge", "verify", "review"],
    ),
    (
        "orchestrator",
        "Orchestrator",
        ORCHESTRATOR,
        &["orchestrate", "coordinate"],
    ),
    (
        "debugger",
        "Debugger",
        "Diagnoses failures from evidence, isolates root causes, and verifies repairs.",
        &["debug", "diagnose"],
    ),
    (
        "reviewer",
        "Reviewer",
        "Reviews changes independently for correctness, regressions, and maintainability.",
        &["review", "audit"],
    ),
];

#[derive(Default, Deserialize)]
#[serde(default)]
struct OldCard {
    id: String,
    display_name: String,
    kind: String,
    summary: String,
    tags: Vec<String>,
    status: String,
    #[serde(flatten)]
    extra: std::collections::BTreeMap<String, toml::Value>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct OldNote {
    ts: String,
    actor: String,
    text: String,
}
#[derive(Deserialize)]
struct OldFile {
    schema: i64,
    card: OldCard,
    #[serde(default, rename = "note")]
    notes: Vec<OldNote>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct OldSetup {
    id: String,
    name: String,
    description: String,
    picture: String,
    #[serde(alias = "agentId")]
    agent_id: String,
    harness: String,
    model: String,
    effort: String,
}
#[derive(Deserialize)]
struct OldSetups {
    schema: i64,
    #[serde(default)]
    characters: Vec<OldSetup>,
}

pub(crate) fn upgrade(dir: &Path) -> Result<(), Error> {
    // Roles were kept in the relay folder beside the agents.
    let root = crate::store::beside(dir, "relays");
    let lock = crate::write::locks(&root, "agents-migration");
    let _guard = lock
        .document
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    // The marker holds the last upgrade done: 1 for the roles, 2 for the track
    // record, 3 for the user's name in it, 4 for the orchestrator's words.
    let marker = dir.join(".migrated");
    match std::fs::read_to_string(&marker) {
        Ok(done) if done.trim() == "4" => return Ok(()),
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => from_roles(dir, &root)?,
        Err(error) => return Err(crate::error::io(error)),
    }
    for folder in [dir.to_path_buf(), dir.join("archive")] {
        for id in links::list_names(&folder, ".toml")? {
            let path = folder.join(format!("{id}.toml"));
            // A file that cannot be read stays as it is; list reports it.
            let Ok(source) = links::read_definition(&path) else {
                continue;
            };
            let upgraded = track_record_source(&source);
            let worded = orchestrator_words(upgraded.as_deref().unwrap_or(&source));
            if let Some(upgraded) = worded.or(upgraded) {
                crate::write::atomic(&path, upgraded.as_bytes()).map_err(crate::error::io)?;
            }
        }
    }
    crate::write::atomic(&marker, b"4\n").map_err(crate::error::io)
}

/// A saved agent whose instructions are still the orchestrator starter's
/// old words, with today's; None for any other.
fn orchestrator_words(source: &str) -> Option<String> {
    let mut document: toml_edit::DocumentMut = source.parse().ok()?;
    let instructions = document.get_mut("instructions")?.as_value_mut()?;
    if instructions.as_str()? != OLD_ORCHESTRATOR {
        return None;
    }
    let decor = instructions.decor().clone();
    *instructions = ORCHESTRATOR.into();
    *instructions.decor_mut() = decor;
    Some(document.to_string())
}

/// The file that keeps why the old saved setups could not be read.
pub(crate) const SETUPS_UNREADABLE: &str = "characters-unreadable";

/// An older saved agent at the current schema, the rest kept as written; None
/// when the source is current or not TOML. Schema 2 renamed `notes` to
/// `track_record`; schema 3 names the user `user` in it. Frozen run bindings
/// hold older sources too, so reads go through this.
pub(crate) fn track_record_source(source: &str) -> Option<String> {
    let mut document: toml_edit::DocumentMut = source.parse().ok()?;
    let schema = document.get("schema")?.as_integer()?;
    if !(1..SAVED_AGENT_SCHEMA).contains(&schema) {
        return None;
    }
    document["schema"] = toml_edit::value(SAVED_AGENT_SCHEMA);
    if let Some(notes) = document.remove("notes") {
        document.insert("track_record", notes);
    }
    let user = |by: &mut toml_edit::Value| {
        if by
            .as_str()
            .is_some_and(crate::document_migrate::is_old_user)
        {
            let decor = by.decor().clone();
            *by = ahjo_relay_model::USER.into();
            *by.decor_mut() = decor;
        }
    };
    match document.get_mut("track_record") {
        Some(toml_edit::Item::ArrayOfTables(entries)) => {
            for entry in entries.iter_mut() {
                if let Some(by) = entry.get_mut("by").and_then(toml_edit::Item::as_value_mut) {
                    user(by);
                }
            }
        }
        Some(toml_edit::Item::Value(toml_edit::Value::Array(entries))) => {
            for entry in entries.iter_mut() {
                if let Some(by) = entry.as_inline_table_mut().and_then(|e| e.get_mut("by")) {
                    user(by);
                }
            }
        }
        _ => {}
    }
    Some(document.to_string())
}

fn from_roles(dir: &Path, root: &Path) -> Result<(), Error> {
    let old_dir = root.join("roles");
    let mut roles = HashMap::new();
    let mut retired = HashSet::new();
    let mut unreadable = HashMap::new();
    for (id, name, summary, _) in BUILTIN {
        roles.insert(
            (*id).to_owned(),
            SavedAgent {
                schema: SAVED_AGENT_SCHEMA,
                id: (*id).to_owned(),
                name: (*name).to_owned(),
                instructions: (*summary).to_owned(),
                harness: Harness::ClaudeCode,
                model: String::new(),
                effort: crate::harness::starter_effort(id),
                track_record: Vec::new(),
            },
        );
    }
    for id in links::list_names(&old_dir, ".toml")? {
        let source = match links::read_definition(&old_dir.join(format!("{id}.toml"))) {
            Ok(source) => source,
            Err(error) => {
                roles.remove(&id);
                unreadable.insert(id, format!("role source unavailable: {error}"));
                continue;
            }
        };
        match parse_role(&id, &source, crate::harness::starter_effort(&id)) {
            Ok((agent, is_retired)) => {
                roles.insert(id.clone(), agent);
                if is_retired {
                    retired.insert(id);
                }
            }
            Err(_) => {
                roles.remove(&id);
                unreadable.insert(id, source);
            }
        }
    }

    let setups_path = old_dir.join("characters.json");
    let mut setups_source = match links::read_definition(&setups_path) {
        Ok(source) => Some(source),
        Err(error) if error.code == "not_found" => None,
        Err(error) => {
            unreadable.insert(
                SETUPS_UNREADABLE.into(),
                format!("characters.json: {error}"),
            );
            None
        }
    };
    let mut setups = Vec::new();
    if let Some(source) = &setups_source {
        match serde_json::from_str::<OldSetups>(source) {
            Ok(file) if [1, 2].contains(&file.schema) => setups = file.characters,
            Ok(file) => {
                unreadable.insert(
                    SETUPS_UNREADABLE.into(),
                    format!("characters.json schema {}", file.schema),
                );
                setups_source = None;
            }
            Err(error) => {
                unreadable.insert(
                    SETUPS_UNREADABLE.into(),
                    format!("characters.json: {error}"),
                );
                setups_source = None;
            }
        }
    }

    std::fs::create_dir_all(dir.join("archive")).map_err(crate::error::io)?;
    let mut ids: HashSet<String> = roles.keys().chain(unreadable.keys()).cloned().collect();
    for (id, source) in &unreadable {
        let target = dir.join(format!("{id}.toml"));
        if std::fs::symlink_metadata(&target).is_err() {
            crate::write::atomic(&target, source.as_bytes()).map_err(crate::error::io)?;
        }
    }
    for agent in roles.values() {
        let parent = if retired.contains(&agent.id) {
            dir.join("archive")
        } else {
            dir.to_path_buf()
        };
        let active = dir.join(format!("{}.toml", agent.id));
        let archived = dir.join("archive").join(format!("{}.toml", agent.id));
        if retired.contains(&agent.id) && std::fs::symlink_metadata(&active).is_ok() {
            return Err(Error::new(
                "conflict",
                format!("retired role {:?} conflicts with an active agent", agent.id),
            ));
        }
        if std::fs::symlink_metadata(&active).is_err()
            && std::fs::symlink_metadata(&archived).is_err()
        {
            write_new(&parent.join(format!("{}.toml", agent.id)), agent)?;
        }
    }
    for setup in setups {
        crate::agents::check_agent_id(&setup.id)?;
        let mut id = setup.id.clone();
        if ids.contains(&id) {
            id = format!("{id}-character");
            let mut suffix = 2;
            while ids.contains(&id) {
                id = format!("{}-character-{suffix}", setup.id);
                suffix += 1;
            }
        }
        ids.insert(id.clone());
        let unavailable = !setup.agent_id.is_empty()
            && (!roles.contains_key(&setup.agent_id) || retired.contains(&setup.agent_id));
        let mut instructions = if setup.agent_id.is_empty() {
            String::new()
        } else if let Some(role) = roles.get(&setup.agent_id) {
            role.instructions.clone()
        } else {
            format!("Original role {} is unavailable.", setup.agent_id)
        };
        if !setup.description.is_empty() {
            if !instructions.is_empty() {
                instructions.push_str("\n\n");
            }
            instructions.push_str(&setup.description);
        }
        // The original JSON backup retains image data and all original metadata.
        let _ = &setup.picture;
        let harness = setup
            .harness
            .parse()
            .map_err(|error: String| Error::new("invalid_definition_source", error))?;
        let effort = setup
            .effort
            .parse()
            .map_err(|error: String| Error::new("invalid_definition_source", error))?;
        let agent = SavedAgent {
            schema: SAVED_AGENT_SCHEMA,
            id: id.clone(),
            name: setup.name,
            instructions,
            harness,
            model: setup.model,
            effort,
            track_record: Vec::new(),
        };
        let target = if unavailable {
            dir.join("archive").join(format!("{id}.toml"))
        } else {
            dir.join(format!("{id}.toml"))
        };
        let other = if unavailable {
            dir.join(format!("{id}.toml"))
        } else {
            dir.join("archive").join(format!("{id}.toml"))
        };
        if std::fs::symlink_metadata(&other).is_ok() {
            return Err(Error::new(
                "conflict",
                format!("agent {id:?} exists in the wrong location during character migration"),
            ));
        }
        if std::fs::symlink_metadata(&target).is_ok() {
            let existing = links::read_definition(&target)?;
            // An earlier, interrupted conversion may have left it at schema 1.
            let parsed = crate::agents::parse_agent(&id, &existing)?;
            if parsed != agent {
                return Err(Error::new(
                    "conflict",
                    format!("agent {id:?} already exists during character migration"),
                ));
            }
        } else {
            write_new(&target, &agent)?;
        }
    }
    if let Some(source) = setups_source {
        let backup = old_dir.join("characters.json.bak");
        match std::fs::symlink_metadata(&backup) {
            Ok(_) => {
                let existing = links::read_definition(&backup)?;
                if existing != source {
                    return Err(Error::new(
                        "conflict",
                        "characters.json.bak already holds other data",
                    ));
                }
                std::fs::remove_file(&setups_path).map_err(crate::error::io)?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                std::fs::rename(&setups_path, backup).map_err(crate::error::io)?;
            }
            Err(error) => return Err(crate::error::io(error)),
        }
    }
    Ok(())
}

/// Convert a frozen role source without touching the filesystem.
pub(crate) fn agent_from_role(id: &str, raw: &str) -> Result<SavedAgent, Error> {
    // Retain the original conversion of frozen run snapshots.
    let effort = match id {
        "scout" => Effort::Low,
        "reviewer" | "judge" | "planner" | "orchestrator" => Effort::Xhigh,
        _ => Effort::Medium,
    };
    parse_role(id, raw, effort).map(|(agent, _)| agent)
}

fn parse_role(id: &str, source: &str, effort: Effort) -> Result<(SavedAgent, bool), Error> {
    let file: OldFile = toml::from_str(source).map_err(|error| {
        Error::new("invalid_definition_source", format!("role {id:?}: {error}"))
    })?;
    if file.schema != 1 || file.card.id != id {
        return Err(Error::new(
            "invalid_definition_source",
            format!("role {id:?} has an unsupported schema or mismatched id"),
        ));
    }
    crate::agents::check_agent_id(id)?;
    let mut instructions = file.card.summary.clone();
    for (key, value) in &file.card.extra {
        if !instructions.is_empty() {
            instructions.push_str("\n\n");
        }
        instructions.push_str(key);
        instructions.push_str(": ");
        match value.as_str() {
            Some(text) => instructions.push_str(text),
            None => instructions.push_str(&value.to_string()),
        }
    }
    let _ = (&file.card.kind, &file.card.tags);
    let name = if file.card.display_name.is_empty() {
        id.to_owned()
    } else {
        file.card.display_name
    };
    let is_retired = file.card.status == "retired";
    Ok((
        SavedAgent {
            schema: SAVED_AGENT_SCHEMA,
            id: id.to_owned(),
            name,
            instructions,
            harness: Harness::ClaudeCode,
            model: String::new(),
            effort,
            track_record: file
                .notes
                .into_iter()
                .map(|note| TrackRecordEntry {
                    at: note.ts,
                    by: note.actor,
                    text: note.text,
                })
                .collect(),
        },
        is_retired,
    ))
}

fn write_new(path: &Path, agent: &SavedAgent) -> Result<(), Error> {
    let text = crate::agents::encode_agent(agent)?;
    crate::write::atomic(path, text.as_bytes()).map_err(crate::error::io)
}
