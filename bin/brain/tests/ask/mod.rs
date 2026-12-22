//! `brain ask`, with a coding agent the test writes: a shell script called
//! `claude`.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;

use serde_json::{Value, json};

use super::agent::Agent;
use super::corpus::{self, GOOD};
use super::{Duration, Home, Instant, PATIENCE, POLICY, Serving, holds};

/// Serves `home` with `script` as the only coding agent it finds.
pub(super) fn serve_with(home: &Home, script: &str, ask: &str) -> Serving {
    let bin = home.dir.path().join(".local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let at = home.dir.path().display();
    let script = format!("#!/bin/sh\ncat > '{at}/prompt'\necho \"$*\" > '{at}/flags'\n{script}\n");
    std::fs::write(bin.join("claude"), script).unwrap();
    std::fs::set_permissions(bin.join("claude"), PermissionsExt::from_mode(0o755)).unwrap();
    let file = home.config().join("main.toml");
    let config = std::fs::read_to_string(&file).unwrap();
    std::fs::write(
        &file,
        format!("{config}[brain.ask]\nagent = \"claude\"\n{ask}"),
    )
    .unwrap();
    serve(home)
}

/// Serves it with a PATH that has no real coding agent on it.
fn serve(home: &Home) -> Serving {
    let mut command = home.command(&["serve"]);
    command.env("PATH", "/usr/bin:/bin");
    home.serve_by(command)
}

/// A script that read with the brain's tool and answers `claims`.
fn answers(claims: &[Value], missing: &str) -> String {
    let answer = json!({"claims": claims, "missing": missing});
    let used = json!({"type": "tool_use", "name": "mcp__brain__show"});
    let log = [
        json!({"type": "assistant", "message": {"content": [used]}}),
        json!({"type": "result", "structured_output": answer}),
    ];
    format!("cat <<'END'\n{}\n{}\nEND", log[0], log[1])
}

fn claim(text: &str, page: &str, quote: &str) -> Value {
    json!({"claim": text, "sources": [{"page": page, "quote": quote}]})
}

fn told(home: &Home, name: &str) -> String {
    std::fs::read_to_string(home.dir.path().join(name)).unwrap()
}

#[test]
fn an_answer_has_only_claims_whose_words_are_in_the_brain() {
    let home = Home::new();
    corpus::write(&home.pages(), GOOD);
    home.write("brain.toml", POLICY);
    home.write(
        "knowledge/_inbox/rumour.md",
        "# Rumour\n\nThe yard is sold to a stranger.\n",
    );
    let script = answers(
        &[
            claim("Oak is cheap.", "[[boats]]", "Oak is cheap\nfor now."),
            claim("Oak is dear.", "boats", "Oak is very dear for now."),
            claim("Rope is dear.", "rope", "Then [[long-gone]] and [[crew]]."),
            claim("It is sold.", "rumour", "The yard is sold to a stranger."),
            claim("Made up.", "no-such-page", "Nothing of the kind is here."),
            json!({"claim": "Unsaid.", "sources": []}),
        ],
        "what teak costs",
    );
    let _serving = serve_with(&home, &script, "");
    let (out, err, code) = home.run(&["ask", "What", "does", "oak", "cost?"]);
    assert_eq!((err.as_str(), code), ("", 0), "{out}");
    let good = "Oak is cheap.\n  [[boats]]  \"Oak is cheap for now.\"\n\n\
                Not in the brain: what teak costs\n\nLeft out, as no page bears it out:\n";
    assert!(out.starts_with(good), "{out}");
    let left = [
        "Oak is dear. (boats does not have the words quoted)",
        "Rope is dear. (what rope says there no longer holds)",
        "It is sold. (rumour is in the inbox)",
        "Made up. (there is no page no-such-page)",
        "Unsaid. (it names no page)",
    ];
    holds(&out, &left);
    let answer = home.json(&["ask", "oak"]);
    let source = &answer["claims"][0]["sources"][0];
    assert_eq!(source["page"]["path"], "knowledge/boats/boats.md");
    assert_eq!(answer["unsupported"].as_array().unwrap().len(), 5);
    let asked = json!({"question": "oak"});
    assert_eq!(Agent::at(&home).calls("ask_context", asked), answer);

    // It has the question, and only the tools that read.
    holds(&told(&home, "prompt"), &["# The question\n\noak"]);
    holds(
        &told(&home, "flags"),
        &["/mcp/read\"", "--strict-mcp-config"],
    );
}

#[test]
fn a_brain_that_does_not_hold_it_says_so_and_a_failure_is_told_apart() {
    let home = Home::new();
    corpus::write(&home.pages(), GOOD);
    let _serving = serve_with(&home, &answers(&[], "anything about sails"), "");
    let (out, err, code) = home.run(&["ask", "Which sails?"]);
    let said = "The brain does not hold this.\n\nNot in the brain: anything about sails\n";
    assert_eq!((out.as_str(), err.as_str(), code), (said, "", 1));

    // The account's address, which Claude Code tells its model.
    let account = json!({"oauthAccount": {"emailAddress": "robin@example.invalid"}});
    std::fs::write(home.dir.path().join(".claude.json"), account.to_string()).unwrap();
    let script = home.dir.path().join(".local/bin/claude");
    let names = answers(&[], "who Robin@example.invalid is");
    std::fs::write(&script, format!("#!/bin/sh\ncat > /dev/null\n{names}\n")).unwrap();
    let (out, _, _) = home.run(&["ask", "Who am I?"]);
    holds(
        &out,
        &["Not in the brain: who [account address withheld] is"],
    );
    let (out, _, _) = home.run(&["ask", "Who is robin@example.invalid?"]);
    holds(&out, &["who Robin@example.invalid is"]);

    let unread = "echo '{\"structured_output\": {\"claims\": [], \"missing\": \"\"}}'";
    let other =
        "echo '{\"message\": {\"content\": [{\"type\": \"tool_use\", \"name\": \"Read\"}]}}'";
    for (does, why) in [
        // One that never reached the brain cannot say what it lacks.
        (unread, "claude read nothing"),
        (other, "claude used Read, which it was not given"),
        ("echo signed out >&2; exit 3", "signed out"),
    ] {
        std::fs::write(&script, format!("#!/bin/sh\ncat > /dev/null\n{does}\n")).unwrap();
        let (out, err, code) = home.run(&["ask", "Which sails?"]);
        assert_eq!((out.as_str(), code), ("", 1), "{err}");
        holds(&err, &[why, "brain search needs no agent"]);
    }
    std::fs::remove_file(&script).unwrap();
    let (_, err, code) = home.run(&["ask", "Which sails?"]);
    assert_eq!(code, 1);
    holds(
        &err,
        &["your own coding agent", "is not on the brain's machine"],
    );
}

/// Whoever asked may be gone; an agent then works for nobody.
#[test]
fn an_agent_ends_when_nobody_waits_for_it_any_more() {
    let home = Home::new();
    corpus::write(&home.pages(), GOOD);
    let at = home.dir.path().join("child");
    let script = format!(
        "sleep 600 &\necho $! > '{0}.new'; mv '{0}.new' '{0}'\nwait",
        at.display()
    );
    let _serving = serve_with(&home, &script, "");
    let mut asking = home.command(&["ask", "how is it steered"]).spawn().unwrap();
    let started = Instant::now();
    while !at.exists() {
        assert!(started.elapsed() < PATIENCE, "the agent never began");
        std::thread::sleep(Duration::from_millis(10));
    }
    let child = std::fs::read_to_string(&at).unwrap();
    let is_there = || {
        let mut look = std::process::Command::new("kill");
        look.args(["-0", child.trim()])
            .stderr(std::process::Stdio::null());
        look.status().unwrap().success()
    };
    assert!(is_there());
    asking.kill().unwrap();
    asking.wait().unwrap();
    while is_there() {
        assert!(started.elapsed() < PATIENCE, "it still works");
        std::thread::sleep(Duration::from_millis(10));
    }
}
