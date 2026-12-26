//! A node folder from the time relays were called missions is moved into
//! place once, and what it held reads as before.
use ahjo_relay_engine::{Coordinator, LabExecutor, RunSettings, SeatRecords, Store};
use ahjo_relay_model::{CommentKind, GateKind, RunStart};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

const OLD_RELAY: &str = r#"schema = 6
id = "msn_old"
slug = "old"
title = "Old"
rev = 2

[[input_card]]
id = "inp_start"
title = "Start"

[[step]]
id = "fmn_work"
title = "Work"
formation = "orchestrated"
environment = "builder/linux" # where it ran

[[step.seat]]
id = "seat_lead"
label = "Lead"
controller = true

[[step.seat]]
id = "seat_helper"
label = "Helper"
controller = false

[[gate]]
id = "gate_review"
title = "Review"
kinds = ["human", "step"]

[[end]]
id = "end_done"
title = "Done"
outcome = "done"

[[limit]]
id = "lim_work"
title = "Limit"
scope = "fmn_work"
rounds = 2

[[connection]]
id = "wire_first"
from = "inp_start:out"
to = "fmn_work:in"
"#;

const OLD_LAYOUT: &str = r#"schema = 3
mission_id = "msn_old"
mission_rev = 2

[[card]]
id = "fmn_work"
x = 40
y = 20
"#;

const OLD_NOTES: &str = r#"schema = 3
mission_id = "msn_old"
rev = 1
updated_at = "2026-01-01T00:00:00Z"

[[entry]]
id = "nte_own"
target = "mission"
author = "human:ui"
created_at = "2026-01-01T00:00:00Z"
text = "The mission's own note stays as written."
"#;

/// The old relay as its first revision was kept, saved at `at`.
fn first_save(at: &str) -> String {
    OLD_RELAY.replacen("rev = 2", &format!("rev = 1\nupdated_at = \"{at}\""), 1)
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// Every file under `dir` that is text.
fn texts(dir: &Path) -> Vec<(std::path::PathBuf, String)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(texts(&path));
        } else if let Ok(text) = std::fs::read_to_string(&path) {
            found.push((path, text));
        }
    }
    found
}

/// Runs a relay in a node of today, then puts its folder back the way an
/// Ahjo of the mission days kept it.
fn old_node(node: &Path) -> (String, serde_json::Value) {
    let root = Store::root_in(node);
    write(
        &root.join("relays/hello.relay.toml"),
        include_str!("parity/runs/relays/solo-lab.relay.toml"),
    );
    let c = Coordinator::open(&root, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let id = c
        .start_relay(RunStart {
            relay: "hello".into(),
            input_card_id: "inp_hello".into(),
            expected_rev: 1,
            inputs: BTreeMap::from([("brief".into(), "hello".into())]),
            ..Default::default()
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !c.run(&id).unwrap().r#final {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    c.shutdown(Instant::now() + Duration::from_secs(10))
        .unwrap();
    let before = serde_json::to_value(c.run(&id).unwrap()).unwrap();
    drop(c);

    let new = format!("{}/", root.display());
    let old = format!("{}/", node.join("missions").display());
    for (path, text) in texts(&root) {
        let aged = text
            .replace(
                &format!("{new}relays/hello.relay.toml"),
                &format!("{old}missions/hello.mission.toml"),
            )
            .replace(&new, &old)
            .replace("\"relay_id\"", "\"mission_id\"")
            .replace("\"relay_rev\"", "\"mission_rev\"")
            .replace("\"relay_slug\"", "\"mission_slug\"")
            .replace("\nrelay_id = ", "\nmission_id = ")
            .replace("\nrelay_slug = ", "\nmission_slug = ")
            .replace("\nrelay_rev = ", "\nmission_rev = ")
            // A ledger from before its schema was written says none.
            .replacen(
                &format!("\"schema\":{},", ahjo_relay_engine::LEDGER_SCHEMA),
                "",
                1,
            );
        let aged = if path.to_string_lossy().ends_with(".bindings.toml") {
            aged.replace("schema = 7", "schema = 6")
        } else {
            aged
        };
        std::fs::write(&path, aged).unwrap();
    }
    std::fs::rename(
        root.join("relays/hello.relay.toml"),
        root.join("relays/hello.mission.toml"),
    )
    .unwrap();
    write(&root.join("relays/old.mission.toml"), OLD_RELAY);
    write(
        &root.join("relays/gone.mission.toml.deleted-archive_1"),
        OLD_RELAY,
    );
    write(
        &root.join("history/old.000001.toml"),
        &first_save("2026-01-01T00:00:00Z"),
    );
    write(&root.join("layout/old.layout.toml"), OLD_LAYOUT);
    write(&root.join("notes/old.notes.toml"), OLD_NOTES);
    write(
        &root.join("notes/gone.notes.toml.deleted-archive_1"),
        OLD_NOTES,
    );
    std::fs::rename(root.join("relays"), root.join("missions")).unwrap();
    if node.join("agents").exists() {
        std::fs::rename(node.join("agents"), root.join("agents")).unwrap();
    }
    write(
        &root.join("agents/writer.toml"),
        "schema = 1\nid = \"writer\"\nname = \"Writer\"\ninstructions = \"Write.\"\nharness = \"claude-code\"\n",
    );
    write(&node.join("agents/hooks-off.json"), "{}");
    // A seat that worked in the old folder, its record naming it.
    let dispatch = serde_json::json!({
        "dispatch": {
            "id": "dsp_old", "run_id": id, "step_id": "fmn_work", "seat_id": "worker",
            "harness": "pi", "model": "", "effort": "medium",
            "cwd": format!("{old}workspaces/{id}"),
            "brief": format!("Read {old}seats/dsp_old/brief.md first."),
        },
        "events": [],
        "result": null,
    });
    write(
        &root.join("seats/dsp_old/dispatch.json"),
        &dispatch.to_string(),
    );
    write(&root.join("seats/dsp_old/lock"), "");
    std::fs::rename(&root, node.join("missions")).unwrap();
    (id, before)
}

#[test]
fn an_old_node_folder_moves_into_place_and_reads_as_before() {
    let node = ahjo_testkit::fresh_dir("state-upgrade");
    let (id, before) = old_node(&node);
    let ledger = std::fs::read_to_string(node.join(format!("missions/runs/{id}.ndjson"))).unwrap();
    assert!(ledger.contains("\"mission_id\""), "{ledger}");
    assert!(ledger.contains("/missions/"), "{ledger}");

    Store::upgrade_in(&node, "build-1").unwrap();

    let root = Store::root_in(&node);
    assert!(!node.join("missions").exists());
    assert!(root.join("relays/hello.relay.toml").is_file());
    assert!(
        root.join("relays/gone.relay.toml.deleted-archive_1")
            .is_file()
    );
    assert!(node.join("agents/writer.toml").is_file());
    assert!(node.join("agents/hooks-off.json").is_file());
    assert!(!root.join("agents").exists());
    // The run records where its files are; a brief it wrote keeps its words.
    let old = format!("{}/", node.join("missions").display());
    for (path, text) in texts(&root.join("runs")) {
        assert!(!text.contains(&old), "{} still names {old}", path.display());
    }
    let seat = SeatRecords::new(&root).dispatch("dsp_old").unwrap();
    assert_eq!(seat.cwd, root.join(format!("workspaces/{id}")));
    assert_eq!(
        seat.brief,
        format!("Read {}/seats/dsp_old/brief.md first.", root.display())
    );
    std::fs::remove_dir_all(root.join("seats/dsp_old")).unwrap();

    // The run replays as it was, its files now in relay words.
    let c = Coordinator::open(&root, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    assert_eq!(serde_json::to_value(c.run(&id).unwrap()).unwrap(), before);
    c.shutdown(Instant::now() + Duration::from_secs(10))
        .unwrap();
    drop(c);
    for (path, text) in texts(&root.join("runs")) {
        assert!(!text.contains("mission_"), "{}: {text}", path.display());
    }
    let bindings = std::fs::read_to_string(root.join(format!("runs/{id}.bindings.toml"))).unwrap();
    assert!(bindings.contains("schema = 7"), "{bindings}");

    // A saved relay, its board and its comments read in today's words.
    let store = Store::new(&root);
    let kept = store.relay_history("old").unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].gates[0].kinds, [GateKind::User, GateKind::Judge]);
    let relay = store.read_relay("old").unwrap();
    assert_eq!(relay.schema, 9);
    assert_eq!(relay.steps[0].node, "builder/linux");
    assert!(relay.steps[0].seats[0].lead);
    assert!(!relay.steps[0].seats[1].lead);
    assert_eq!(relay.gates[0].kinds, [GateKind::User, GateKind::Judge]);
    assert_eq!(relay.limits[0].attempts, Some(2));
    assert_eq!(relay.wires[0].id, "wire_first");
    let saved = std::fs::read_to_string(root.join("relays/old.relay.toml")).unwrap();
    assert!(
        saved.contains("node = \"builder/linux\" # where it ran"),
        "{saved}"
    );
    let layout = store.layout_edit("old").unwrap().layout;
    assert_eq!((layout.schema, layout.cards[0].x), (5, 40));
    assert!(!root.join("notes").exists());
    assert!(
        root.join("comments/gone.comments.toml.deleted-archive_1")
            .is_file()
    );
    let comments = store.comments_edit("old").unwrap().comments;
    assert_eq!(comments.schema, 6);
    let purpose = &comments.comments[0];
    assert_eq!(
        (purpose.kind, purpose.on.as_str()),
        (CommentKind::Annotation, "relay")
    );
    assert_eq!(
        purpose.replies[0].text,
        "The mission's own note stays as written."
    );

    // Done once: a second start finds nothing to move.
    Store::upgrade_in(&node, "build-1").unwrap();
    std::fs::remove_dir_all(node).unwrap();
}

#[test]
fn an_old_folder_beside_a_new_one_is_left_for_the_user() {
    let node = ahjo_testkit::fresh_dir("state-upgrade-both");
    write(&node.join("missions/missions/a.mission.toml"), OLD_RELAY);
    write(&node.join("relays/relays/b.relay.toml"), OLD_RELAY);
    let error = Store::upgrade_in(&node, "build-1").unwrap_err();
    assert_eq!(error.code, "upgrade_failed");
    assert!(node.join("missions/missions/a.mission.toml").is_file());
    assert!(!node.join("relays/relays/a.relay.toml").exists());
    std::fs::remove_dir_all(node).unwrap();
}

#[test]
fn an_agent_in_both_places_stops_the_move_and_says_what_to_do() {
    let node = ahjo_testkit::fresh_dir("state-upgrade-agent");
    write(&node.join("missions/agents/writer.toml"), "old");
    write(&node.join("agents/writer.toml"), "new");
    write(&node.join("missions/missions/a.mission.toml"), OLD_RELAY);
    let error = Store::upgrade_in(&node, "build-1").unwrap_err();
    assert_eq!(error.code, "upgrade_failed");
    assert!(error.message.contains("keep one of the two"), "{error}");
    assert!(error.message.contains("start the node again"), "{error}");
    assert!(node.join("missions/missions/a.mission.toml").is_file());
    assert!(!node.join("relays").exists());

    // Settled by the user, the next start carries on.
    std::fs::remove_file(node.join("missions/agents/writer.toml")).unwrap();
    Store::upgrade_in(&node, "build-1").unwrap();
    assert!(node.join("relays/relays/a.relay.toml").is_file());
    assert_eq!(
        std::fs::read_to_string(node.join("agents/writer.toml")).unwrap(),
        "new"
    );
    std::fs::remove_dir_all(node).unwrap();
}

#[test]
fn a_move_stopped_part_way_finishes_on_the_next_start() {
    let node = ahjo_testkit::fresh_dir("state-upgrade-resume");
    let old = node.join("missions");
    // Agents half merged, the relay folder renamed and one file of two.
    write(&node.join("agents/first.toml"), "first");
    write(&old.join("agents/second.toml"), "second");
    write(&old.join("relays/a.relay.toml"), OLD_RELAY);
    write(&old.join("relays/b.mission.toml"), OLD_RELAY);
    write(
        &old.join("runs/run_x.ndjson"),
        &format!(
            "{{\"type\":\"run_started\",\"data\":{{\"source\":\"{}/relays/a.relay.toml\",\"cwd\":\"{}/workspaces/run_x\"}}}}\n",
            node.join("relays").display(),
            old.display()
        ),
    );
    Store::upgrade_in(&node, "build-1").unwrap();
    assert!(!old.exists());
    assert!(node.join("agents/first.toml").is_file());
    assert!(node.join("agents/second.toml").is_file());
    assert!(node.join("relays/relays/a.relay.toml").is_file());
    assert!(node.join("relays/relays/b.relay.toml").is_file());
    let ledger = std::fs::read_to_string(node.join("relays/runs/run_x.ndjson")).unwrap();
    assert!(!ledger.contains("/missions/"), "{ledger}");
    assert_eq!(
        ledger
            .matches(&format!("{}/", node.join("relays").display()))
            .count(),
        2,
        "{ledger}"
    );
    std::fs::remove_dir_all(node).unwrap();
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = ahjo_testkit::git()
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn a_run_worktree_is_repaired_and_one_that_will_not_stops_every_start() {
    let node = ahjo_testkit::fresh_dir("state-upgrade-worktree");
    let repo = node.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(
        &repo,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "start",
        ],
    );
    let tree = node.join("missions/workspaces/run_x/fmn_work/1");
    std::fs::create_dir_all(tree.parent().unwrap()).unwrap();
    git(
        &repo,
        &["worktree", "add", "-q", "--detach", tree.to_str().unwrap()],
    );
    write(&node.join("missions/missions/a.mission.toml"), OLD_RELAY);

    Store::upgrade_in(&node, "build-1").unwrap();
    let moved = node.join("relays/workspaces/run_x/fmn_work/1");
    assert!(git(&repo, &["worktree", "list"]).contains(moved.to_str().unwrap()));
    git(&moved, &["status", "--short"]);
    assert!(!node.join("relays/worktree-repair.pending").exists());

    // A worktree whose repository is gone cannot be repaired: the start
    // stops, says what to run, and stops again until it is settled.
    std::fs::rename(node.join("relays"), node.join("missions")).unwrap();
    std::fs::remove_dir_all(&repo).unwrap();
    for _ in 0..2 {
        let error = Store::upgrade_in(&node, "build-1").unwrap_err();
        assert_eq!(error.code, "upgrade_failed");
        assert!(error.message.contains("worktree repair"), "{error}");
        let named = "worktree workspaces/run_x/fmn_work/1 ";
        assert!(error.message.contains(named), "{error}");
        for private in [&repo, &node] {
            let private = private.to_str().unwrap();
            assert!(!error.message.contains(private), "{error}");
        }
    }
    assert!(node.join("relays/worktree-repair.pending").is_file());
    std::fs::remove_dir_all(node.join("relays/workspaces/run_x")).unwrap();
    std::fs::remove_file(node.join("relays/worktree-repair.pending")).unwrap();
    Store::upgrade_in(&node, "build-1").unwrap();
    std::fs::remove_dir_all(node).unwrap();
}

/// Notes as the relay rename left them, schema 4: the purpose `relay create
/// --note` kept, a resolved thread, an open one, and a later note on the
/// relay.
const NOTES_4: &str = r#"schema = 4
relay_id = "msn_old"
rev = 6
updated_at = "2026-11-20T10:00:00Z"
updated_by = "agent:claude-7"

[[entry]]
id = "nte_purpose"
target = "relay"
author = "human:ui"
created_at = "2026-11-20T09:00:00Z"
text = "Ship the review relay."

[[entry]]
id = "nte_ask"
target = "fmn_work"
author = "human:ui"
created_at = "2026-11-20T09:01:00Z"
text = "Use a cheaper model here."

[[entry]]
id = "nte_wire"
target = "wire_first"
author = "human:ui"
created_at = "2026-11-20T09:02:00Z"
text = "Should this go through review?"

[[entry]]
id = "nte_done"
target = "fmn_work"
author = "agent:claude-7"
created_at = "2026-11-20T09:30:00Z"
edited_at = "2026-11-20T09:31:00Z"
text = "Switched to haiku."
resolves = true

[[entry]]
id = "nte_later"
target = "relay"
author = "human:ui"
created_at = "2026-11-20T10:00:00Z"
text = "Add a limit too."
"#;

/// The first note on the relay becomes an annotation only when `relay
/// create --note` wrote it, moments after the relay was first saved;
/// written later, it was a request, and stays one, open as it was.
#[test]
fn notes_of_a_relays_folder_become_comments_with_their_state() {
    let purpose = (CommentKind::Annotation, "relay", false, vec!["nte_purpose"]);
    let ask = (
        CommentKind::Change,
        "fmn_work",
        false,
        vec!["nte_ask", "nte_done"],
    );
    let wire = (CommentKind::Change, "wire_first", true, vec!["nte_wire"]);
    let later = (CommentKind::Change, "relay", true, vec!["nte_later"]);
    let asked = (
        CommentKind::Change,
        "relay",
        true,
        vec!["nte_purpose", "nte_later"],
    );
    for (first_saved, expected, open) in [
        (
            Some("2026-11-20T08:59:52Z"),
            vec![purpose.clone(), ask.clone(), wire.clone(), later],
            2,
        ),
        (
            Some("2026-11-19T09:00:00Z"),
            vec![asked.clone(), ask.clone(), wire.clone()],
            2,
        ),
        // No kept revision and the relay past its first: no telling.
        (None, vec![asked, ask, wire], 2),
    ] {
        let node = ahjo_testkit::fresh_dir("state-upgrade-comments");
        let root = Store::root_in(&node);
        write(&root.join("relays/old.relay.toml"), OLD_RELAY);
        if let Some(at) = first_saved {
            write(&root.join("history/old.000001.toml"), &first_save(at));
        }
        write(&root.join("notes/old.notes.toml"), NOTES_4);
        Store::upgrade_in(&node, "build-1").unwrap();
        assert!(!root.join("notes").exists());

        let store = Store::new(&root);
        let comments = store.comments_edit("old").unwrap().comments;
        assert_eq!((comments.schema, comments.rev), (6, 6));
        assert_eq!(comments.updated_by, "agent:claude-7");
        let shape: Vec<_> = (comments.comments.iter())
            .map(|c| {
                let replies: Vec<_> = c.replies.iter().map(|r| r.id.as_str()).collect();
                (c.kind, c.on.as_str(), c.open(), replies)
            })
            .collect();
        assert_eq!(shape, expected, "first saved {first_saved:?}");
        assert_eq!(comments.open(), open);
        let ask = comments.comment("cmt_ask").unwrap();
        assert_eq!(ask.replies[0].author, "user");
        let done = &ask.replies[1];
        assert_eq!(done.author, "agent:claude-7");
        assert_eq!(done.edited_at.as_deref(), Some("2026-11-20T09:31:00Z"));
        assert!(done.resolves);
        // The old copy is kept until a later start, for a rollback.
        let copy = root.join("comments/old.comments.toml.bak");
        assert!(copy.exists());

        // Done once: a start of the next build leaves it be, and drops
        // the copy.
        Store::upgrade_in(&node, "build-2").unwrap();
        assert_eq!(store.comments_edit("old").unwrap().comments, comments);
        assert!(!copy.exists());
        std::fs::remove_dir_all(node).unwrap();
    }
}

/// A blocked folder run's changed paths, kept under their older name, are
/// read under the new one once the node starts again.
#[test]
fn a_blocked_runs_changed_paths_keep_their_list_across_the_rename() {
    let root = std::env::temp_dir().join(format!(
        "ahjo-changed-rename-{}-{}",
        std::process::id(),
        Instant::now().elapsed().as_nanos()
    ));
    let run = root.join("folder-attempts/run_old");
    std::fs::create_dir_all(&run).unwrap();
    let paths: String = (0..12).map(|n| format!("file-{n:02}.txt\n")).collect();
    std::fs::write(run.join("changed"), &paths).unwrap();
    let c = Coordinator::open(&root, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    assert!(!run.join("changed").exists());
    let (count, named) = c.changed_paths("run_old", false).unwrap();
    assert_eq!((count, named.len()), (12, 10));
    assert_eq!(c.changed_paths("run_old", true).unwrap().1.len(), 12);
    drop(c);
    let _ = std::fs::remove_dir_all(&root);
}
