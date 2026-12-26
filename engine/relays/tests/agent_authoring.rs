use ahjo_relay_engine::{SavedAgentStore, Store};
use ahjo_relay_model::{Effort, Harness, SAVED_AGENT_SCHEMA, SavedAgent, TrackRecordEntry};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir()
            .join(format!(
                "ahjo-agent-store-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ))
            .join("relays");
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn saved_agents(&self) -> SavedAgentStore {
        Store::new(&self.0).saved_agents()
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        std::fs::remove_dir_all(self.0.parent().unwrap()).unwrap();
    }
}

fn agent(id: &str) -> SavedAgent {
    SavedAgent {
        schema: SAVED_AGENT_SCHEMA,
        id: id.into(),
        name: id.into(),
        harness: Harness::ClaudeCode,
        effort: Effort::Medium,
        ..Default::default()
    }
}

fn role(dir: &Path, id: &str, status: &str) -> String {
    let source = format!(
        "schema = 1\n[card]\nid = {id:?}\ndisplay_name = {id:?}\nkind = \"specialist\"\nsummary = \"Keep the evidence\"\ntags = [\"review\"]\nstatus = {status:?}\nreviewer_notes = \"Extra instructions\"\n\n[[note]]\nts = \"2026-01-01\"\nactor = \"agent:test\"\ntext = \"A note\"\n"
    );
    std::fs::create_dir_all(dir.join("roles")).unwrap();
    std::fs::write(dir.join("roles").join(format!("{id}.toml")), &source).unwrap();
    source
}

#[test]
fn create_replace_delete_and_validate_agent() {
    let scratch = Scratch::new();
    let store = scratch.saved_agents();
    let original = store.create(agent("writer")).unwrap();
    assert_eq!(
        store.create(original.agent.clone()).unwrap_err().code,
        "already_exists"
    );
    let mut invalid = original.agent.clone();
    invalid.name.clear();
    assert_eq!(
        store
            .edit("writer", &original.etag, invalid)
            .unwrap_err()
            .code,
        "invalid_agent"
    );
    let mut changed = original.agent.clone();
    changed.instructions = "Write".into();
    let saved = store
        .edit("writer", &original.etag, changed.clone())
        .unwrap();
    assert_eq!(saved.agent, changed);
    assert_eq!(store.read("writer").unwrap(), changed);
    store.delete("writer", &saved.etag).unwrap();
    assert_eq!(store.read("writer").unwrap_err().code, "not_found");
    assert!(
        scratch
            .0
            .with_file_name("agents")
            .join("archive/writer.toml")
            .exists()
    );
}

#[cfg(unix)]
#[test]
fn edits_follow_a_symlinked_agent_file() {
    use std::os::unix::fs::symlink;
    let scratch = Scratch::new();
    let store = scratch.saved_agents();
    store.upgrade().unwrap();
    let target = scratch.0.join("outside.toml");
    let raw = toml_edit::ser::to_string_pretty(&agent("writer")).unwrap();
    std::fs::write(&target, raw).unwrap();
    let link = scratch.0.with_file_name("agents").join("writer.toml");
    symlink(&target, &link).unwrap();
    let edit = store.agent_edit("writer").unwrap();
    let mut changed = edit.agent;
    changed.instructions = "Keep this".into();
    store.edit("writer", &edit.etag, changed).unwrap();
    assert!(
        std::fs::symlink_metadata(link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(
        std::fs::read_to_string(target)
            .unwrap()
            .contains("Keep this")
    );
}

#[test]
fn concurrent_writers_do_not_lose_agents() {
    let scratch = Scratch::new();
    let store = scratch.saved_agents();
    std::thread::scope(|scope| {
        for index in 0..16 {
            let store = store.clone();
            scope.spawn(move || {
                store.create(agent(&format!("agent-{index}"))).unwrap();
            });
        }
    });
    assert_eq!(store.list().unwrap().0.len(), 23);
}

#[test]
fn usage_reports_known_seats_and_unreadable_relays() {
    let scratch = Scratch::new();
    let relays = scratch.0.join("relays");
    std::fs::create_dir_all(&relays).unwrap();
    std::fs::write(
        relays.join("work.relay.toml"),
        r#"
schema = 7
id = "msn_work"
slug = "work"
title = "Work"
rev = 1
[[step]]
id = "fmn_work"
formation = "solo"
title = "Step"
[[step.seat]]
id = "seat_work"
label = "Worker"
agent = "builder"
"#,
    )
    .unwrap();
    std::fs::write(relays.join("broken.relay.toml"), "broken = [").unwrap();
    let report = scratch.saved_agents().usage("builder").unwrap();
    assert!(!report.complete);
    assert_eq!(report.unreadable[0].name, "broken");
    assert_eq!(report.usage.len(), 1);
    assert_eq!(report.usage[0].seat_id, "seat_work");
}

#[test]
fn retired_roles_archive_and_can_be_restored() {
    let scratch = Scratch::new();
    let source = role(&scratch.0, "critic", "retired");
    let store = scratch.saved_agents();
    store.upgrade().unwrap();
    assert_eq!(store.read("critic").unwrap_err().code, "not_found");
    assert!(
        store
            .list()
            .unwrap()
            .0
            .iter()
            .all(|agent| agent.id != "critic")
    );
    assert_eq!(
        std::fs::read_to_string(scratch.0.join("roles/critic.toml")).unwrap(),
        source
    );
    std::fs::rename(
        scratch
            .0
            .with_file_name("agents")
            .join("archive/critic.toml"),
        scratch.0.with_file_name("agents").join("critic.toml"),
    )
    .unwrap();
    let restored = store.read("critic").unwrap();
    assert!(restored.instructions.contains("Keep the evidence"));
    assert!(restored.instructions.contains("Extra instructions"));
    assert_eq!(restored.track_record[0].text, "A note");
}

#[test]
fn retired_starter_is_not_recreated_and_its_track_record_survives() {
    let scratch = Scratch::new();
    role(&scratch.0, "builder", "retired");
    let store = scratch.saved_agents();
    store.upgrade().unwrap();
    assert_eq!(store.read("builder").unwrap_err().code, "not_found");
    assert_eq!(store.list().unwrap().0.len(), 6);
    store.upgrade().unwrap();
    let archived = std::fs::read_to_string(
        scratch
            .0
            .with_file_name("agents")
            .join("archive/builder.toml"),
    )
    .unwrap();
    assert!(archived.contains("A note"));
    assert!(
        !scratch
            .0
            .with_file_name("agents")
            .join("builder.toml")
            .exists()
    );
}

#[test]
fn migration_preserves_extra_card_text() {
    let scratch = Scratch::new();
    let source = role(&scratch.0, "critic", "active");
    let store = scratch.saved_agents();
    let migrated = store.read("critic").unwrap();
    assert!(migrated.instructions.contains("Extra instructions"));
    assert_eq!(
        migrated.track_record[0],
        TrackRecordEntry {
            at: "2026-01-01".into(),
            by: "agent:test".into(),
            text: "A note".into()
        }
    );
    assert_eq!(
        std::fs::read_to_string(scratch.0.join("roles/critic.toml")).unwrap(),
        source
    );
}

#[test]
fn edits_require_fresh_etag_and_preserve_the_track_record() {
    let scratch = Scratch::new();
    let store = scratch.saved_agents();
    let original = store.create(agent("writer")).unwrap();
    let mut changed = original.agent.clone();
    changed.track_record.push(TrackRecordEntry {
        at: "today".into(),
        by: "agent:test".into(),
        text: "Did well".into(),
    });
    let saved = store
        .edit("writer", &original.etag, changed.clone())
        .unwrap();
    assert_eq!(
        store
            .edit("writer", &original.etag, original.agent)
            .unwrap_err()
            .code,
        "conflict"
    );
    assert_eq!(store.read("writer").unwrap(), changed);
    assert_eq!(
        store.delete("writer", "").unwrap_err().code,
        "precondition_required"
    );
    assert_eq!(
        store.delete("writer", "stale").unwrap_err().code,
        "conflict"
    );
    store.delete("writer", &saved.etag).unwrap();
}

#[test]
fn characters_are_converted_and_the_original_is_backed_up() {
    let scratch = Scratch::new();
    role(&scratch.0, "critic", "active");
    let source = r#"{"schema":2,"characters":[{"id":"reviewer","name":"Reviewer setup","agent_id":"critic","harness":"openai-codex","model":"gpt-6","effort":"ultra","description":"Check carefully","picture":"data:image/png;base64,AA=="}]}"#;
    let path = scratch.0.join("roles/characters.json");
    std::fs::write(&path, source).unwrap();
    let store = scratch.saved_agents();
    store.upgrade().unwrap();
    assert!(!path.exists());
    assert_eq!(
        std::fs::read_to_string(scratch.0.join("roles/characters.json.bak")).unwrap(),
        source
    );
    let setup = store.read("reviewer-character").unwrap();
    assert_eq!(setup.name, "Reviewer setup");
    assert_eq!(setup.harness, Harness::OpenAiCodex);
    assert_eq!(setup.effort, Effort::Ultra);
    assert_eq!(setup.model, "gpt-6");
    assert!(setup.instructions.contains("Keep the evidence"));
    assert!(setup.instructions.contains("Check carefully"));
    store.upgrade().unwrap();
    assert_eq!(store.list().unwrap().0.len(), 9);
}

#[test]
fn deleting_a_starter_archives_it_without_recreating_it() {
    let scratch = Scratch::new();
    let store = scratch.saved_agents();
    let original = store.agent_edit("judge").unwrap();
    store.delete("judge", &original.etag).unwrap();
    assert_eq!(store.read("judge").unwrap_err().code, "not_found");
    assert!(
        scratch
            .0
            .with_file_name("agents")
            .join("archive/judge.toml")
            .exists()
    );
    assert_eq!(
        store.create(original.agent).unwrap_err().code,
        "already_exists"
    );
    std::fs::rename(
        scratch
            .0
            .with_file_name("agents")
            .join("archive/judge.toml"),
        scratch.0.with_file_name("agents").join("judge.toml"),
    )
    .unwrap();
    assert!(store.read("judge").is_ok());
}

#[test]
fn conflict_error_keeps_its_code_and_message() {
    let scratch = Scratch::new();
    let store = scratch.saved_agents();
    let original = store.create(agent("writer")).unwrap();
    let error = store.delete("writer", "stale").unwrap_err();
    assert_eq!(error.code, "conflict");
    assert_eq!(
        serde_json::to_value(error).unwrap(),
        serde_json::json!({"code":"conflict", "message":"agent changed"})
    );
    assert_eq!(store.agent_edit("writer").unwrap().etag, original.etag);
}

#[test]
fn agent_usage_reports_every_seat_in_every_relay() {
    let dir = Scratch::new();
    let store = ahjo_relay_engine::Store::new(&dir.0);
    for (slug, title) in [("one", "One"), ("two", "Two")] {
        let mut edit = store.create_relay(slug, title, "").unwrap();
        edit = store
            .patch(
                slug,
                ahjo_relay_model::Precondition {
                    rev: edit.relay.rev,
                    etag: edit.etag.clone(),
                },
                ahjo_relay_model::RelayChange::CreateStep {
                    formation: ahjo_relay_model::Formation::Orchestrated,
                    title: "Pair".into(),
                    x: 0,
                    y: 0,
                },
                "",
            )
            .unwrap();
        let step = edit.relay.steps[0].clone();
        for seat in step.seats {
            edit = store
                .patch(
                    slug,
                    ahjo_relay_model::Precondition {
                        rev: edit.relay.rev,
                        etag: edit.etag.clone(),
                    },
                    ahjo_relay_model::RelayChange::StaffSeat {
                        step_id: step.id.clone(),
                        seat_id: seat.id,
                        agent: "builder".into(),
                        harness: ahjo_relay_model::Harness::ClaudeCode,
                        model: "".into(),
                        effort: ahjo_relay_model::Effort::Medium,
                    },
                    "",
                )
                .unwrap();
        }
    }
    let report = store.saved_agents().usage("builder").unwrap();
    assert!(report.complete);
    assert_eq!(report.usage.len(), 6);
    assert_eq!(
        report
            .usage
            .iter()
            .filter(|u| u.relay_slug == "one")
            .count(),
        3
    );
    assert_eq!(
        report
            .usage
            .iter()
            .filter(|u| u.relay_slug == "two")
            .count(),
        3
    );
    assert!(report.usage.iter().all(|u| u.step_title == "Pair"));
    assert!(
        store
            .saved_agents()
            .usage("judge")
            .unwrap()
            .usage
            .is_empty()
    );
}

#[test]
fn an_unreadable_legacy_role_is_reported_without_hiding_others() {
    let scratch = Scratch::new();
    std::fs::create_dir_all(scratch.0.join("roles")).unwrap();
    let source = "schema = [";
    std::fs::write(scratch.0.join("roles/broken.toml"), source).unwrap();
    let store = scratch.saved_agents();
    let (agents, unreadable) = store.list().unwrap();
    assert_eq!(agents.len(), 7);
    assert_eq!(unreadable.len(), 1);
    assert_eq!(unreadable[0].name, "broken");
    assert_eq!(
        std::fs::read_to_string(scratch.0.join("roles/broken.toml")).unwrap(),
        source
    );
    assert_eq!(
        std::fs::read_to_string(scratch.0.with_file_name("agents").join("broken.toml")).unwrap(),
        source
    );
}

#[test]
fn migration_refuses_to_activate_a_retired_role_through_an_existing_agent() {
    let scratch = Scratch::new();
    role(&scratch.0, "builder", "retired");
    std::fs::create_dir_all(scratch.0.with_file_name("agents")).unwrap();
    let active = toml_edit::ser::to_string_pretty(&agent("builder")).unwrap();
    std::fs::write(
        scratch.0.with_file_name("agents").join("builder.toml"),
        &active,
    )
    .unwrap();
    assert_eq!(
        scratch.saved_agents().upgrade().unwrap_err().code,
        "conflict"
    );
    assert_eq!(
        std::fs::read_to_string(scratch.0.with_file_name("agents").join("builder.toml")).unwrap(),
        active
    );
    assert!(
        !scratch
            .0
            .with_file_name("agents")
            .join(".migrated")
            .exists()
    );
}

#[test]
fn legacy_camel_case_character_role_is_resolved() {
    let scratch = Scratch::new();
    role(&scratch.0, "critic", "active");
    let source = r#"{"schema":1,"characters":[{"id":"special","name":"Special","agentId":"critic","harness":"pi","model":"","effort":"high"}]}"#;
    std::fs::write(scratch.0.join("roles/characters.json"), source).unwrap();
    let migrated = scratch.saved_agents().read("special").unwrap();
    assert_eq!(migrated.harness, Harness::Pi);
    assert_eq!(migrated.effort, Effort::High);
    assert!(migrated.instructions.contains("Keep the evidence"));
    assert_eq!(
        std::fs::read_to_string(scratch.0.join("roles/characters.json.bak")).unwrap(),
        source
    );
}

#[test]
fn setups_with_unavailable_roles_are_archived_and_the_backup_survives() {
    let scratch = Scratch::new();
    role(&scratch.0, "retired-one", "retired");
    std::fs::write(scratch.0.join("roles/unreadable.toml"), "schema = [").unwrap();
    let source = r#"{"schema":2,"characters":[{"id":"missing-setup","name":"Missing","agent_id":"gone","harness":"pi","effort":"high"},{"id":"retired-setup","name":"Retired","agent_id":"retired-one","harness":"pi","effort":"high"},{"id":"broken-setup","name":"Broken","agent_id":"unreadable","harness":"pi","effort":"high"}]}"#;
    std::fs::write(scratch.0.join("roles/characters.json"), source).unwrap();
    let store = scratch.saved_agents();
    let (agents, unreadable) = store.list().unwrap();
    assert_eq!(agents.len(), 7);
    assert_eq!(unreadable[0].name, "unreadable");
    for id in ["missing-setup", "retired-setup", "broken-setup"] {
        assert_eq!(store.read(id).unwrap_err().code, "not_found");
        let archived = std::fs::read_to_string(
            scratch
                .0
                .with_file_name("agents")
                .join("archive")
                .join(format!("{id}.toml")),
        )
        .unwrap();
        assert!(archived.contains(id));
    }
    assert_eq!(
        std::fs::read_to_string(scratch.0.join("roles/characters.json.bak")).unwrap(),
        source
    );
}

#[test]
fn unreadable_saved_setups_are_reported_without_blocking_the_agent_list() {
    let scratch = Scratch::new();
    std::fs::create_dir_all(scratch.0.join("roles")).unwrap();
    let source = r#"{"schema":2,"characters":["#;
    std::fs::write(scratch.0.join("roles/characters.json"), source).unwrap();
    let (agents, unreadable) = scratch.saved_agents().list().unwrap();
    assert_eq!(agents.len(), 7);
    assert_eq!(unreadable.len(), 1);
    assert_eq!(unreadable[0].name, "characters-unreadable");
    assert!(unreadable[0].reason.contains("characters.json"));
    assert_eq!(
        std::fs::read_to_string(scratch.0.join("roles/characters.json")).unwrap(),
        source
    );
}

#[cfg(unix)]
#[test]
fn a_broken_legacy_role_link_is_reported_without_hiding_other_agents() {
    use std::os::unix::fs::symlink;
    let scratch = Scratch::new();
    std::fs::create_dir_all(scratch.0.join("roles")).unwrap();
    let link = scratch.0.join("roles/broken.toml");
    symlink("missing.toml", &link).unwrap();
    let (agents, unreadable) = scratch.saved_agents().list().unwrap();
    assert_eq!(agents.len(), 7);
    assert_eq!(unreadable.len(), 1);
    assert_eq!(unreadable[0].name, "broken");
    assert!(
        std::fs::symlink_metadata(link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

/// A saved agent from before 2026-12-01: schema 1, its track record called notes.
const SCHEMA_1: &str = r#"schema = 1
id = "writer"
name = "Writer" # kept as written
instructions = "Write."
harness = "claude-code"
model = ""
effort = "medium"

[[notes]]
at = "2026-11-20T12:00:00Z"
by = "human:ui"
text = "Keeps context"
"#;

#[test]
fn schema_1_files_are_rewritten_once_with_their_track_record() {
    let scratch = Scratch::new();
    let dir = scratch.0.with_file_name("agents");
    std::fs::create_dir_all(dir.join("archive")).unwrap();
    std::fs::write(dir.join(".migrated"), "1\n").unwrap();
    std::fs::write(dir.join("writer.toml"), SCHEMA_1).unwrap();
    std::fs::write(
        dir.join("archive/old.toml"),
        SCHEMA_1.replace("\"writer\"", "\"old\""),
    )
    .unwrap();
    let store = scratch.saved_agents();

    let writer = store.read("writer").unwrap();
    assert_eq!(writer.schema, SAVED_AGENT_SCHEMA);
    assert_eq!(
        writer.track_record,
        [TrackRecordEntry {
            at: "2026-11-20T12:00:00Z".into(),
            by: "user".into(),
            text: "Keeps context".into()
        }]
    );
    for path in [dir.join("writer.toml"), dir.join("archive/old.toml")] {
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.starts_with("schema = 3\n"), "{saved}");
        assert!(saved.contains("[[track_record]]"), "{saved}");
        assert!(saved.contains("by = \"user\""), "{saved}");
        assert!(!saved.contains("notes"), "{saved}");
        assert!(
            saved.contains("name = \"Writer\" # kept as written"),
            "{saved}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(dir.join(".migrated")).unwrap(),
        "4\n"
    );

    // Done once: a schema 1 file put back later is not touched by the store,
    // yet still reads, as a run's frozen copy of one does.
    std::fs::write(dir.join("writer.toml"), SCHEMA_1).unwrap();
    store.upgrade().unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("writer.toml")).unwrap(),
        SCHEMA_1
    );
    assert_eq!(store.read("writer").unwrap(), writer);
}

/// The form the user's own saved agents take: an inline, empty notes list.
#[test]
fn an_inline_notes_list_becomes_an_inline_track_record() {
    let scratch = Scratch::new();
    let dir = scratch.0.with_file_name("agents");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(".migrated"), "1\n").unwrap();
    let inline = "schema = 1\nid = \"scout\"\nname = \"Scout\"\ninstructions = \"Look first.\"\nharness = \"claude-code\"\nmodel = \"\"\neffort = \"low\"\nnotes = []\n";
    std::fs::write(dir.join("scout.toml"), inline).unwrap();
    let with_entry = "schema = 1\nid = \"judge\"\nname = \"Judge\"\ninstructions = \"Judge.\"\nharness = \"claude-code\"\nmodel = \"\"\neffort = \"high\"\nnotes = [{ at = \"2026-11-21\", by = \"human:ui\", text = \"Fair\" }]\n";
    std::fs::write(dir.join("judge.toml"), with_entry).unwrap();
    let store = scratch.saved_agents();

    assert!(store.read("scout").unwrap().track_record.is_empty());
    assert_eq!(store.read("judge").unwrap().track_record[0].text, "Fair");
    let scout = std::fs::read_to_string(dir.join("scout.toml")).unwrap();
    assert_eq!(
        scout,
        inline
            .replace("schema = 1", "schema = 3")
            .replace("notes = []", "track_record = []")
    );
    assert_eq!(store.read("judge").unwrap().track_record[0].by, "user");
    let judge = std::fs::read_to_string(dir.join("judge.toml")).unwrap();
    assert!(
        judge.contains("track_record = [{ at = \"2026-11-21\""),
        "{judge}"
    );
    assert!(!judge.contains("notes"), "{judge}");
}

/// A conversion from roles stopped after writing a character's file, before
/// the track record was named; the next start finishes it.
#[test]
fn an_interrupted_character_conversion_with_a_schema_1_file_finishes() {
    let scratch = Scratch::new();
    role(&scratch.0, "critic", "active");
    let source = r#"{"schema":2,"characters":[{"id":"night","name":"Night","agent_id":"critic","harness":"openai-codex","model":"","effort":"high"}]}"#;
    std::fs::write(scratch.0.join("roles/characters.json"), source).unwrap();
    let dir = scratch.0.with_file_name("agents");
    std::fs::create_dir_all(&dir).unwrap();
    // What the earlier conversion wrote for this character, at schema 1.
    let finished = Scratch::new();
    role(&finished.0, "critic", "active");
    std::fs::write(finished.0.join("roles/characters.json"), source).unwrap();
    let written = finished.saved_agents().read("night").unwrap();
    let schema_1 = toml_edit::ser::to_string_pretty(&written)
        .unwrap()
        .replace("schema = 3", "schema = 1")
        .replace("track_record = []", "notes = []");
    assert!(schema_1.contains("notes = []"), "{schema_1}");
    std::fs::write(dir.join("night.toml"), &schema_1).unwrap();

    let store = scratch.saved_agents();
    assert_eq!(store.read("night").unwrap(), written);
    assert!(scratch.0.join("roles/characters.json.bak").is_file());
    assert_eq!(
        std::fs::read_to_string(dir.join(".migrated")).unwrap(),
        "4\n"
    );
}

/// A chat reads these through the saved agents' commands and a relay's findings.
#[test]
fn a_broken_saved_agent_is_named_by_its_place_and_not_quoted() {
    let scratch = Scratch::new();
    let store = scratch.saved_agents();
    store.list().unwrap();
    let path = scratch.0.with_file_name("agents").join("writer.toml");
    let good = SCHEMA_1
        .replace("schema = 1", "schema = 3")
        .replace("[[notes]]", "[[track_record]]");
    let old = SCHEMA_1;
    let unknown = "unknown field. The fields are schema, id, name, instructions, harness, model, \
                   effort, track_record; those of a track_record entry are at, by, text. Repair";
    for (good, from, to, said_of_it) in [
        (
            &*good,
            "\"Write.\"",
            "\"private",
            ", line 4, column 24: not valid TOML",
        ),
        (
            &good,
            "\"claude-code\"",
            "\"private\"",
            ", line 5, column 11: harness has the wrong type or an unknown value",
        ),
        (
            &good,
            "model =",
            "private =",
            &format!(", line 6, column 1: {unknown}"),
        ),
        // The file's first character is a place too.
        (
            &good,
            "schema = 3",
            "private = 3",
            &format!(", line 1, column 1: {unknown}"),
        ),
        // An older file is upgraded as it is read, which moves its lines.
        (
            old,
            "\"medium\"",
            "\"private\"",
            ": effort has the wrong type or an unknown value",
        ),
        (
            old,
            "\"Keeps context\"",
            "[\"private\"]",
            ": text has the wrong type or an unknown value",
        ),
        (old, "model =", "private =", &format!(": {unknown}")),
    ] {
        let broken = good.replace(from, to);
        assert_ne!(broken, good);
        std::fs::write(&path, broken).unwrap();
        let (_, unreadable) = store.list().unwrap();
        assert_eq!(unreadable.len(), 1);
        let edit = store.agent_edit("writer").unwrap_err().to_string();
        for said in [&unreadable[0].reason, &edit] {
            assert!(!said.contains("private"), "{said}");
            assert!(said.contains(&format!("writer.toml{said_of_it}")), "{said}");
        }
    }
}
