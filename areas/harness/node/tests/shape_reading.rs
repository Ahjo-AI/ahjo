//! A repository can put a link to a device, or a named pipe, where a harness
//! keeps a file. Every reader answers at once and says which file it left.
#![cfg(unix)]
use ahjo_testkit::{fresh_dir, node::Node, sessions};
use serde_json::{Value, json};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::Duration;

/// What stands where a file is looked for, and what is said of it.
const KINDS: [(&str, &str); 3] = [
    ("a link to a device that never ends", "no regular file"),
    ("a pipe that no one writes to", "no regular file"),
    ("a file over the size", "larger than 16 MB"),
];

/// Each harness's settings, hooks and servers, an instruction file and a
/// skill: those under `~/` the user's, the rest the project's.
const FILES: [(&str, &[&str]); 6] = [
    (
        "claude",
        &[
            ".claude/settings.json",
            ".mcp.json",
            "~/.claude.json",
            "CLAUDE.md",
            ".claude/rules/one.md",
            "sub/CLAUDE.md",
            ".claude/skills/one/SKILL.md",
        ],
    ),
    (
        "codex",
        &[
            "~/.codex/config.toml",
            "~/.codex/hooks.json",
            "~/.codex/AGENTS.md",
            "~/.codex/AGENTS.override.md",
            "AGENTS.md",
            "AGENTS.override.md",
            ".agents/skills/one/SKILL.md",
        ],
    ),
    (
        "agy",
        &[
            ".agents/hooks.json",
            "~/.gemini/config/mcp_config.json",
            "AGENTS.md",
            ".agents/skills/one/SKILL.md",
        ],
    ),
    (
        "freehand",
        &["~/.freehand/AGENTS.md", "~/.freehand/skills/one/SKILL.md"],
    ),
    (
        "grok",
        &[
            "~/.grok/config.toml",
            "~/.grok/hooks/one.json",
            "~/.claude.json",
            "~/.grok/AGENTS.md",
            "~/.grok/skills/one/SKILL.md",
        ],
    ),
    (
        "pi",
        &[
            "~/.pi/agent/settings.json",
            "~/.pi/agent/mcp.json",
            "AGENTS.md",
            "~/.pi/agent/skills/one/SKILL.md",
        ],
    ),
];

/// Here the program itself lists no skill for a device or a pipe, and the
/// reader says nothing either: Codex 0.179.0, Grok 2.0.25 and Pi 1.10.0, by a
/// real request. A file over the size they do read, so that one is named.
const PASSED_OVER: [(&str, &str); 3] = [
    ("codex", ".agents/skills/one/SKILL.md"),
    ("grok", "~/.grok/skills/one/SKILL.md"),
    ("pi", "~/.pi/agent/skills/one/SKILL.md"),
];

fn stand_in(kind: &str, at: &Path) {
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    if kind.contains("link") {
        std::os::unix::fs::symlink("/dev/zero", at).unwrap();
    } else if kind.contains("pipe") {
        let name = std::ffi::CString::new(at.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    } else {
        // Its bytes are all holes, so it takes no room on the disk.
        let file = std::fs::File::create(at).unwrap();
        file.set_len(16 * 1024 * 1024 + 1).unwrap();
    }
}

/// Whether a note names `file`, or a thing shown from it says why it is
/// without its text.
fn told(shape: &Value, file: &str, why: &str) -> bool {
    let notes = shape["notes"].as_array().unwrap();
    let items = ["instructions", "skills"].map(|list| shape[list].as_array().unwrap());
    // Claude Code has a limit of its own, and says that one.
    let said = |v: &Value| {
        let said = v.as_str().unwrap_or_default();
        said.contains(why) || (why.contains("16 MB") && said == "over 4 MiB")
    };
    notes.iter().any(|n| n.as_str().unwrap().contains(file))
        || items
            .into_iter()
            .flatten()
            .any(|i| i["path"] == file && said(&i["why"]))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_never_ends_is_named_and_not_read() {
    let home = fresh_dir("ahjo-harness-reading-home");
    let above = fresh_dir("ahjo-harness-reading").canonicalize().unwrap();
    let config = format!("[harness]\nhome = {home:?}\npath = []\n");
    let listings = &[sessions::LISTING, ahjo_harness::LISTING];
    let node = Node::start(listings, &config).await.unwrap();
    // Silent where it should speak, or the other way round.
    let mut wrong = vec![];
    for (harness, files) in FILES {
        for (n, written) in files.iter().enumerate() {
            for (k, (kind, why)) in KINDS.into_iter().enumerate() {
                let project = above.join(format!("{harness}-{n}-{k}"));
                std::fs::create_dir_all(project.join(".git/objects")).unwrap();
                std::fs::create_dir_all(project.join(".git/refs")).unwrap();
                std::fs::write(project.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
                let file = match written.strip_prefix("~/") {
                    Some(rest) => home.join(rest),
                    None => project.join(written),
                };
                stand_in(kind, &file);
                let case = format!("{harness}, {written} is {kind}");
                let ask = json!({"harness": harness, "dir": project});
                let answer = node.call("harness_show_shape", ask);
                let shape = tokio::time::timeout(Duration::from_secs(20), answer)
                    .await
                    .unwrap_or_else(|_| panic!("{case}: no answer"))
                    .unwrap();
                let passed_over = PASSED_OVER.contains(&(harness, written)) && k < 2;
                if told(&shape, &file.to_string_lossy(), why) == passed_over {
                    wrong.push(case);
                }
                std::fs::remove_file(&file).unwrap();
            }
        }
    }

    assert!(wrong.is_empty(), "{wrong:#?}");

    // A rule's import has no place of its own: a note names it. A link to a
    // device leads out of the repository, where no import goes.
    let project = above.join("import");
    std::fs::create_dir_all(project.join(".git")).unwrap();
    std::fs::write(project.join("AGENTS.md"), "See @[more](more.md).\n").unwrap();
    for (kind, why) in &KINDS[1..] {
        let file = project.join("more.md");
        stand_in(kind, &file);
        let ask = json!({"harness": "agy", "dir": project});
        let shape = node.call("harness_show_shape", ask).await.unwrap();
        let notes = shape["notes"].to_string();
        assert!(notes.contains(why) && notes.contains("more.md"), "{notes}");
        std::fs::remove_file(&file).unwrap();
    }

    // Nor is it waited for, or replaced, by an edit.
    let settings = home.join(".claude/settings.json");
    stand_in(KINDS[1].0, &settings);
    let edit = json!({"harness": "claude", "file": settings, "key": "model", "value": "y"});
    let refused = node.call("harness_edit_setting", edit);
    let refused = tokio::time::timeout(Duration::from_secs(20), refused).await;
    let refused = refused.expect("no answer to an edit").unwrap_err();
    assert!(refused.message.contains(KINDS[1].1), "{refused:?}");
    node.stop().await;
    for d in [&home, &above] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// The harness runs as the same user, so it gets nothing from the file. Codex
/// then reads the user's `AGENTS.md`, and in a project no other file (0.179.0,
/// by a real request).
#[tokio::test(flavor = "multi_thread")]
async fn a_file_without_permission_is_off_and_says_so() {
    use std::os::unix::fs::PermissionsExt;
    let home = fresh_dir("ahjo-harness-denied-home");
    let project = fresh_dir("ahjo-harness-denied").canonicalize().unwrap();
    std::fs::create_dir_all(project.join(".git")).unwrap();
    let kept = |file: &Path| {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "---\nname: one\ndescription: d\n---\nText.\n").unwrap();
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o000)).unwrap();
        std::fs::read(file).is_err()
    };
    let open = |file: &Path| {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "---\nname: one\ndescription: d\n---\nText.\n").unwrap();
    };
    let users = home.join(".codex");
    let mut denied = vec![
        ("codex", users.join("AGENTS.override.md")),
        ("codex", project.join("AGENTS.override.md")),
        ("claude", project.join("CLAUDE.md")),
        ("claude", project.join(".claude/rules/one.md")),
        ("claude", project.join("sub/CLAUDE.md")),
    ];
    // Root may read every file.
    denied.retain(|(_, file)| kept(file));
    let skill = home.join(".claude/skills/one/SKILL.md");
    let as_user = kept(&skill);
    open(&users.join("AGENTS.md"));
    open(&project.join("AGENTS.md"));
    open(&project.join(".claude/skills/one/SKILL.md"));

    let config = format!("[harness]\nhome = {home:?}\npath = []\n");
    let listings = &[sessions::LISTING, ahjo_harness::LISTING];
    let node = Node::start(listings, &config).await.unwrap();
    let mut shapes = std::collections::BTreeMap::new();
    for harness in ["claude", "codex"] {
        let ask = json!({"harness": harness, "dir": project});
        let shape = node.call("harness_show_shape", ask).await.unwrap();
        shapes.insert(harness, shape);
    }
    let item = |harness: &str, list: &str, file: &Path| {
        let all = shapes[harness][list].as_array().unwrap();
        let found = all.iter().find(|i| i["path"] == *file.to_string_lossy());
        found.cloned().unwrap_or(Value::Null)
    };
    for (harness, file) in &denied {
        let i = item(harness, "instructions", file);
        assert_eq!(i["load"], "off", "{file:?}: {i:#}");
        let why = i["why"].as_str().unwrap();
        assert!(why.contains("cannot read it: Permission denied"), "{why}");
    }
    if as_user {
        let main = item("codex", "instructions", &users.join("AGENTS.md"));
        assert_eq!(main["load"], "start", "{main:#}");
        let main = item("codex", "instructions", &project.join("AGENTS.md"));
        assert!(main.is_null(), "{main:#}");
        // A skill that could not be read keeps its name from no other.
        let good = item(
            "claude",
            "skills",
            &project.join(".claude/skills/one/SKILL.md"),
        );
        assert_eq!(good["load"], "start", "{good:#}");
    }
    node.stop().await;
    for d in [&home, &project] {
        std::fs::remove_dir_all(d).unwrap();
    }
}
