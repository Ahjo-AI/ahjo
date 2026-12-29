//! What an agent's file commands are held to: guards asked before a write,
//! a version to replace or move a file from, and answers bounded so a large
//! folder, file or search comes in pages.

use ahjo_core::Error;
use ahjo_node_kit::NodeClient;
use ahjo_testkit::node::Node;
use axum::http::Method;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// A node serving `root`, asking `guards` before an agent's write.
async fn node(root: &Path, guards: &[PathBuf]) -> Node {
    let config = format!(
        "[files]\nroots = [{}]\nguards = {}\n",
        serde_json::to_string(root.to_str().unwrap()).unwrap(),
        serde_json::to_string(guards).unwrap()
    );
    Node::start(&[ahjo_files::LISTING], &config).await.unwrap()
}

/// The same command as the app calls it, by `/api/call`.
async fn app(node: &Node, name: &str, arguments: Value) -> Result<Value, String> {
    let client = NodeClient::new(Some(&node.url())).unwrap();
    client
        .request(
            Method::POST,
            &format!("/api/call/{name}"),
            Some(arguments),
            None,
        )
        .await
        .map(|(answer, _)| answer)
        .map_err(|error| error.to_string())
}

/// An executable shell script at `path`.
fn script(path: &Path, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.to_owned()
}

const PAUSE: &str = r#"cat > "$(dirname "$0")/asked.json"
echo '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"Not here: write it in the brain."}}'"#;

fn code(outcome: Result<Value, Error>) -> String {
    outcome.unwrap_err().code
}

#[tokio::test(flavor = "multi_thread")]
async fn a_guard_pauses_an_agents_writes_and_not_the_apps() {
    let scratch = ahjo_testkit::fresh_dir("files-guards");
    let root = scratch.join("root");
    let guards = scratch.join("guards");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir(&guards).unwrap();
    std::fs::write(root.join("src/a.txt"), "a").unwrap();
    std::fs::create_dir(root.join("into")).unwrap();
    let pause = script(&guards.join("pause"), PAUSE);
    let node = node(&root, std::slice::from_ref(&pause)).await;

    let notes = root.join("notes.md");
    let paused = node
        .call("file_write", json!({"path": notes, "text": "# Notes\n"}))
        .await
        .unwrap_err();
    assert_eq!(paused.code, "guard_paused", "{paused}");
    assert!(
        paused.message.contains(pause.to_str().unwrap())
            && paused.message.contains("Not here: write it in the brain.")
            && paused.message.contains("Repeating the same call"),
        "{paused}"
    );
    assert!(!notes.exists(), "nothing written");
    // What the guard was given: a harness's PreToolUse Write of the target.
    let asked: Value =
        serde_json::from_str(&std::fs::read_to_string(guards.join("asked.json")).unwrap()).unwrap();
    assert_eq!(asked["tool_name"], "Write");
    assert_eq!(asked["tool_input"]["file_path"], json!(notes));
    assert_eq!(asked["cwd"], json!(root));
    assert_eq!(asked["session_id"], "ahjo");

    // Every way an agent makes a path.
    let a = root.join("src/a.txt");
    for (command, arguments, made) in [
        (
            "file_move",
            json!({"path": a, "to": root.join("moved.md")}),
            root.join("moved.md"),
        ),
        (
            "file_create_folder",
            json!({"path": root.join("made")}),
            root.join("made"),
        ),
        (
            "file_copy",
            json!({"path": a, "to": root.join("into")}),
            root.join("into/a.txt"),
        ),
    ] {
        let paused = node.call(command, arguments).await.unwrap_err();
        assert_eq!(paused.code, "guard_paused", "{command}: {paused}");
        assert!(!made.exists(), "{command} made nothing");
        let asked: Value =
            serde_json::from_str(&std::fs::read_to_string(guards.join("asked.json")).unwrap())
                .unwrap();
        assert_eq!(asked["tool_input"]["file_path"], json!(made), "{command}");
    }
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "a", "nothing moved");

    // The user's own app is not asked.
    std::fs::remove_file(guards.join("asked.json")).unwrap();
    app(
        &node,
        "file_write",
        json!({"path": notes, "text": "# Notes\n"}),
    )
    .await
    .unwrap();
    app(
        &node,
        "file_move",
        json!({"path": a, "to": root.join("moved.md")}),
    )
    .await
    .unwrap();
    assert!(notes.exists() && root.join("moved.md").exists());
    assert!(!guards.join("asked.json").exists(), "the guard was not run");
    // Nor is a write that changes nothing.
    let same = node
        .call("file_write", json!({"path": notes, "text": "# Notes\n"}))
        .await
        .unwrap();
    assert_eq!(same["unchanged"], true, "{same}");
    assert!(!guards.join("asked.json").exists());
    node.stop().await;
    std::fs::remove_dir_all(scratch).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_parent_is_reported_before_starting_a_guard() {
    let scratch = ahjo_testkit::fresh_dir("files-missing-parent");
    let root = scratch.join("root");
    std::fs::create_dir(&root).unwrap();
    let allow = script(&scratch.join("allow"), "cat > /dev/null");
    let node = node(&root, &[allow]).await;
    let parent = root.join("bundle");
    let file = parent.join("report.md");
    let write = json!({"path": file, "text": "report"});
    for (name, args) in [
        ("file_write", write.clone()),
        ("file_create_folder", json!({"path": parent.join("notes")})),
    ] {
        let error = node.call(name, args).await.unwrap_err();
        assert_eq!(error.code, "not_found", "{error}");
        assert!(error.message.contains(parent.to_str().unwrap()), "{error}");
        assert!(
            error.message.contains("create-folder") || error.message.contains("file_create_folder"),
            "{error}"
        );
        assert!(!parent.exists());
    }
    node.call("file_create_folder", json!({"path": parent}))
        .await
        .unwrap();
    node.call("file_write", write).await.unwrap();
    assert_eq!(std::fs::read_to_string(file).unwrap(), "report");
    node.stop().await;
    std::fs::remove_dir_all(scratch).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_guard_that_cannot_answer_stops_the_write() {
    let scratch = ahjo_testkit::fresh_dir("files-broken-guards");
    let root = scratch.join("root");
    std::fs::create_dir_all(&root).unwrap();
    let allow = script(&scratch.join("allow"), "cat > /dev/null");
    let target = root.join("x.txt");
    for (broken, says) in [
        (scratch.join("absent"), "could not start"),
        (
            script(&scratch.join("garbage"), "echo 'sure, go ahead'"),
            "not a hook's JSON",
        ),
        (
            script(&scratch.join("fails"), "echo 'no python' >&2; exit 2"),
            "no python",
        ),
        (
            script(&scratch.join("vague"), "echo '{\"ok\": true}'"),
            "without a permissionDecision",
        ),
    ] {
        let node = node(&root, &[allow.clone(), broken.clone()]).await;
        let failed = node
            .call("file_write", json!({"path": target, "text": "x"}))
            .await
            .unwrap_err();
        assert_eq!(failed.code, "guard_failed", "{broken:?}: {failed}");
        assert!(
            failed.message.contains(broken.to_str().unwrap()) && failed.message.contains(says),
            "{failed}"
        );
        assert!(!target.exists(), "{broken:?}: nothing written");
        node.stop().await;
    }
    // One that allows lets it through.
    let node = node(&root, &[allow]).await;
    node.call("file_write", json!({"path": target, "text": "x"}))
        .await
        .unwrap();
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "x");
    node.stop().await;
    std::fs::remove_dir_all(scratch).unwrap();
}

/// The host's real doc-guard, with its enabled list, its markers and its
/// home in the test's own folders: a new Markdown file in an enabled
/// repository pauses once, as in a harness.
#[tokio::test(flavor = "multi_thread")]
async fn doc_guard_pauses_a_new_markdown_file_once() {
    const DOC_GUARD: &str = "/srv/ops/doc-guard/doc-guard";
    if !Path::new(DOC_GUARD).exists() {
        eprintln!("skipping: {DOC_GUARD} is this host's, not here");
        return;
    }
    // Not under /tmp, which doc-guard leaves alone.
    let scratch = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("doc-guard-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    let repo = scratch.join("repo");
    let state = scratch.join("state");
    for dir in [repo.join("src"), repo.join("skills/old"), state.clone()] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(repo.join("README.md"), "# Repo\n").unwrap();
    std::fs::write(repo.join("src/a.txt"), "a\n").unwrap();
    std::fs::write(repo.join("skills/old/SKILL.md"), "old\n").unwrap();
    std::fs::write(repo.join(".gitignore"), "ignored/\n").unwrap();
    let git = |args: &[&str]| {
        let done = std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(done.status.success(), "{done:?}");
    };
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&["commit", "-qm", "start"]);
    std::fs::write(scratch.join("enabled"), format!("{}\n", repo.display())).unwrap();
    let guard = script(
        &scratch.join("doc-guard"),
        &format!(
            "DOC_GUARD_ENABLED={} XDG_RUNTIME_DIR={} HOME={} exec {DOC_GUARD}",
            scratch.join("enabled").display(),
            state.display(),
            state.display()
        ),
    );
    let node = node(&repo, &[guard]).await;
    let write = |path: PathBuf| node.call("file_write", json!({"path": path, "text": "# New\n"}));

    let notes = repo.join("NOTES.md");
    let paused = write(notes.clone()).await.unwrap_err();
    assert_eq!(paused.code, "guard_paused", "{paused}");
    assert!(
        paused.message.contains("Paused before creating"),
        "{paused}"
    );
    assert!(!notes.exists());
    write(notes.clone()).await.unwrap();
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), "# New\n");

    let moved = repo.join("src/MOVED.md");
    let a = repo.join("src/a.txt");
    let paused = node
        .call("file_move", json!({"path": a, "to": moved}))
        .await
        .unwrap_err();
    assert_eq!(paused.code, "guard_paused", "{paused}");
    assert!(a.exists() && !moved.exists());
    node.call("file_move", json!({"path": a, "to": moved}))
        .await
        .unwrap();
    assert!(moved.exists());

    // Left alone: not Markdown, ignored, a skill, and the user's app.
    std::fs::create_dir(repo.join("ignored")).unwrap();
    for path in [
        repo.join("src/b.txt"),
        repo.join("ignored/x.md"),
        repo.join("skills/old/NEW.md"),
    ] {
        write(path.clone()).await.unwrap();
        assert!(path.exists(), "{path:?}");
    }
    let mine = repo.join("MINE.md");
    app(
        &node,
        "file_write",
        json!({"path": mine, "text": "# Mine\n"}),
    )
    .await
    .unwrap();
    assert!(mine.exists());
    node.stop().await;
    std::fs::remove_dir_all(scratch).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn replacing_moving_or_deleting_a_file_holds_to_the_version_read() {
    let root = ahjo_testkit::fresh_dir("files-versions");
    let node = node(&root, &[]).await;
    let plan = root.join("plan.txt");
    std::fs::write(&plan, "read\n").unwrap();
    let read = node.call("file_read", json!({"path": plan})).await.unwrap();
    let base = read["version"].as_str().unwrap().to_owned();

    // No version: refused, saying what it is now and what to do.
    let refused = node
        .call("file_write", json!({"path": plan, "text": "mine\n"}))
        .await
        .unwrap_err();
    assert_eq!(refused.code, "base_required", "{refused}");
    assert!(
        refused.message.contains(&base) && refused.message.contains("file_read"),
        "{refused}"
    );
    assert_eq!(std::fs::read_to_string(&plan).unwrap(), "read\n");
    for wrong in [
        json!({"path": plan, "text": "x", "new": true, "base": base}),
        json!({"path": plan, "text": "x", "replace": true, "base": base}),
    ] {
        assert_eq!(code(node.call("file_write", wrong).await), "bad_request");
    }

    // Someone else writes after the read: a stale write, move and delete
    // are each refused and leave theirs.
    std::fs::write(&plan, "theirs\n").unwrap();
    let theirs = ahjo_files::version(b"theirs\n");
    let stale = node
        .call(
            "file_write",
            json!({"path": plan, "text": "mine\n", "base": base}),
        )
        .await
        .unwrap_err();
    assert_eq!(stale.code, "file_changed");
    assert!(stale.message.contains(&theirs), "{stale}");
    let away = root.join("away.txt");
    for (command, arguments) in [
        ("file_move", json!({"path": plan, "to": away, "base": base})),
        ("file_delete", json!({"path": plan, "base": base})),
    ] {
        let stale = node.call(command, arguments).await.unwrap_err();
        assert_eq!(stale.code, "file_changed", "{command}");
        assert!(stale.message.contains(&theirs), "{command}: {stale}");
    }
    assert_eq!(std::fs::read_to_string(&plan).unwrap(), "theirs\n");
    assert!(!away.exists());

    // From the version now there, each goes through and names the version.
    let written = node
        .call(
            "file_write",
            json!({"path": plan, "text": "mine\n", "base": theirs}),
        )
        .await
        .unwrap();
    let mine = ahjo_files::version(b"mine\n");
    assert_eq!(written["version"], json!(mine));
    assert_eq!(std::fs::read_to_string(&plan).unwrap(), "mine\n");
    // The same write again, as after a lost answer: nothing to do, and so
    // no refusal.
    let again = node
        .call(
            "file_write",
            json!({"path": plan, "text": "mine\n", "base": theirs}),
        )
        .await
        .unwrap();
    assert_eq!(
        (&again["version"], &again["unchanged"]),
        (&json!(mine), &json!(true))
    );
    let moved = node
        .call("file_move", json!({"path": plan, "to": away, "base": mine}))
        .await
        .unwrap();
    assert_eq!(moved["version"], json!(mine));
    assert!(!plan.exists() && away.exists());
    // Replace on purpose, without a version.
    node.call(
        "file_write",
        json!({"path": away, "text": "forced\n", "replace": true}),
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read_to_string(&away).unwrap(), "forced\n");

    // Gone after the read: refused, and not made again.
    let forced = ahjo_files::version(b"forced\n");
    std::fs::remove_file(&away).unwrap();
    for (command, arguments) in [
        (
            "file_write",
            json!({"path": away, "text": "x", "base": forced}),
        ),
        (
            "file_move",
            json!({"path": away, "to": root.join("b.txt"), "base": forced}),
        ),
        ("file_delete", json!({"path": away, "base": forced})),
    ] {
        let gone = node.call(command, arguments).await.unwrap_err();
        assert_eq!(gone.code, "file_changed", "{command}");
        assert!(gone.message.contains("gone"), "{command}: {gone}");
    }
    assert!(!away.exists() && !root.join("b.txt").exists());
    // A file that is not there yet is created without one.
    node.call("file_write", json!({"path": away, "text": "new\n"}))
        .await
        .unwrap();
    std::fs::write(&away, "edited\n").unwrap();
    node.call(
        "file_delete",
        json!({"path": away, "base": ahjo_files::version(b"edited\n")}),
    )
    .await
    .unwrap();
    assert!(!away.exists());
    // A folder has no version.
    std::fs::create_dir(root.join("dir")).unwrap();
    assert_eq!(
        code(
            node.call(
                "file_delete",
                json!({"path": root.join("dir"), "base": forced})
            )
            .await
        ),
        "bad_request"
    );
    assert!(root.join("dir").exists());
    node.stop().await;
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_read_gives_the_lines_asked_for() {
    let root = ahjo_testkit::fresh_dir("files-lines");
    let node = node(&root, &[]).await;
    let file = root.join("five.txt");
    std::fs::write(&file, "one\ntwo\nthree\nfour\nfive").unwrap();
    let read = |arguments: Value| node.call("file_read", arguments);
    let part = read(json!({"path": file, "line": 2, "lines": 2}))
        .await
        .unwrap();
    assert_eq!(part["text"], "two\nthree\n");
    assert_eq!(
        (
            &part["line"],
            &part["lines"],
            &part["total_lines"],
            &part["truncated"]
        ),
        (&json!(2), &json!(2), &json!(5), &json!(false))
    );
    assert_eq!(
        part["version"],
        json!(ahjo_files::version(b"one\ntwo\nthree\nfour\nfive"))
    );
    let end = read(json!({"path": file, "line": 4, "lines": 10}))
        .await
        .unwrap();
    assert_eq!(
        (&end["text"], &end["lines"]),
        (&json!("four\nfive"), &json!(2))
    );
    let whole = read(json!({"path": file})).await.unwrap();
    assert_eq!((&whole["line"], &whole["lines"]), (&json!(1), &json!(5)));
    let past = read(json!({"path": file, "line": 6})).await.unwrap_err();
    assert_eq!(past.code, "bad_request");
    assert!(past.message.contains("5 lines"), "{past}");
    assert_eq!(
        code(read(json!({"path": file, "line": 0})).await),
        "bad_request"
    );
    assert_eq!(
        code(read(json!({"path": file, "line": 1, "base64": true})).await),
        "bad_request"
    );

    let empty = root.join("empty.txt");
    std::fs::write(&empty, "").unwrap();
    let nothing = read(json!({"path": empty})).await.unwrap();
    assert_eq!(
        (&nothing["text"], &nothing["lines"], &nothing["total_lines"]),
        (&json!(""), &json!(0), &json!(0))
    );

    // More than one answer holds: cut at 256 KiB, the rest by line.
    let big = root.join("big.txt");
    let line = format!("{}\n", "x".repeat(1023));
    std::fs::write(&big, line.repeat(300)).unwrap();
    let first = read(json!({"path": big})).await.unwrap();
    assert_eq!(first["truncated"], true);
    assert_eq!(first["text"].as_str().unwrap().len(), 256 * 1024);
    assert_eq!(
        (&first["lines"], &first["total_lines"]),
        (&json!(256), &json!(300))
    );
    let rest = read(json!({"path": big, "line": 257})).await.unwrap();
    assert_eq!(
        (&rest["lines"], &rest["truncated"]),
        (&json!(44), &json!(false))
    );
    node.stop().await;
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_lists_in_pages_by_name() {
    let root = ahjo_testkit::fresh_dir("files-pages");
    let node = node(&root, &[]).await;
    let names = |answer: &Value| -> Vec<String> {
        answer["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let list = |arguments: Value| node.call("file_list", arguments);
    let empty = list(json!({"path": root})).await.unwrap();
    assert!(names(&empty).is_empty() && empty.get("next_cursor").is_none());
    for name in ["a", "b", "c", "d", "e"] {
        std::fs::write(root.join(name), "").unwrap();
    }
    let whole = list(json!({"path": root})).await.unwrap();
    assert_eq!(names(&whole), ["a", "b", "c", "d", "e"]);
    assert!(whole.get("next_cursor").is_none(), "{whole}");
    let first = list(json!({"path": root, "limit": 2})).await.unwrap();
    assert_eq!(
        (names(&first), &first["next_cursor"]),
        (vec!["a".into(), "b".into()], &json!("b"))
    );
    // Added between pages: one before the cursor is not seen, one after is.
    std::fs::write(root.join("aa"), "").unwrap();
    std::fs::write(root.join("f"), "").unwrap();
    let second = list(json!({"path": root, "limit": 2, "cursor": "b"}))
        .await
        .unwrap();
    assert_eq!(
        (names(&second), &second["next_cursor"]),
        (vec!["c".into(), "d".into()], &json!("d"))
    );
    let last = list(json!({"path": root, "limit": 2, "cursor": "d"}))
        .await
        .unwrap();
    assert_eq!(names(&last), ["e", "f"]);
    assert!(last.get("next_cursor").is_none(), "{last}");
    for bad in [
        json!({"path": root, "cursor": "a/b"}),
        json!({"path": root, "limit": 0}),
    ] {
        assert_eq!(code(list(bad).await), "bad_request");
    }
    node.stop().await;
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_text_search_goes_on_from_its_cursor_losing_nothing() {
    let root = ahjo_testkit::fresh_dir("files-search-pages");
    let node = node(&root, &[]).await;
    std::fs::create_dir_all(root.join("b")).unwrap();
    let lines = |n: usize| (1..=n).map(|i| format!("needle {i}\n")).collect::<String>();
    std::fs::write(root.join("a.txt"), lines(150)).unwrap();
    std::fs::write(root.join("b/c.txt"), lines(100)).unwrap();
    std::fs::write(root.join("c.txt"), lines(30)).unwrap();
    let search = |cursor: Option<&str>| {
        let mut arguments = json!({"path": root, "query": "needle"});
        if let Some(cursor) = cursor {
            arguments["cursor"] = json!(cursor);
        }
        node.call("file_search", arguments)
    };
    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let page = search(cursor.as_deref()).await.unwrap();
        for found in page["matches"].as_array().unwrap() {
            let path = Path::new(found["path"].as_str().unwrap());
            let path = path
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            seen.push((path, found["line"].as_u64().unwrap()));
        }
        assert_eq!(
            page["truncated"],
            page.get("next_cursor").is_some(),
            "{page}"
        );
        match page.get("next_cursor") {
            Some(next) => cursor = Some(next.as_str().unwrap().to_owned()),
            None => break,
        }
    }
    let expected: Vec<(String, u64)> = [("a.txt", 150), ("b/c.txt", 100), ("c.txt", 30)]
        .into_iter()
        .flat_map(|(path, n)| (1..=n).map(move |line| (path.to_owned(), line)))
        .collect();
    assert_eq!(seen, expected, "every line once, in order");
    let first = search(None).await.unwrap();
    assert_eq!(first["matches"].as_array().unwrap().len(), 200);
    for bad in ["", "garbage", "x:a.txt", "3:"] {
        assert_eq!(code(search(Some(bad)).await), "bad_request", "{bad}");
    }
    node.stop().await;
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn recent_changes_say_when_there_are_more() {
    let root = ahjo_testkit::fresh_dir("files-recent-more");
    let node = node(&root, &[]).await;
    let (few, many) = (root.join("few"), root.join("many"));
    for (folder, count) in [(&few, 3), (&many, 45)] {
        std::fs::create_dir(folder).unwrap();
        for n in 0..count {
            std::fs::write(folder.join(format!("{n}.txt")), "x").unwrap();
        }
    }
    for (folder, shown, more) in [(&few, 3, false), (&many, 40, true)] {
        let recent = node
            .call("file_list_recent", json!({"path": folder}))
            .await
            .unwrap();
        assert_eq!(
            (
                recent["files"].as_array().unwrap().len(),
                &recent["truncated"]
            ),
            (shown, &json!(more))
        );
    }
    node.stop().await;
    std::fs::remove_dir_all(root).unwrap();
}
