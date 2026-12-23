//! A reader's rules were checked with one version of its program. With
//! another installed, or none found, nothing is shown as seen in a run, and a
//! note says so; opening the page again does not start the program again.
#![cfg(unix)]
use ahjo_testkit::{fresh_dir, node::Node, sessions};
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

fn install(program: &Path, body: &str) {
    let new = program.with_extension("new");
    std::fs::write(&new, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::rename(new, program).unwrap();
}

const LISTS: [&str; 6] = [
    "instructions",
    "skills",
    "hooks",
    "settings",
    "servers",
    "facts",
];

/// The lists of `shape` with a thing `seen` in a run in them, the version
/// left out.
fn seen(shape: &Value) -> Vec<&'static str> {
    let seen = |thing: &Value| thing["about"] != "version" && thing["basis"] == "observed";
    let of = |list: &&str| shape[*list].as_array().is_some_and(|l| l.iter().any(seen));
    LISTS.into_iter().filter(of).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn what_was_seen_in_another_version_is_not_shown_as_seen() {
    let home = fresh_dir("ahjo-harness-checked-home");
    let project = fresh_dir("ahjo-harness-checked").canonicalize().unwrap();
    std::fs::create_dir_all(home.join("bin")).unwrap();
    std::fs::create_dir_all(home.join(".gemini")).unwrap();
    std::fs::write(home.join(".gemini/GEMINI.md"), "Mine.\n").unwrap();
    let stop = json!({"one": {"Stop": [{"type": "command", "command": "true"}]}});
    let server = json!({"mcpServers": {"one": {"command": "true"}}});
    for (file, text) in [
        ("AGENTS.md", "The project's.\n".to_owned()),
        (".agents/hooks.json", stop.to_string()),
        (".agents/mcp_config.json", server.to_string()),
        (
            ".agents/skills/one/SKILL.md",
            "---\nname: one\ndescription: One.\n---\n".to_owned(),
        ),
    ] {
        let file = project.join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    let (agy, asked) = (home.join("bin/agy"), home.join("asked"));
    let says = |version: &str| format!("echo x >> {}\n{version}", asked.display());
    let times = || std::fs::read_to_string(&asked).map_or(0, |text| text.lines().count());

    let bin = home.join("bin");
    let config = format!("[harness]\nhome = {home:?}\npath = [{bin:?}, \"/usr/bin\", \"/bin\"]\n");
    let listings = &[sessions::LISTING, ahjo_harness::LISTING];
    let node = Node::start(listings, &config).await.unwrap();
    let shape = async |harness: &str| {
        let ask = json!({"harness": harness, "dir": project});
        node.call("harness_show_shape", ask).await.unwrap()
    };
    let version = |shape: &Value| {
        let facts = shape["facts"].as_array().unwrap();
        let fact = facts.iter().find(|f| f["about"] == "version").unwrap();
        (fact["value"].clone(), fact["basis"].clone())
    };

    // None is found, though the user's shell may find one.
    let none = shape("agy").await;
    assert_eq!(seen(&none), [""; 0], "{none:#}");
    assert_eq!(version(&none), (Value::Null, json!("unknown")));
    let note = none["notes"][0].as_str().unwrap();
    assert!(
        note.contains("not found") && note.contains("1.6.3"),
        "{note}"
    );

    // The one it was checked with.
    install(&agy, &says("echo 1.6.3"));
    for _ in 0..3 {
        let same = shape("agy").await;
        for list in ["instructions", "skills", "hooks", "servers", "facts"] {
            assert!(seen(&same).contains(&list), "{list}: {same:#}");
        }
        assert_eq!(version(&same), (json!("1.6.3"), json!("observed")));
        assert_eq!(same["notes"], json!([]));
    }
    assert_eq!(times(), 1, "asked again though nothing changed");

    // Updated while the node runs.
    install(&agy, &says("echo 1.7.0"));
    let other = shape("agy").await;
    assert_eq!(seen(&other), [""; 0], "{other:#}");
    assert_eq!(version(&other), (json!("1.7.0"), json!("observed")));
    let note = other["notes"][0].as_str().unwrap();
    assert!(note.contains("1.7.0") && note.contains("1.6.3"), "{note}");
    assert_eq!(times(), 2);

    // One that does not say, and one that never ends: waited for once, and
    // not for long.
    for (n, body) in [(3, "exit 1"), (4, "exec sleep 60")] {
        install(&agy, &says(body));
        for _ in 0..3 {
            let ask = tokio::time::timeout(Duration::from_secs(8), shape("agy"));
            let silent = ask.await.expect("the page waits for the program");
            assert_eq!(seen(&silent), [""; 0], "{silent:#}");
            assert_eq!(version(&silent), (Value::Null, json!("unknown")));
            assert!(silent["notes"][0].as_str().unwrap().contains("1.6.3"));
        }
        assert_eq!(times(), n, "{body}");
    }

    // The others, by the line each gives.
    for (harness, command, line) in [
        ("freehand", "freehand", "freehand 0.1.5"),
        (
            "grok",
            "grok",
            "grok 2.0.25 (d45bc0d81417, public 1.0.116) [unified]",
        ),
        ("pi", "pi", "1.10.0"),
    ] {
        install(&home.join("bin").join(command), &format!("echo '{line}'"));
        let same = shape(harness).await;
        assert_eq!(version(&same).1, "observed", "{same:#}");
        let notes = same["notes"].to_string();
        assert!(!notes.contains("checked with"), "{harness}: {notes}");
    }

    // Claude Code's reader says of nothing that it was seen in a run.
    let claude = shape("claude").await;
    assert!(claude["facts"].is_null(), "{claude:#}");
    node.stop().await;
    for d in [&home, &project] {
        std::fs::remove_dir_all(d).unwrap();
    }
}
