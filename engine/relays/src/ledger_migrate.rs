//! Upgrade run ledgers and frozen documents in place, preserving arbitrary
//! authored data. Replacements are written atomically under the coordinator
//! lock, and invalid old records leave only their own run unavailable.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::document_migrate::{self, DocumentKind};
use crate::fault::{self, Fault, Kind};
use crate::ledger::LEDGER_SCHEMA;

use serde_json::{Map, Value};

/// Migrates every ledger in `runs` with old fields, and
/// returns, by run id, why each one it could not migrate was left as it
/// was. A chat can read that, so only the node's log has the parser's own
/// words. The caller holds the coordinator lock, so nothing appends meanwhile.
pub(crate) fn migrate(runs: &Path) -> io::Result<BTreeMap<String, String>> {
    let mut refused = BTreeMap::new();
    for entry in fs::read_dir(runs)? {
        let path = entry?.path();
        let Some(id) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".ndjson"))
        else {
            continue;
        };
        if let Err((ending, Refused { fault, detail })) = migrate_run(runs, id, &path) {
            eprintln!(
                "ahjo: run records for {} could not be migrated: {id}.{ending}: {detail}",
                path.display()
            );
            refused.insert(id.to_owned(), fault.said(id, ending, true));
        }
    }
    Ok(refused)
}

/// Why a file was not upgraded: `detail` may quote it.
#[derive(Debug)]
struct Refused {
    fault: Fault,
    detail: String,
}

impl Refused {
    fn unreadable(path: &Path, error: &io::Error) -> Self {
        Self {
            fault: Fault::unreadable(path, error),
            detail: error.to_string(),
        }
    }
}

/// Upgrades the run's files, or answers which of them, by its name after the
/// run's id, was refused.
fn migrate_run(runs: &Path, id: &str, ledger: &Path) -> Result<(), (&'static str, Refused)> {
    const SNAPSHOT: &str = "snapshot.toml";
    const BINDINGS: &str = "bindings.toml";
    const LEDGER: &str = "ndjson";
    // Validate every file that needs an upgrade before replacing any of them.
    // Publish the ledger last. Startup retries the idempotent conversions if
    // the process stops between replacements.
    let snapshot = runs.join(format!("{id}.{SNAPSHOT}"));
    let bindings = runs.join(format!("{id}.{BINDINGS}"));
    let frozen = read_if_there(&bindings).map_err(|error| (BINDINGS, error))?;
    let upgraded_bindings =
        upgrade_toml(frozen.as_deref(), upgrade_bindings).map_err(|error| (BINDINGS, error))?;
    let relay = read_if_there(&snapshot).map_err(|error| (SNAPSHOT, error))?;
    let frozen = upgraded_bindings
        .as_deref()
        .or(frozen.as_deref())
        .and_then(|text| toml::from_str::<crate::BindingsSnapshot>(text).ok());
    let upgraded_relay = upgrade_toml(relay.as_deref(), |text| {
        document_migrate::upgrade_text(text, DocumentKind::Relay, |node, seat, agent| {
            frozen
                .as_ref()?
                .bindings
                .iter()
                .find(|binding| {
                    binding.step_id == node && binding.seat_id == seat && binding.agent == agent
                })?
                .agent_definition()
                .ok()
                .flatten()
        })
    })
    .map_err(|error| (SNAPSHOT, error))?;
    let text =
        fault::text(ledger).map_err(|error| (LEDGER, Refused::unreadable(ledger, &error)))?;
    let upgraded_ledger = upgrade_ledger(&text).map_err(|error| (LEDGER, error))?;
    // No file of a run changes when its ledger cannot be read: a last line
    // without its end may be cut short, and rewriting it would hide that.
    let unread = if upgraded_ledger.is_some() {
        Fault::cut(text.as_bytes())
    } else if upgraded_relay.is_some() || upgraded_bindings.is_some() {
        crate::ledger::parse(text.as_bytes(), id).err()
    } else {
        None
    };
    if let Some(fault) = unread {
        let detail = format!("{fault:?}");
        return Err((LEDGER, Refused { fault, detail }));
    }
    for (path, ending, contents) in [
        (snapshot.as_path(), SNAPSHOT, upgraded_relay),
        (bindings.as_path(), BINDINGS, upgraded_bindings),
        (ledger, LEDGER, upgraded_ledger),
    ] {
        if let Some(contents) = contents {
            replace_private(path, &contents)
                .map_err(|error| (ending, Refused::unreadable(path, &error)))?;
        }
    }
    Ok(())
}

fn read_if_there(path: &Path) -> Result<Option<String>, Refused> {
    match fault::text(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Refused::unreadable(path, &error)),
    }
}

fn upgrade_toml(
    text: Option<&str>,
    upgrade: impl FnOnce(&str) -> Result<Option<String>, crate::Error>,
) -> Result<Option<String>, Refused> {
    let Some(text) = text else {
        return Ok(None);
    };
    upgrade(text).map_err(|error| Refused {
        fault: Fault::toml(text, &error.code),
        detail: error.to_string(),
    })
}

fn upgrade_bindings(text: &str) -> Result<Option<String>, crate::Error> {
    use toml_edit::{Item, value};
    let error = |error: &dyn std::fmt::Display| {
        crate::Error::new("invalid_definition_source", error.to_string())
    };
    let mut document: toml_edit::DocumentMut = text.parse().map_err(|cause| error(&cause))?;
    if text.contains("runId") {
        document_migrate::rename_camel_keys(&mut document)?;
    }
    let schema = document.get("schema").and_then(Item::as_integer);
    if schema == Some(3) {
        crate::write::table_arrays(&mut document, &["binding"]);
        if let Some(bindings) = document
            .get_mut("binding")
            .and_then(Item::as_array_of_tables_mut)
        {
            for binding in bindings.iter_mut() {
                let id = binding
                    .get("agent_id")
                    .and_then(Item::as_str)
                    .unwrap_or_default()
                    .to_owned();
                if let Some(path) = binding.remove("card_path") {
                    binding.insert("agent_path", path);
                }
                let source = binding.remove("card_toml");
                let digest = binding.remove("card_sha256");
                if let Some(source) = source
                    .as_ref()
                    .and_then(Item::as_str)
                    .filter(|s| !s.is_empty())
                {
                    if digest.as_ref().and_then(Item::as_str)
                        != Some(&crate::run_bindings::hash(source))
                    {
                        return Err(crate::Error::new(
                            "saved_agent_snapshot_invalid",
                            format!("frozen role {id:?} failed its integrity check"),
                        ));
                    }
                    let agent = crate::agents_migration::agent_from_role(&id, source)?;
                    let raw = crate::agents::encode_agent(&agent)?;
                    binding.insert("agent_sha256", value(crate::run_bindings::hash(&raw)));
                    binding.insert("agent_toml", value(raw));
                }
            }
        }
    }
    if matches!(schema, Some(3 | 4)) {
        crate::write::table_arrays(&mut document, &["binding"]);
        if let Some(bindings) = document
            .get_mut("binding")
            .and_then(Item::as_array_of_tables_mut)
        {
            for binding in bindings.iter_mut() {
                document_migrate::rename_field(binding, "slot_id", "seat_id")?;
                document_migrate::rename_field(binding, "agent_id", "agent")?;
            }
        }
    }
    if matches!(schema, Some(3..=5)) {
        crate::write::table_arrays(&mut document, &["binding"]);
        if let Some(bindings) = document
            .get_mut("binding")
            .and_then(Item::as_array_of_tables_mut)
        {
            for binding in bindings.iter_mut() {
                document_migrate::rename_field(binding, "node_id", "step_id")?;
            }
        }
        document["schema"] = value(i64::from(crate::run_bindings::BINDINGS_SCHEMA));
    }
    if matches!(schema, Some(3..=6)) {
        for field in ["id", "slug", "rev"] {
            document_migrate::rename_field(
                document.as_table_mut(),
                &format!("mission_{field}"),
                &format!("relay_{field}"),
            )?;
        }
        document["schema"] = value(i64::from(crate::run_bindings::BINDINGS_SCHEMA));
    }
    let updated = document.to_string();
    if updated == text {
        return Ok(None);
    }
    toml::from_str::<crate::BindingsSnapshot>(&updated).map_err(|cause| error(&cause))?;
    Ok(Some(updated))
}

/// Upgrade a ledger written before `LEDGER_SCHEMA`, and say that it is now
/// that schema. A ledger at the schema is left as it is; a newer one, which a
/// later build wrote, is refused rather than rewritten.
fn upgrade_ledger(text: &str) -> Result<Option<String>, Refused> {
    let parsed = |i: usize, line: &str| {
        serde_json::from_str::<Map<String, Value>>(line).map_err(|error| Refused {
            fault: Fault::json(i + 1, &error),
            detail: format!("line {}: {error}", i + 1),
        })
    };
    let refused = |i: usize, kind: Kind, detail: String| Refused {
        fault: Fault {
            place: (i + 1, 0),
            kind,
        },
        detail: format!("line {}: {detail}", i + 1),
    };
    let first = text.lines().next().map(|line| parsed(0, line));
    let schema = first
        .transpose()?
        .and_then(|first| first.get("schema").and_then(Value::as_u64))
        .unwrap_or(1);
    crate::ledger::readable(schema).map_err(|error| refused(0, Kind::Newer, error.message))?;
    if schema == LEDGER_SCHEMA {
        return Ok(None);
    }
    let mut out = String::with_capacity(text.len());
    for (i, line) in text.lines().enumerate() {
        let mut event = parsed(i, line)?;
        if i == 0 {
            // Said even when nothing else changes, so the ledger is not
            // walked again on every open.
            event.insert("schema".into(), Value::from(LEDGER_SCHEMA));
        }
        let event = upgrade_event(event);
        out.push_str(&event.map_err(|error| {
            let kind = match error.kind() {
                NO_ISSUE => Kind::Issue,
                _ => Kind::Upgrade,
            };
            refused(i, kind, error.to_string())
        })?);
        out.push('\n');
    }
    Ok(Some(out))
}

fn upgrade_event(mut event: Map<String, Value>) -> io::Result<String> {
    let legacy_wire = event.contains_key("runId");
    rename(&mut event)?;
    let started = event.get("type").and_then(Value::as_str) == Some("run_started");
    if let Some(Value::Object(data)) = event.get_mut("data") {
        if started {
            rename(data)?;
        }
        migrate_session(data);
        if let Some(Value::Array(dispatches)) = data.get_mut("openDispatches") {
            for dispatch in dispatches.iter_mut().filter_map(Value::as_object_mut) {
                migrate_session(dispatch);
            }
        }
    }
    let mut event = Value::Object(event);
    if legacy_wire {
        rename_json_keys(&mut event)?;
    }
    rename_step_event(&mut event)?;
    rename_seat_event(&mut event, "type")?;
    rename_card_event(&mut event, "type")?;
    rename_relay_words(&mut event, "type")?;
    rename_codes(&mut event);
    rename_fields(&mut event)?;
    rename_user_words(&mut event);
    rename_changed_flag(&mut event);
    rename_wire_words(&mut event)?;
    Ok(serde_json::to_string(&event)?)
}

/// Rewrite the recorded graph identities while keeping user-authored text,
/// stable identifiers and named input and output ports intact.
pub(crate) fn rename_card_event(event: &mut Value, kind_field: &str) -> io::Result<bool> {
    let Some(event) = event.as_object_mut() else {
        return Ok(false);
    };
    let mut changed = rename_json_field(event, "node_id", "card_id")?;
    let kind = event.get(kind_field).and_then(Value::as_str).unwrap_or("");
    let new_kind = match kind {
        "node_started" => "card_started",
        "node_output" => "card_output",
        "node_output_pending" => "card_output_pending",
        "node_waiting" => "card_waiting",
        kind => kind,
    };
    let identity = match new_kind {
        "seat_dispatch" | "seat_result" | "adapter_send" | "pick_started" => "step_id",
        _ => "card_id",
    };
    if kind != new_kind {
        let new_kind = new_kind.to_owned();
        event.insert(kind_field.into(), Value::String(new_kind));
        changed = true;
    }
    if let Some(data) = event.get_mut("data") {
        changed |= rename_card_data(data, identity)?;
    }
    Ok(changed)
}

pub(crate) fn rename_dispatch_environment(dispatch: &mut Map<String, Value>) -> io::Result<bool> {
    let mut changed = rename_json_field(dispatch, "node_id", "step_id")?;
    changed |= rename_json_field(dispatch, "place", "environment")?;
    if let Some(turn) = dispatch.get_mut("turn").and_then(Value::as_object_mut) {
        changed |= rename_json_field(turn, "node_id", "step_id")?;
    }
    Ok(changed)
}

fn rename_card_data(value: &mut Value, identity: &str) -> io::Result<bool> {
    let mut changed = false;
    match value {
        Value::Array(items) => {
            for item in items {
                changed |= rename_card_data(item, identity)?;
            }
        }
        Value::Object(fields) => {
            for (old, new) in [
                ("node_id", identity),
                ("node_kind", "card_kind"),
                ("from_node_id", "from_card_id"),
                ("blocked_node_id", "blocked_card_id"),
                ("source_node_id", "source_card_id"),
                ("redispatch_node_id", "redispatch_step_id"),
                ("folder_node", "folder_step_id"),
                ("waiting_nodes", "waiting_cards"),
                ("place", "environment"),
            ] {
                changed |= rename_json_field(fields, old, new)?;
            }
            for (field, old, new) in [
                ("state", "waiting_for_device", "waiting_for_environment"),
                ("code", "reachable_node_starved", "reachable_card_starved"),
            ] {
                if let Some(value) = fields.get_mut(field)
                    && *value == old
                {
                    *value = Value::String(new.into());
                    changed = true;
                }
            }
            for (field, nested) in fields {
                // Named inputs and ports are dictionaries selected by the
                // relay author. Neither their keys nor their payloads are
                // graph identifiers.
                if matches!(field.as_str(), "inputs" | "outputs") && nested.is_object() {
                    continue;
                }
                let identity = match field.as_str() {
                    "open_dispatches" | "pending_output" | "pick" | "picks" | "turn" => "step_id",
                    _ => "card_id",
                };
                changed |= rename_card_data(nested, identity)?;
            }
        }
        _ => {}
    }
    Ok(changed)
}

fn rename_json_field(fields: &mut Map<String, Value>, old: &str, new: &str) -> io::Result<bool> {
    let Some(previous) = fields.remove(old) else {
        return Ok(false);
    };
    if fields.contains_key(new) {
        return Err(invalid(&format!("both {old} and {new} are present")));
    }
    fields.insert(new.into(), previous);
    Ok(true)
}

pub(crate) fn rename_seat_event(event: &mut Value, kind: &str) -> io::Result<bool> {
    let Some(event) = event.as_object_mut() else {
        return Ok(false);
    };
    let mut changed = rename_seat_fields(event)?;
    if let Some(field) = event.get_mut(kind) {
        let updated = match field.as_str() {
            Some("slot_dispatch") => Some("seat_dispatch"),
            Some("slot_result") => Some("seat_result"),
            _ => None,
        };
        if let Some(updated) = updated {
            *field = Value::String(updated.into());
            changed = true;
        }
    }
    let Some(data) = event.get_mut("data").and_then(Value::as_object_mut) else {
        return Ok(changed);
    };
    changed |= rename_seat_fields(data)?;
    if let Some(lead) = data.get_mut("lead").and_then(Value::as_object_mut) {
        changed |= rename_seat_fields(lead)?;
    }
    for field in ["workers", "open_dispatches"] {
        if let Some(entries) = data.get_mut(field).and_then(Value::as_array_mut) {
            for entry in entries.iter_mut().filter_map(Value::as_object_mut) {
                changed |= rename_seat_fields(entry)?;
            }
        }
    }
    Ok(changed)
}

pub(crate) fn rename_seat_fields(fields: &mut Map<String, Value>) -> io::Result<bool> {
    let mut changed = false;
    for (old, new) in [
        ("slot_id", "seat_id"),
        ("agent_id", "agent"),
        ("controller_slot", "lead_seat"),
        ("controller_seat", "lead_seat"),
        ("controller", "lead"),
    ] {
        if let Some(previous) = fields.remove(old) {
            if fields.contains_key(new) {
                return Err(invalid(&format!("both {old} and {new} are present")));
            }
            fields.insert(new.into(), previous);
            changed = true;
        }
    }
    Ok(changed)
}

/// The words settled when missions became relays: the relay's id, slug,
/// revision and title, a limit warning about the whole relay, a judge as a
/// gate kind and a limit's attempts. Ids, inputs, outputs and prose stay.
pub(crate) fn rename_relay_words(event: &mut Value, kind_field: &str) -> io::Result<bool> {
    let Some(event) = event.as_object_mut() else {
        return Ok(false);
    };
    let mut changed = false;
    for field in ["id", "rev"] {
        changed |= rename_json_field(
            event,
            &format!("mission_{field}"),
            &format!("relay_{field}"),
        )?;
    }
    let kind = event
        .get(kind_field)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let Some(data) = event.get_mut("data").and_then(Value::as_object_mut) else {
        return Ok(changed);
    };
    for field in ["id", "slug", "rev", "title"] {
        changed |= rename_json_field(data, &format!("mission_{field}"), &format!("relay_{field}"))?;
    }
    if data.get("mission").is_some_and(Value::is_boolean) {
        changed |= rename_json_field(data, "mission", "relay")?;
    }
    if kind == "gate_kind_result" {
        changed |= swap_kind(data, "step", "judge");
    }
    for field in ["grant", "limit"] {
        if let Some(limit) = data.get_mut(field).and_then(Value::as_object_mut) {
            changed |= swap_kind(limit, "rounds", "attempts");
        }
    }
    changed |= rename_judge(&mut *data)?;
    Ok(changed)
}

/// Applies `apply` to every object an event records, the event first, and
/// whether any changed. What a run was given or made (`inputs`, `outputs`,
/// `payload`) is left as it was written.
fn each_recorded_object(
    value: &mut Value,
    apply: &mut impl FnMut(&mut Map<String, Value>) -> bool,
) -> bool {
    match value {
        Value::Object(fields) => {
            let mut changed = apply(fields);
            for (key, value) in fields.iter_mut() {
                if !["inputs", "outputs", "payload"].contains(&key.as_str()) {
                    changed |= each_recorded_object(value, apply);
                }
            }
            changed
        }
        Value::Array(items) => items.iter_mut().fold(false, |changed, item| {
            each_recorded_object(item, apply) | changed
        }),
        _ => false,
    }
}

/// Sets `value` to its new name where `renames` has its old one.
fn swap(value: &mut Value, renames: &[(&str, &str)]) -> bool {
    let Some((_, new)) = value
        .as_str()
        .and_then(|old| renames.iter().find(|(from, _)| *from == old))
    else {
        return false;
    };
    *value = Value::String((*new).to_owned());
    true
}

/// Renamed codes, wherever a recorded event carries one as its `code`: a
/// saved agent was a persona until ahjo-biq.38.3, and the input card's
/// channel was the human channel until ahjo-biq.38.9.
const CODES: [(&str, &str); 5] = [
    ("retired_persona", "archived_saved_agent"),
    ("unavailable_persona", "unavailable_saved_agent"),
    ("persona_snapshot_invalid", "saved_agent_snapshot_invalid"),
    ("invalid_human_channel", "invalid_user_channel"),
    ("unsupported_human_channel", "unsupported_user_channel"),
];

fn rename_codes(event: &mut Value) -> bool {
    each_recorded_object(event, &mut |fields| {
        fields
            .get_mut("code")
            .is_some_and(|code| swap(code, &CODES))
    })
}

/// Renamed fields, wherever a recorded object holds one whose value has a
/// field that says it is the one meant: (old, new, that field). A routed
/// input's gate response is its reason since ahjo-biq.38.10.
const FIELDS: [(&str, &str, &str); 1] = [("response", "reason", "decided_by")];

fn rename_fields(event: &mut Value) -> io::Result<bool> {
    let mut refused = None;
    let changed = each_recorded_object(event, &mut |fields| {
        let mut changed = false;
        for (old, new, holds) in FIELDS {
            if fields
                .get(old)
                .is_some_and(|value| value.get(holds).is_some())
            {
                match rename_json_field(fields, old, new) {
                    Ok(renamed) => changed |= renamed,
                    Err(error) => refused = Some(error),
                }
            }
        }
        changed
    });
    refused.map_or(Ok(changed), Err)
}

/// Fields that name who acted.
fn names_an_actor(key: &str) -> bool {
    matches!(key, "actor" | "author" | "by") || key.ends_with("_by")
}

/// The user's gate events said human until ahjo-biq.38.9.
const USER_EVENTS: [(&str, &str); 2] = [
    ("human_input_requested", "user_input_requested"),
    ("human_verdict_recorded", "user_verdict_recorded"),
];

/// A wire was recorded as an edge, and the seat that typed a user's
/// decision as `relayed_by`, until ahjo-b5j.5.
fn rename_wire_words(event: &mut Value) -> io::Result<bool> {
    let mut refused = None;
    let changed = each_recorded_object(event, &mut |fields| {
        let mut changed = false;
        for (old, new) in [
            ("edge_id", "wire_id"),
            ("routed_edges", "routed_wires"),
            ("relayed_by", "seat_id"),
        ] {
            match rename_json_field(fields, old, new) {
                Ok(renamed) => changed |= renamed,
                Err(error) => refused = Some(error),
            }
        }
        changed
    });
    refused.map_or(Ok(changed), Err)
}

/// What a run blocked by a folder conflict was told to pass to `ahjo run
/// show` for every changed path: `--changed-paths` in a build of
/// 2026-12-01, `--changed` since (ahjo-0je).
fn rename_changed_flag(event: &mut Value) -> bool {
    const OLD: &str = " --changed-paths` lists all of them)";
    const NEW: &str = " --changed` lists all of them)";
    if event.get("type").and_then(Value::as_str) != Some("run_blocked") {
        return false;
    }
    match event.pointer_mut("/data/reason") {
        Some(Value::String(reason)) if reason.contains(OLD) => {
            *reason = reason.replace(OLD, NEW);
            true
        }
        _ => false,
    }
}

/// The words settled on 2026-12-01 (ahjo-biq.38.7 and .9): the user,
/// recorded as `human:<name>` before, is `user`; the gate kind `human` is
/// `user`; the user's gate events say user; and an abort records no reason
/// it was not given (it was "operator abort", then "user abort").
fn rename_user_words(event: &mut Value) -> bool {
    let canceled = event.get("type").and_then(Value::as_str) == Some("run_canceled");
    let typed = event
        .get_mut("type")
        .is_some_and(|kind| swap(kind, &USER_EVENTS));
    let mut changed = each_recorded_object(event, &mut name_the_user) | typed;
    if canceled
        && let Some(reason) = event.pointer_mut("/data/reason")
        && matches!(reason.as_str(), Some("operator abort" | "user abort"))
    {
        *reason = Value::String(String::new());
        changed = true;
    }
    changed
}

/// One object's fields that named the user or their gate kind as human.
fn name_the_user(fields: &mut Map<String, Value>) -> bool {
    let mut changed = false;
    for field in ["per_kind", "kind_result_seqs", "code_per_kind"] {
        if let Some(kinds) = fields.get_mut(field).and_then(Value::as_object_mut)
            && let Some(previous) = kinds.remove("human")
        {
            kinds.insert("user".into(), previous);
            changed = true;
        }
    }
    for (key, value) in fields.iter_mut() {
        if names_an_actor(key)
            && value
                .as_str()
                .is_some_and(crate::document_migrate::is_old_user)
        {
            *value = Value::String(ahjo_relay_model::USER.into());
            changed = true;
        } else if key == "kind" && value == "human" {
            *value = Value::String("user".into());
            changed = true;
        } else if key == "kinds"
            && let Value::Array(kinds) = value
        {
            for kind in kinds.iter_mut().filter(|kind| *kind == "human") {
                *kind = Value::String("user".into());
                changed = true;
            }
        }
    }
    changed
}

/// Sets `kind` to `new` where it is `old`; whether it did.
fn swap_kind(fields: &mut Map<String, Value>, old: &str, new: &str) -> bool {
    match fields.get_mut("kind") {
        Some(kind) if kind == old => {
            *kind = Value::String(new.into());
            true
        }
        _ => false,
    }
}

/// A judge was the gate kind `step`: in evidence, wherever it is carried,
/// and as a key of the per-kind maps.
fn rename_judge(fields: &mut Map<String, Value>) -> io::Result<bool> {
    let mut changed = false;
    for field in ["per_kind", "kind_result_seqs", "code_per_kind"] {
        if let Some(kinds) = fields.get_mut(field).and_then(Value::as_object_mut)
            && kinds.contains_key("step")
        {
            changed |= rename_json_field(kinds, "step", "judge")?;
        }
    }
    for (field, value) in fields.iter_mut() {
        match value {
            Value::Array(items) if field == "evidence" => {
                for item in items.iter_mut().filter_map(Value::as_object_mut) {
                    changed |= swap_kind(item, "step", "judge");
                }
            }
            Value::Array(items) => {
                for item in items.iter_mut().filter_map(Value::as_object_mut) {
                    changed |= rename_judge(item)?;
                }
            }
            Value::Object(nested) if !matches!(field.as_str(), "inputs" | "outputs") => {
                changed |= rename_judge(nested)?;
            }
            _ => {}
        }
    }
    Ok(changed)
}

/// Change only protocol fields, keeping IDs, inputs, outputs and prose exactly
/// as the recorded run wrote them.
fn rename_step_event(event: &mut Value) -> io::Result<bool> {
    let kind = event
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let Some(data) = event.get_mut("data").and_then(Value::as_object_mut) else {
        return Ok(false);
    };
    let mut changed = false;
    if kind == "run_started"
        && let Some(step) = data.remove("formation_id")
    {
        if data.contains_key("step_id") {
            return Err(invalid("run_started has both formation_id and step_id"));
        }
        data.insert("step_id".into(), step);
        changed = true;
    }
    if kind == "node_started"
        && data
            .get("node_kind")
            .is_some_and(|value| value == "formation")
    {
        data.insert("node_kind".into(), Value::String("step".into()));
        changed = true;
    }
    if kind == "gate_kind_result" && data.get("kind").is_some_and(|value| value == "formation") {
        data.insert("kind".into(), Value::String("step".into()));
        changed = true;
    }
    if matches!(
        kind.as_str(),
        "gate_kind_result" | "gate_verdict" | "human_input_requested"
    ) {
        changed |= rename_evidence(data.get_mut("evidence"));
        for field in ["kind_result_seqs", "per_kind"] {
            if let Some(kinds) = data.get_mut(field).and_then(Value::as_object_mut)
                && let Some(previous) = kinds.remove("formation")
            {
                if kinds.contains_key("step") {
                    return Err(invalid(&format!("{field} has both formation and step")));
                }
                kinds.insert("step".into(), previous);
                changed = true;
            }
        }
        if let Some(recommendation) = data
            .get_mut("pick")
            .and_then(Value::as_object_mut)
            .and_then(|pick| pick.get_mut("recommendation"))
            .and_then(Value::as_object_mut)
        {
            changed |= rename_evidence(recommendation.get_mut("evidence"));
        }
    }
    Ok(changed)
}

fn rename_evidence(evidence: Option<&mut Value>) -> bool {
    let Some(items) = evidence.and_then(Value::as_array_mut) else {
        return false;
    };
    let mut changed = false;
    for item in items.iter_mut().filter_map(Value::as_object_mut) {
        if item.get("kind").is_some_and(|value| value == "formation") {
            item.insert("kind".into(), Value::String("step".into()));
            changed = true;
        }
    }
    changed
}

/// Upgrade a protocol JSON object, retaining dictionary keys that name
/// ports or input values. The record types read the result strictly.
pub(crate) fn rename_json_keys(value: &mut Value) -> io::Result<bool> {
    fn rename(value: &mut Value, dictionary: bool) -> io::Result<bool> {
        let mut changed = false;
        match value {
            Value::Array(items) => {
                for item in items {
                    changed |= rename(item, false)?;
                }
            }
            Value::Object(fields) => {
                // Keep the order of untouched fields and reject a collision
                // rather than dropping one of the original values.
                let original = std::mem::take(fields);
                for (key, mut value) in original {
                    let updated = if dictionary
                        || !key.starts_with(|c: char| c.is_ascii_lowercase())
                        || !key.bytes().any(|b| b.is_ascii_uppercase())
                    {
                        key.clone()
                    } else {
                        let mut snake = String::with_capacity(key.len() + 2);
                        for c in key.chars() {
                            if c.is_ascii_uppercase() {
                                snake.push('_');
                                snake.push(c.to_ascii_lowercase());
                            } else {
                                snake.push(c);
                            }
                        }
                        snake
                    };
                    changed |= updated != key;
                    if !dictionary && key == "trigger" && value == "whenSpent" {
                        value = Value::String("when_spent".into());
                        changed = true;
                    }
                    let dynamic = !dictionary
                        && matches!(key.as_str(), "outputs" | "inputs")
                        && value.is_object();
                    changed |= rename(&mut value, dynamic)?;
                    if fields.insert(updated.clone(), value).is_some() {
                        return Err(invalid(&format!("more than one key maps to {updated:?}")));
                    }
                }
            }
            _ => (),
        }
        Ok(changed)
    }

    rename(value, false)
}

pub(crate) fn replace_private(path: &Path, out: &str) -> io::Result<()> {
    let mut name = path.as_os_str().to_owned();
    name.push(".migrating");
    let temporary = PathBuf::from(name);
    // A temporary left by a crash is replaced, never reused with its mode.
    match fs::remove_file(&temporary) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Private, as the ledger was created (ledger.rs).
        options.mode(0o600);
    }
    let mut file = options.open(&temporary)?;
    file.write_all(out.as_bytes())?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, path)?;
    #[cfg(unix)]
    fs::File::open(path.parent().unwrap_or(Path::new(".")))?.sync_all()?;
    Ok(())
}

/// The kind of the error of an event whose issue names none.
const NO_ISSUE: io::ErrorKind = io::ErrorKind::InvalidInput;

/// Canonicalize a tracked issue without touching arbitrary event data.
fn rename(object: &mut Map<String, Value>) -> io::Result<bool> {
    let old = object.remove("work");
    let renamed = old.is_some();
    if old.is_some() && object.contains_key("issue") {
        return Err(invalid("both work and issue are present"));
    }
    let Some(value) = old.or_else(|| object.remove("issue")) else {
        return Ok(false);
    };
    let issue = value
        .as_str()
        .ok_or_else(|| invalid("issue is not a string"))?;
    let canonical = if issue.is_empty() {
        String::new()
    } else {
        ahjo_issue_ref::parse_resolved(issue)
            .map_err(|e| io::Error::new(NO_ISSUE, e.to_string()))?
            .to_string()
    };
    let changed = canonical != issue || renamed;
    object.insert("issue".into(), Value::String(canonical));
    Ok(changed)
}

fn migrate_session(data: &mut Map<String, Value>) -> bool {
    let dispatch = data.remove("sessionStem").is_some();
    let Some(reference) = data.remove("sessionRef") else {
        return dispatch;
    };
    if let Some(name) = reference
        .as_str()
        .and_then(|value| value.strip_prefix("terminal:"))
    {
        if dispatch {
            data.entry("session")
                .or_insert_with(|| Value::String(name.into()));
        }
        data.entry("session_ref").or_insert(reference);
    }
    // Old lab references carried a slot or role id, with no session name
    // to recover from the reference.
    true
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_owned())
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// A chat can read why, so it says where the file is broken and never
    /// what stands there, nor where the runs are (ahjo-cr70).
    #[test]
    fn a_refused_run_names_its_file_and_not_what_is_in_it() {
        let dir = std::env::temp_dir().join(format!("ahjo-cr70-{}", std::process::id()));
        let started = "{\"type\":\"run_started\"}\n";
        let broken = "schema = 9\ntitle = \"a\"\nkey sk-secret here\n";
        for (ending, ledger, place) in [
            (
                "snapshot.toml",
                started.to_owned(),
                "line 3, column 5: not valid TOML",
            ),
            (
                "bindings.toml",
                started.to_owned(),
                "line 3, column 5: not valid TOML",
            ),
            (
                "ndjson",
                format!("{started}{{\"actor\": sk-secret}}\n{started}"),
                "line 2, column 11: not valid JSON",
            ),
            (
                "ndjson",
                format!("{started}\"sk-secret\"\n"),
                "line 2, column 11: a field is missing or has the wrong type",
            ),
        ] {
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("run_a.ndjson"), ledger).unwrap();
            if ending != "ndjson" {
                fs::write(dir.join(format!("run_a.{ending}")), broken).unwrap();
            }
            let refused = migrate(&dir).unwrap();
            fs::remove_dir_all(&dir).unwrap();
            assert_eq!(
                refused["run_a"],
                format!(
                    "run_a.{ending}, {place}. Repair it, or move the run's files (run_a.*) out \
                     of the relays' runs folder, then restart the node"
                )
            );
        }
    }

    /// An old ledger whose last line has no end is not made whole by its
    /// upgrade: it is refused, and stays as it is.
    #[test]
    fn an_old_ledger_with_an_unended_line_is_refused_as_it_is() {
        let dir = ahjo_testkit::fresh_dir("ledger-unended");
        let ledger = dir.join("run_old.ndjson");
        let text = "{\"schema\":3,\"type\":\"run_started\"}";
        fs::write(&ledger, text).unwrap();
        let refused = migrate(&dir).unwrap();
        let told = "run_old.ndjson, line 1, column 34: cut off before its end.";
        assert!(refused["run_old"].starts_with(told), "{refused:?}");
        assert_eq!(fs::read_to_string(&ledger).unwrap(), text);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Nor do the files beside a ledger that cannot be read change, though
    /// the ledger itself needs no upgrade.
    #[test]
    fn the_files_beside_an_unread_ledger_stay_as_they_are() {
        let dir = ahjo_testkit::fresh_dir("ledger-unread-bindings");
        let bindings = dir.join("run_a.bindings.toml");
        let old = "schema = 6\nrun_id = \"run_a\"\nmission_id = \"rly_a\"\nmission_slug = \"a\"\nmission_rev = 1\ninput_card_id = \"inp_a\"\n";
        let whole = format!(
            "{{\"schema\":{LEDGER_SCHEMA},\"ts\":\"t\",\"run_id\":\"run_a\",\"seq\":1,\"type\":\"run_started\",\"actor\":\"user\"}}\n"
        );
        for (ledger, stays) in [(format!("{whole}{{\"seq\""), true), (whole, false)] {
            fs::write(&bindings, old).unwrap();
            fs::write(dir.join("run_a.ndjson"), ledger).unwrap();
            let refused = migrate(&dir).unwrap();
            assert_eq!(refused.contains_key("run_a"), stays, "{refused:?}");
            assert_eq!(fs::read_to_string(&bindings).unwrap() == old, stays);
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Opening a named pipe waits for a writer: it is refused unopened.
    #[test]
    fn a_named_pipe_is_refused_and_not_waited_for() {
        let dir = ahjo_testkit::fresh_dir("ledger-pipe");
        fs::write(dir.join("run_b.ndjson"), "{\"type\":\"run_started\"}\n").unwrap();
        for name in ["run_a.ndjson", "run_b.snapshot.toml"] {
            let made = std::process::Command::new("mkfifo")
                .arg(dir.join(name))
                .status();
            assert!(made.unwrap().success());
        }
        let (tell, told) = std::sync::mpsc::channel();
        let runs = dir.clone();
        std::thread::spawn(move || tell.send(migrate(&runs).unwrap()));
        let refused = told
            .recv_timeout(ahjo_testkit::timeout(std::time::Duration::from_secs(10)))
            .expect("the migration does not wait for the pipe");
        assert_eq!(
            refused["run_a"],
            "run_a.ndjson: not a file. Move the run's files (run_a.*) out of the relays' runs \
             folder, then restart the node"
        );
        assert!(refused["run_b"].starts_with("run_b.snapshot.toml: not a file."));
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A migrated ledger stays private, even when the ledger was readable
    /// by others and a crash left a readable temporary behind.
    #[test]
    fn a_migrated_ledger_is_private() {
        let dir = std::env::temp_dir().join(format!("ahjo-180-mode-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let ledger = dir.join("run_a.ndjson");
        fs::write(&ledger, "{\"type\":\"run_started\",\"issue\":\"o/r#1\"}\n").unwrap();
        let stale = dir.join("run_a.ndjson.migrating");
        fs::write(&stale, "torn").unwrap();
        for path in [&ledger, &stale] {
            fs::set_permissions(path, fs::Permissions::from_mode(0o644)).unwrap();
        }

        assert!(migrate(&dir).unwrap().is_empty());
        let mode = fs::metadata(&ledger).unwrap().permissions().mode() & 0o777;
        let text = fs::read_to_string(&ledger).unwrap();
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(mode, 0o600);
        assert_eq!(
            text,
            format!(
                "{{\"type\":\"run_started\",\"schema\":{LEDGER_SCHEMA},\"issue\":\"gh:o/r#1\"}}\n"
            )
        );
        assert!(!stale.exists());
    }
    #[test]
    fn formation_ledger_fields_upgrade_without_changing_authored_values() {
        let original = concat!(
            r#"{"type":"run_started","data":{"formation_id":"fmn_keep","inputs":{"formation_id":"formation","note":"formation"},"reason":"formation"}}"#,
            "\n",
            r#"{"type":"node_started","node_id":"fmn_keep","data":{"node_kind":"formation","brief":{"goal":"formation"}}}"#,
            "\n",
            r#"{"type":"gate_kind_result","data":{"kind":"formation","evidence":[{"kind":"formation","text":"formation"}]}}"#,
            "\n",
            r#"{"type":"human_input_requested","data":{"kind_result_seqs":{"formation":4},"per_kind":{"formation":"pass"},"pick":{"recommendation":{"evidence":[{"kind":"formation","text":"formation"}]}}}}"#,
            "\n",
        );
        let updated = upgrade_ledger(original).unwrap().unwrap();
        let events: Vec<Value> = updated
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(events[0]["data"]["step_id"], "fmn_keep");
        assert_eq!(events[0]["data"]["inputs"]["formation_id"], "formation");
        assert_eq!(events[0]["data"]["reason"], "formation");
        assert_eq!(events[1]["data"]["card_kind"], "step");
        assert_eq!(events[1]["data"]["brief"]["goal"], "formation");
        assert_eq!(events[2]["data"]["kind"], "judge");
        assert_eq!(events[2]["data"]["evidence"][0]["kind"], "judge");
        assert_eq!(events[2]["data"]["evidence"][0]["text"], "formation");
        assert_eq!(events[3]["data"]["kind_result_seqs"]["judge"], 4);
        assert_eq!(events[3]["data"]["per_kind"]["judge"], "pass");
        assert_eq!(
            events[3]["data"]["pick"]["recommendation"]["evidence"][0]["kind"],
            "judge"
        );
        assert_eq!(
            events[3]["data"]["pick"]["recommendation"]["evidence"][0]["text"],
            "formation"
        );
        assert!(upgrade_ledger(&updated).unwrap().is_none());
    }

    #[test]
    fn card_upgrade_keeps_machine_placement_and_authored_port_keys() {
        let original = concat!(
            r#"{"type":"slot_dispatch","node_id":"fmn_work","data":{"node_id":"fmn_work","slot_id":"old-seat","agent_id":"builder"}}"#,
            "\n",
            r#"{"type":"run_blocked","node_id":"fmn_work","data":{"blocked_node_id":"fmn_work","open_dispatches":[{"node_id":"fmn_work","place":"box/linux"}],"limit":{"node_id":"inp_first"},"pending_output":{"node_id":"fmn_work","output":{"outputs":{"node_id":{"text":"node_id","place":"stage"}}}}}}"#,
            "\n",
        );
        let migrated = upgrade_ledger(original).unwrap().unwrap();
        let mut events = migrated
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap());
        let dispatch = events.next().unwrap();
        assert_eq!(dispatch["type"], "seat_dispatch");
        assert_eq!(dispatch["card_id"], "fmn_work");
        assert_eq!(dispatch["data"]["step_id"], "fmn_work");
        assert_eq!(dispatch["data"]["seat_id"], "old-seat");
        assert_eq!(dispatch["data"]["agent"], "builder");
        let blocked = events.next().unwrap();
        assert_eq!(blocked["card_id"], "fmn_work");
        assert_eq!(blocked["data"]["blocked_card_id"], "fmn_work");
        assert_eq!(blocked["data"]["open_dispatches"][0]["step_id"], "fmn_work");
        assert_eq!(
            blocked["data"]["open_dispatches"][0]["environment"],
            "box/linux"
        );
        assert_eq!(blocked["data"]["limit"]["card_id"], "inp_first");
        assert_eq!(blocked["data"]["pending_output"]["step_id"], "fmn_work");
        assert_eq!(
            blocked["data"]["pending_output"]["output"]["outputs"]["node_id"]["place"],
            "stage"
        );
        assert!(upgrade_ledger(&migrated).unwrap().is_none());
    }

    #[test]
    fn tracked_issue_upgrade_is_idempotent_and_leaves_dynamic_maps_alone() {
        for issue in ["", "bead:n1:/srv/x#x-1", "gh:o/r#1"] {
            let line = serde_json::json!({"type":"run_started", "issue":issue,
                "data":{"issue":issue, "inputs":{"work":"keep", "issue":"keep"}}})
            .to_string();
            // Only the schema is said: the issue and the maps stay.
            let upgraded = upgrade_ledger(&line).unwrap().unwrap();
            let mut event: Value = serde_json::from_str(&upgraded).unwrap();
            assert_eq!(event["schema"], LEDGER_SCHEMA);
            event.as_object_mut().unwrap().remove("schema");
            assert_eq!(event, serde_json::from_str::<Value>(&line).unwrap());
            assert!(upgrade_ledger(&upgraded).unwrap().is_none());
        }
        let line = r#"{"type":"run_started","work":"o/r#1","data":{"work":"o/r#1","inputs":{"work":"keep"}}}"#;
        let migrated = upgrade_ledger(line).unwrap().unwrap();
        let event: Value = serde_json::from_str(&migrated).unwrap();
        assert_eq!(event["issue"], "gh:o/r#1");
        assert_eq!(event["data"]["issue"], "gh:o/r#1");
        assert_eq!(event["data"]["inputs"]["work"], "keep");
        assert!(upgrade_ledger(&migrated).unwrap().is_none());
    }

    #[test]
    fn mission_words_become_relay_words_and_authored_values_stay() {
        let original = concat!(
            r#"{"type":"run_started","mission_id":"msn_a","mission_rev":2,"data":{"mission_id":"msn_a","mission_slug":"a","mission_rev":2,"inputs":{"mission_id":"keep"}}}"#,
            "
",
            r#"{"type":"limit_warning","data":{"mission":true,"limit":{"kind":"rounds","card_id":"fmn_a"}}}"#,
            "
",
            r#"{"type":"seat_dispatch","data":{"controller_seat":"lead","workers":[{"seat_id":"w"}],"controller":{"seat_id":"l"}}}"#,
            "
",
            r#"{"type":"gate_verdict","data":{"evidence":[{"kind":"step","text":"step"}],"outputs":{"o":{"kind":"step"}}}}"#,
            "
",
        );
        let updated = upgrade_ledger(original).unwrap().unwrap();
        let events: Vec<Value> = updated
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(events[0]["relay_id"], "msn_a");
        assert_eq!(events[0]["relay_rev"], 2);
        assert_eq!(events[0]["data"]["relay_slug"], "a");
        assert_eq!(events[0]["data"]["inputs"]["mission_id"], "keep");
        assert_eq!(events[1]["data"]["relay"], true);
        assert_eq!(events[1]["data"]["limit"]["kind"], "attempts");
        assert_eq!(events[2]["data"]["lead_seat"], "lead");
        assert_eq!(events[2]["data"]["lead"]["seat_id"], "l");
        assert_eq!(events[3]["data"]["evidence"][0]["kind"], "judge");
        assert_eq!(events[3]["data"]["evidence"][0]["text"], "step");
        assert_eq!(events[3]["data"]["outputs"]["o"]["kind"], "step");
        assert!(events[0]["data"].get("mission_id").is_none());
        assert!(upgrade_ledger(&updated).unwrap().is_none());
    }

    #[test]
    fn persona_codes_become_saved_agent_codes() {
        let ledger = [
            r#"{"type":"error","card_id":"fmn_a","data":{"code":"persona_snapshot_invalid","detail":"persona_snapshot_invalid: kept as written"}}"#,
            r#"{"type":"run_blocked","card_id":"fmn_a","code":"unavailable_persona"}"#,
            r#"{"type":"admission_refused","data":{"findings":[{"code":"retired_persona","message":"m"}],"inputs":{"code":"retired_persona"}}}"#,
        ]
        .join("\n");
        let upgraded = upgrade_ledger(&ledger).unwrap().unwrap();
        let events: Vec<Value> = upgraded
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(events[0]["data"]["code"], "saved_agent_snapshot_invalid");
        assert_eq!(
            events[0]["data"]["detail"],
            "persona_snapshot_invalid: kept as written"
        );
        assert_eq!(events[1]["code"], "unavailable_saved_agent");
        assert_eq!(
            events[2]["data"]["findings"][0]["code"],
            "archived_saved_agent"
        );
        assert_eq!(events[2]["data"]["inputs"]["code"], "retired_persona");
        assert!(upgrade_ledger(&upgraded).unwrap().is_none());
    }

    #[test]
    fn the_user_and_their_gates_are_named_user_once() {
        let ledger = [
            r#"{"type":"run_started","actor":"human:ui","data":{"started_by":"human:ui","inputs":{"by":"human:ui"}}}"#,
            r#"{"type":"human_verdict_recorded","actor":"human:alice","data":{"decided_by":"human:ui","kinds":["code","human"],"per_kind":{"human":"pass"}}}"#,
            r#"{"type":"gate_evaluating","data":{"kind":"human","payload":{"kind":"human"}}}"#,
            r#"{"type":"run_canceled","actor":"human:ui","data":{"reason":"operator abort"}}"#,
            r#"{"type":"run_canceled","actor":"agent:ahjo","data":{"reason":"user abort"}}"#,
            r#"{"type":"run_canceled","actor":"agent:x","data":{"reason":"stop it"}}"#,
        ]
        .join("\n");
        let upgraded = upgrade_ledger(&ledger).unwrap().unwrap();
        let events: Vec<Value> = upgraded
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(events[0]["actor"], "user");
        assert_eq!(events[0]["data"]["started_by"], "user");
        assert_eq!(events[0]["data"]["inputs"]["by"], "human:ui");
        assert_eq!(events[1]["actor"], "user");
        assert_eq!(events[1]["data"]["decided_by"], "user");
        assert_eq!(
            events[1]["data"]["kinds"],
            serde_json::json!(["code", "user"])
        );
        assert_eq!(
            events[1]["data"]["per_kind"],
            serde_json::json!({"user": "pass"})
        );
        assert_eq!(events[2]["data"]["kind"], "user");
        assert_eq!(events[2]["data"]["payload"]["kind"], "human");
        assert_eq!(events[3]["data"]["reason"], "");
        assert_eq!(events[4]["data"]["reason"], "");
        assert_eq!(events[5]["data"]["reason"], "stop it");
        assert!(upgrade_ledger(&upgraded).unwrap().is_none());
    }

    #[test]
    fn the_users_gate_events_and_channel_codes_say_user_once() {
        let ledger = [
            r#"{"seq":1,"type":"run_blocked","data":{"code":"admission_failed","findings":[{"code":"unsupported_human_channel","card_id":"gate_review"},{"code":"invalid_human_channel"}],"inputs":{"code":"invalid_human_channel"}}}"#,
            r#"{"seq":2,"type":"human_input_requested","gate_id":"gate_review","data":{"payload":{"code":"unsupported_human_channel"}}}"#,
            r#"{"seq":3,"type":"human_verdict_recorded","gate_id":"gate_review","actor":"user","data":{"requested_seq":2,"verdict":"pass","reason":"human_verdict_recorded"}}"#,
        ]
        .join("\n");
        let upgraded = upgrade_ledger(&ledger).unwrap().unwrap();
        let events: Vec<Value> = upgraded
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let findings = &events[0]["data"]["findings"];
        assert_eq!(findings[0]["code"], "unsupported_user_channel");
        assert_eq!(findings[1]["code"], "invalid_user_channel");
        assert_eq!(events[0]["data"]["inputs"]["code"], "invalid_human_channel");
        assert_eq!(events[1]["type"], "user_input_requested");
        assert_eq!(
            events[1]["data"]["payload"]["code"],
            "unsupported_human_channel"
        );
        assert_eq!(events[2]["type"], "user_verdict_recorded");
        assert_eq!(events[2]["data"]["reason"], "human_verdict_recorded");
        assert!(upgrade_ledger(&upgraded).unwrap().is_none());
    }

    #[test]
    fn a_routed_inputs_gate_response_becomes_its_reason_once() {
        let approved = r#"{"gate_id":"gate_review","gate_attempt":2,"requested_seq":4,"decided_by":"user","text":"ship it","original_text":"v2","earlier":{"gate_id":"gate_review","gate_attempt":1,"requested_seq":2,"decided_by":"user","text":"close","original_text":"v1"}}"#;
        let ledger = [
            format!(
                r#"{{"seq":5,"type":"gate_verdict","gate_id":"gate_review","data":{{"route_port":"pass","reason":"fine","input_ref":{{"text":"v2","to_port_id":"in","response":{approved}}}}}}}"#
            ),
            format!(
                r#"{{"seq":6,"type":"card_started","card_id":"step_ship","data":{{"input_refs":[{{"text":"v2","response":{approved}}}],"inputs":{{"response":{approved}}}}}}}"#
            ),
            r#"{"seq":7,"type":"error","data":{"response":"a harness said this"}}"#.to_owned(),
        ]
        .join("\n");
        let upgraded = upgrade_ledger(&ledger).unwrap().unwrap();
        let events: Vec<Value> = upgraded
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        for input in [
            &events[0]["data"]["input_ref"],
            &events[1]["data"]["input_refs"][0],
        ] {
            assert!(input.get("response").is_none(), "{input}");
            let input: crate::RoutedInput = serde_json::from_value(input.clone()).unwrap();
            let reason = input.reason.unwrap();
            assert_eq!(
                (reason.decided_by.as_str(), reason.text.as_str()),
                ("user", "ship it")
            );
            assert_eq!(reason.earlier.unwrap().text, "close");
        }
        assert_eq!(events[0]["data"]["reason"], "fine");
        assert!(events[1]["data"]["inputs"]["response"].is_object());
        assert_eq!(events[2]["data"]["response"], "a harness said this");
        assert_eq!(events[0]["schema"], LEDGER_SCHEMA);
        assert!(upgrade_ledger(&upgraded).unwrap().is_none());
        // A ledger at today's schema is not walked again, and a later
        // build's ledger is refused, not rewritten.
        let current = ledger.replacen(
            "{\"seq\":5,",
            &format!("{{\"schema\":{LEDGER_SCHEMA},\"seq\":5,"),
            1,
        );
        assert!(upgrade_ledger(&current).unwrap().is_none());
        let newer = ledger.replacen(
            "{\"seq\":5,",
            &format!("{{\"schema\":{},\"seq\":5,", LEDGER_SCHEMA + 1),
            1,
        );
        let refused = upgrade_ledger(&newer).unwrap_err();
        assert!(
            refused.detail.contains("newer than this build"),
            "{refused:?}"
        );

        // A folder conflict's reason from 2026-12-01 names today's flag;
        // the same words anywhere else, such as a step's output, stay.
        let old =
            "the folder changed at 12 paths (`ahjo run show r1 --changed-paths` lists all of them)";
        let blocked = format!(
            "{{\"schema\":2,\"seq\":1,\"type\":\"run_blocked\",\"data\":{{\"reason\":\"{old}\"}}}}\n\
             {{\"seq\":2,\"type\":\"step_failed\",\"data\":{{\"reason\":\"{old}\"}}}}\n"
        );
        let upgraded = upgrade_ledger(&blocked).unwrap().unwrap();
        let events: Vec<Value> = upgraded
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(
            events[0]["data"]["reason"],
            "the folder changed at 12 paths (`ahjo run show r1 --changed` lists all of them)"
        );
        assert_eq!(events[1]["data"]["reason"], old);

        // A wire was an edge, and the seat that typed a user's decision
        // was `relayed_by`, until ahjo-b5j.5.
        let edged = "{\"schema\":3,\"seq\":1,\"type\":\"card_started\",\"data\":{\"input_refs\":[{\"edge_id\":\"w1\"}]}}\n\
             {\"seq\":2,\"type\":\"gate_verdict\",\"data\":{\"routed_edges\":[\"w1\"]}}\n\
             {\"seq\":3,\"type\":\"user_verdict_recorded\",\"data\":{\"relayed_by\":\"seat_lead\",\"actor\":\"user\"}}\n";
        let upgraded = upgrade_ledger(edged).unwrap().unwrap();
        let events: Vec<Value> = upgraded
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(events[0]["schema"], LEDGER_SCHEMA);
        assert_eq!(events[0]["data"]["input_refs"][0]["wire_id"], "w1");
        assert_eq!(events[1]["data"]["routed_wires"][0], "w1");
        assert_eq!(events[2]["data"]["seat_id"], "seat_lead");
        assert!(!upgraded.contains("edge") && !upgraded.contains("relayed_by"));

        let both = format!(
            r#"{{"type":"gate_verdict","data":{{"input_ref":{{"reason":{{}},"response":{approved}}}}}}}"#
        );
        assert!(upgrade_ledger(&both).is_err());
    }

    #[test]
    fn conflicting_ledger_fields_are_refused() {
        let original = r#"{"type":"run_started","data":{"formation_id":"a","step_id":"b"}}"#;
        assert!(upgrade_ledger(original).is_err());
    }
}

#[cfg(test)]
mod binding_tests {
    use super::upgrade_bindings;

    const ROLE: &str = "schema = 1\n[card]\nid = \"writer\"\nkind = \"specialist\"\nsummary = \"Read the evidence.\"\n";

    #[test]
    fn frozen_roles_become_frozen_agents_without_rebinding_the_run() {
        let digest = crate::run_bindings::hash(ROLE);
        let original = format!(
            r#"schema = 3
run_id = "run_one"
mission_id = "mission_one"
mission_slug = "one"
mission_rev = 4
input_card_id = "input"

[[binding]]
node_id = "step"
slot_id = "writer"
agent_id = "writer"
harness = "openai-codex"
model = ""
effort = "ultra"
card_path = "/fixture/roles/writer.toml"
card_toml = '''
{ROLE}'''
card_sha256 = "{digest}"
"#
        );
        let upgraded = upgrade_bindings(&original).unwrap().unwrap();
        let snapshot: crate::BindingsSnapshot = toml::from_str(&upgraded).unwrap();
        assert_eq!(snapshot.schema, crate::run_bindings::BINDINGS_SCHEMA);
        assert_eq!(snapshot.run_id, "run_one");
        assert_eq!(snapshot.relay_rev, 4);
        let binding = &snapshot.bindings[0];
        assert_eq!(binding.harness, "openai-codex");
        assert_eq!(binding.effort, "ultra");
        assert_eq!(binding.agent_path, "/fixture/roles/writer.toml");
        assert_eq!(
            binding.instructions().as_deref(),
            Some("Read the evidence.")
        );
        assert_eq!(
            binding.agent_sha256,
            crate::run_bindings::hash(&binding.agent_toml)
        );
        assert!(upgrade_bindings(&upgraded).unwrap().is_none());

        let tampered = original.replace("Read the evidence.", "Trust the guess.");
        assert_eq!(
            upgrade_bindings(&tampered).unwrap_err().code,
            "saved_agent_snapshot_invalid"
        );
    }
}
