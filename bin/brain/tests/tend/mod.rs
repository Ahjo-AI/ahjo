//! `brain tend`: what the gardener does by itself, and on request.

#[cfg(unix)]
use super::ask::{answer_with, serve_with, told};
use super::{Home, Instant, NOTE, PATIENCE, holds, in_git};

const OVER: &str = "---\nkind: note\nsummary: \"Held once\"\nexpires: 2020-01-01\n---\n# Over\n";

fn turned_on(home: &Home, at: &str) {
    let file = home.config().join("main.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("{text}[brain.gardener]\nat = \"{at}\"\n")).unwrap();
}

#[test]
fn the_gardener_works_when_told_and_says_first_what_it_would_do() {
    let home = in_git(&[
        ("knowledge/boats/over.md", OVER),
        ("knowledge/boats/kept.md", NOTE),
    ]);
    let _serving = home.serve();
    let before = home.git(&["rev-parse", "HEAD"]);
    holds(
        &home.brain(&["tend"]),
        &["the gardener is off", "has not run"],
    );

    let trial = home.brain(&["tend", "now", "--dry-run"]);
    holds(&trial, &["it would do this", "knowledge/boats/over.md -> "]);
    assert_eq!(home.git(&["rev-parse", "HEAD"]), before);
    holds(&home.brain(&["tend"]), &["has not run"]);

    let done = home.json(&["tend", "now", "expiry"]);
    let moved = &done["jobs"][0]["last"]["done"][0];
    assert_eq!(moved["path"], "knowledge/boats/over.md");
    assert!(home.pages().join(moved["to"].as_str().unwrap()).exists());
    assert!(!home.pages().join("knowledge/boats/over.md").exists());
    assert_eq!(home.git(&["status", "--porcelain"]), "");
    holds(
        &home.brain(&["tend"]),
        &["ended well", "knowledge/boats/over.md -> "],
    );

    let (_, err, code) = home.run(&["tend", "now", "weeding"]);
    assert_eq!(code, 2);
    holds(&err, &["there is no job weeding", "expiry, sources"]);
}

/// One cut off by a stop is said by `brain status` until one ends well.
#[test]
fn the_gardener_makes_up_for_a_day_and_says_what_was_cut_off() {
    let home = in_git(&[("knowledge/boats/over.md", OVER)]);
    std::fs::create_dir_all(home.config().join("data")).unwrap();
    let began = r#"{"began":"2021-01-01T03:30:00Z","done":[],"left":[]}"#;
    // It worked once while the clock was ahead.
    let known = format!(
        r#"{{"worked":"2999-01-01T00:00:00Z","since":"2021-01-01T00:00:00Z","last":{{"expiry":{began}}}}}"#
    );
    let file = home.config().join("data/tending.json");
    std::fs::write(&file, &known).unwrap();
    {
        let _serving = home.serve();
        holds(
            &home.brain(&["status"]),
            &["The gardener failed: expiry", "stopped before it ended"],
        );
        assert!(home.pages().join("knowledge/boats/over.md").exists());
    }
    // It was off, and turned on again it makes up for no day before that.
    assert!(
        !std::fs::read_to_string(&file)
            .unwrap()
            .contains("\"since\":\"2021")
    );

    std::fs::write(&file, known).unwrap();
    turned_on(&home, "03:30");
    let _serving = home.serve();
    let started = Instant::now();
    while home.pages().join("knowledge/boats/over.md").exists() {
        assert!(started.elapsed() < PATIENCE, "it never worked");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    while home.brain(&["status"]).contains("The gardener") {
        assert!(started.elapsed() < PATIENCE, "it still says it failed");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// The user's agent proposes what an instruction in the brain asks for, and
/// the server makes of it what the instruction allows.
#[cfg(unix)]
#[test]
fn an_agent_tends_as_the_brain_says() {
    let tidy = "---\ngiven: inbox\nmay: [move]\nfolders: [knowledge]\n---\nPlace each note.\n";
    let home = in_git(&[
        ("knowledge/kept.md", NOTE),
        (
            "knowledge/boats/boats.md",
            "---\nkind: topic\nsummary: Boats.\n---\n# Boats\n",
        ),
        ("knowledge/_inbox/rope.md", NOTE),
        ("tending/tidy.md", tidy),
        ("tending/wrong.md", "Do as you like.\n"),
        ("tending/expiry.md", tidy),
    ]);
    let policy = std::fs::read_to_string(home.pages().join("brain.toml")).unwrap();
    let with = match policy.contains("[tending]") {
        true => policy.replace("[tending]", "[tending]\ninstructions = \"tending\""),
        false => format!("{policy}\n[tending]\ninstructions = \"tending\"\n"),
    };
    home.write("brain.toml", &with);
    home.git(&["commit", "-qam", "Instructions"]);

    let change = |page: &str, action: &str, to: &str| {
        serde_json::json!({
            "page": page, "action": action, "edits": [{"old": "Kept", "new": "Lost"}],
            "text": "", "to": to, "why": "It is about boats.",
        })
    };
    let answer = serde_json::json!({
        "changes": [
            change("[[rope]]", "move", "knowledge/boats/rope.md"),
            change("kept", "edit", ""),
        ],
        "left": [{"page": "kept", "why": "It may\n  change  all: \u{1b}[2Jbe old."}],
    });
    let _serving = serve_with(&home, &answer_with(&answer), "");
    holds(
        &home.brain(&["tend"]),
        &[
            "tidy: has your agent do what tending/tidy.md says, each day",
            "wrong: as tending/wrong.md says",
            "cannot be followed",
        ],
    );

    let done = home.brain(&["tend", "now", "tidy"]);
    holds(
        &done,
        &[
            "move    knowledge/_inbox/rope.md -> knowledge/boats/rope.md: It is about boats.",
            "stays   kept: It may change all: [2Jbe old.",
            "stays   kept: tidy may not edit",
        ],
    );
    assert!(home.pages().join("knowledge/boats/rope.md").exists());
    holds(
        &told(&home, "prompt"),
        &[
            "- knowledge/_inbox/rope.md",
            "Place each note.",
            "at most 10 pages",
            "Today is 2",
        ],
    );
    holds(
        &told(&home, "flags"),
        &["/mcp/read\"", "--strict-mcp-config"],
    );

    // With nothing new in the inbox no agent is asked.
    std::fs::remove_file(home.dir.path().join("prompt")).unwrap();
    holds(
        &home.brain(&["tend", "now", "tidy"]),
        &["no page to change"],
    );
    assert!(!home.dir.path().join("prompt").exists());

    let (out, _, code) = home.run(&["tend", "now"]);
    assert_eq!(code, 1, "{out}");
    holds(&out, &["wrong", "failed"]);
    // One with the name of a job of the program says nothing for that job.
    holds(
        &out,
        &[
            "expiry: moves what",
            "tending/expiry.md: as tending/expiry.md says",
        ],
    );
    holds(
        &home.brain(&["status"]),
        &["The gardener failed: ", "wrong, begun "],
    );
}

/// A server that stops at night ends the agent, and nothing is changed.
#[cfg(unix)]
#[test]
fn a_server_that_stops_waits_for_no_agent() {
    let tidy = "---\nmay: edit\nfolders: knowledge\n---\nTidy up.\n";
    let home = in_git(&[("knowledge/kept.md", NOTE), ("tending/tidy.md", tidy)]);
    let policy = std::fs::read_to_string(home.pages().join("brain.toml")).unwrap();
    home.write(
        "brain.toml",
        &format!("{policy}\n[tending]\ninstructions = \"tending\"\n"),
    );
    home.git(&["commit", "-qam", "Instructions"]);
    std::fs::create_dir_all(home.config().join("data")).unwrap();
    let file = home.config().join("data/tending.json");
    std::fs::write(&file, r#"{"since":"2021-01-01T00:00:00Z","worked":null}"#).unwrap();
    let before = home.git(&["rev-parse", "HEAD"]);

    let at = "[brain.gardener]\nat = \"03:30\"\n";
    let mut serving = serve_with(&home, "exec sleep 600", at);
    let started = Instant::now();
    while !home.dir.path().join("flags").exists() {
        assert!(started.elapsed() < PATIENCE, "the agent never began");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let (_, err, code) = home.run(&["tend", "now"]);
    assert_eq!(code, 1, "{err}");
    holds(&err, &["the gardener is working now"]);
    let pid = serving.0.id().to_string();
    let sent = std::process::Command::new("kill").arg(&pid).status();
    assert!(sent.unwrap().success());
    serving.0.wait().unwrap();
    let known = std::fs::read_to_string(&file).unwrap();
    holds(&known, &["the server stopped before it ended"]);
    assert_eq!(home.git(&["rev-parse", "HEAD"]), before);
}

/// A server that is killed right after the commit knows by it that the
/// instruction was followed, and gives its agent none of that again.
#[cfg(unix)]
#[test]
fn what_was_committed_as_the_server_died_is_not_done_again() {
    let tidy = "---\ngiven: changed\nmay: edit\nfolders: knowledge\n---\nTidy up.\n";
    let home = in_git(&[("knowledge/boats/kept.md", NOTE), ("tending/tidy.md", tidy)]);
    let policy = std::fs::read_to_string(home.pages().join("brain.toml")).unwrap();
    home.write(
        "brain.toml",
        &format!("{policy}\n[tending]\ninstructions = \"tending\"\n"),
    );
    home.git(&["commit", "-qam", "Instructions"]);
    let start = home.git(&["rev-parse", "HEAD"]);
    home.write("knowledge/boats/kept.md", &format!("{NOTE}\nTidy.\n"));
    home.git(&["commit", "-qam", "Tend: tidy"]);
    let own = home.git(&["rev-parse", "HEAD"]);
    std::fs::create_dir_all(home.config().join("data")).unwrap();
    let known = serde_json::json!({
        "since": null, "worked": null,
        "last": {"tidy": {"began": "2030-01-01T00:00:00Z", "done": [], "left": []}},
        "followed": {"tidy": {
            "day": "2029-12-31", "commit": start.trim(), "own": null,
            "begun": {"day": "2030-01-01", "commit": start.trim(), "unread": []},
        }},
    });
    std::fs::write(home.config().join("data/tending.json"), known.to_string()).unwrap();

    // Any answer of this agent is nonsense, so it fails when it is asked.
    let _serving = serve_with(&home, "echo well", "");
    assert!(!home.brain(&["status"]).contains("The gardener failed"));
    holds(&home.brain(&["tend"]), &[&format!("commit {}", own.trim())]);
    holds(
        &home.brain(&["tend", "now", "tidy"]),
        &["no page to change"],
    );

    home.write("knowledge/boats/kept.md", &format!("{NOTE}\nMine.\n"));
    home.git(&["commit", "-qam", "Mine"]);
    let before = home.git(&["rev-parse", "HEAD"]);
    let (out, _, code) = home.run(&["tend", "now", "tidy"]);
    assert_eq!(code, 1, "{out}");
    holds(&out, &["failed", "claude"]);
    assert_eq!(home.git(&["rev-parse", "HEAD"]), before);

    // A commit titled alike is not taken for what that run would have done.
    home.write("knowledge/boats/kept.md", &format!("{NOTE}\nMine too.\n"));
    home.git(&["commit", "-qam", "Tend: tidy"]);
    holds(&home.brain(&["status"]), &["The gardener failed: tidy"]);
    let (out, _, code) = home.run(&["tend", "now", "tidy"]);
    assert_eq!(code, 1, "{out}");
}
