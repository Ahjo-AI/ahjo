//! `brain ask`, with a coding agent the test writes: a shell script called
//! `claude`.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::agent::Agent;
use super::corpus::{self, GOOD};
use super::{Duration, Home, Instant, PATIENCE, POLICY, Serving, holds, in_git};

/// Serves `home` with `script` as the only coding agent it finds.
/// `stays` in it waits until the home has a file `go`, and ends the agent
/// once there is no home.
pub(super) fn serve_with(home: &Home, script: &str, ask: &str) -> Serving {
    let bin = home.dir.path().join(".local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let at = home.dir.path().display();
    let script = format!(
        "#!/bin/sh\nstays() {{ while [ ! -e '{at}/go' ]; do [ -d '{at}' ] || exit 5; sleep 0.1; done; }}\n\
         cat > '{at}/prompt'\necho \"$*\" > '{at}/flags'\n{script}\n"
    );
    std::fs::write(bin.join("claude"), script).unwrap();
    std::fs::set_permissions(bin.join("claude"), PermissionsExt::from_mode(0o755)).unwrap();
    let file = home.file();
    let config = std::fs::read_to_string(&file).unwrap();
    std::fs::write(
        &file,
        format!("{config}[brain.ask]\nagent = \"claude\"\n{ask}"),
    )
    .unwrap();
    serve(home)
}

/// Puts a coding agent `name` that `does` this on the brain's machine. It
/// leaves its flags in the file `name`.
pub(super) fn installs(home: &Home, name: &str, does: &str) {
    let bin = home.dir.path().join(".local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let at = home.dir.path().display();
    let script = format!("#!/bin/sh\ncat > /dev/null\necho \"$*\" > '{at}/{name}'\n{does}\n");
    std::fs::write(bin.join(name), script).unwrap();
    std::fs::set_permissions(bin.join(name), PermissionsExt::from_mode(0o755)).unwrap();
}

/// Serves it with a PATH that has no real coding agent on it.
pub(super) fn serve(home: &Home) -> Serving {
    let mut command = home.command(&["serve"]);
    command.env("PATH", "/usr/bin:/bin");
    home.serve_by(command)
}

/// A script that read with the brain's tool and answers `claims`.
fn answers(claims: &[Value], missing: &str) -> String {
    answer_with(&json!({"claims": claims, "missing": missing}))
}

pub fn answer_with(answer: &Value) -> String {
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

pub fn told(home: &Home, name: &str) -> String {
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
    let good = "Oak is cheap.\n  [[boats]]  \"Oak is cheap for now.\"\n    \
                whose words is not known, nor when\n\n\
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
    assert_eq!(Agent::at(&home).calls("brain_ask", asked), answer);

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
        &[
            "this needs a coding agent on the brain's computer",
            "Its settings name claude ([brain.ask]), which is not installed there",
        ],
    );
}

/// An agent that never answers, and the file it writes the process id of a
/// program it started to.
pub(super) fn never_answers(home: &Home) -> (Serving, PathBuf) {
    let at = home.dir.path().join("child");
    let script = format!(
        "stays &\necho $! > '{0}.new'; mv '{0}.new' '{0}'\nwait",
        at.display()
    );
    (serve_with(home, &script, ""), at)
}

/// Waits until the agent began, runs `then`, and waits until what the agent
/// started has ended.
pub(super) fn ends_after(at: &Path, then: impl FnOnce()) {
    let started = Instant::now();
    while !at.exists() {
        assert!(started.elapsed() < PATIENCE, "the agent never began");
        std::thread::sleep(Duration::from_millis(10));
    }
    let child = std::fs::read_to_string(at).unwrap();
    let is_there = || {
        let mut look = std::process::Command::new("kill");
        look.args(["-0", child.trim()])
            .stderr(std::process::Stdio::null());
        look.status().unwrap().success()
    };
    assert!(is_there());
    then();
    while is_there() {
        assert!(started.elapsed() < PATIENCE, "it still works");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Whoever asked may be gone; an agent then works for nobody.
#[test]
fn an_agent_ends_when_nobody_waits_for_it_any_more() {
    let home = Home::new();
    corpus::write(&home.pages(), GOOD);
    let (_serving, at) = never_answers(&home);
    let mut asking = home.command(&["ask", "how is it steered"]).spawn().unwrap();
    ends_after(&at, || {
        asking.kill().unwrap();
        asking.wait().unwrap();
    });
}

/// Over `brain mcp`, a question being answered holds up no other call, and
/// cancelling it ends its agent (ahjo-pwjo), one with a key too, though that
/// one goes on when its caller only leaves (ahjo-k1dq.8).
#[test]
fn a_question_over_mcp_holds_up_no_call_and_can_be_cancelled() {
    for asked in [
        json!({"question": "how is it steered"}),
        json!({"question": "how is it steered", "key": "steering"}),
    ] {
        let home = Home::new();
        corpus::write(&home.pages(), GOOD);
        let (_serving, at) = never_answers(&home);
        let mut agent = Agent::at(&home);
        // `brain mcp` learns from the list which tools only read.
        agent.lists();
        let question = agent.begins("brain_ask", asked);
        ends_after(&at, || {
            agent.calls("brain_search", json!({"query": "oak"}));
            agent.says(
                &json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                "params": {"requestId": question}}),
            );
        });
        // The cancelled call is never answered: the next answer is the next call's.
        agent.calls("brain_search", json!({"query": "oak"}));
    }
}

/// A client that gives up before the answer picks it up with the question's
/// key, and the agent is started once.
#[test]
fn a_slow_answer_is_picked_up_with_its_key() {
    let home = Home::new();
    corpus::write(&home.pages(), GOOD);
    let at = home.dir.path().display().to_string();
    let answers = answers(
        &[claim("Oak is cheap.", "boats", "Oak is cheap for now.")],
        "",
    );
    let script = format!("echo began >> '{at}/runs'\nstays\n{answers}");
    let _serving = serve_with(&home, &script, "");
    let asked = json!({"question": "oak", "key": "wood"});
    // One caller leaves without a word, as a chat's client does.
    let mut gone = Agent::at(&home);
    gone.lists();
    gone.begins("brain_ask", asked.clone());
    let runs = home.dir.path().join("runs");
    let started = Instant::now();
    while !runs.exists() {
        assert!(started.elapsed() < PATIENCE, "the agent never began");
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(gone);

    let mut agent = Agent::at(&home);
    let running = agent.calls("brain_ask", asked.clone());
    holds(
        running["running"].as_str().unwrap(),
        &["brain_ask again", "the key wood"],
    );
    assert_eq!(running.as_object().unwrap().len(), 1, "{running}");
    std::fs::write(home.dir.path().join("go"), "").unwrap();
    let answer = agent.calls("brain_ask", asked.clone());
    assert_eq!(answer["claims"][0]["text"], "Oak is cheap.");
    assert_eq!(agent.calls("brain_ask", asked), answer);
    let other = json!({"question": "rope", "key": "wood"});
    let (code, why) = agent.refused("brain_ask", other);
    assert_eq!(code, "bad_request");
    holds(&why, &["used for another question"]);
    assert_eq!(std::fs::read_to_string(runs).unwrap(), "began\n");
}

/// The agent that answers names a page and quotes it; the day and whose the
/// words are come from the brain, whatever the agent says of them.
#[test]
fn an_answer_says_when_its_words_were_written_and_whose_they_are() {
    let home = in_git(GOOD);
    let entry = "---\nkind: note\nsummary: \"The yard\"\nupdated: 2031-02-05\n---\n# Yard\n\n\
        - 2031-02-03: the crane was mended again\n";
    home.write("knowledge/boats/yard.md", entry);
    home.write(
        "evidence/user-notes/glass.md",
        "---\nkind: user-note\nsummary: \"Glass\"\norigin: ahjo-brain\n---\n# Glass\n\n\
         The glass fogs at dawn.\n",
    );
    home.commit_at("2031-02-05T12:00:00Z", "Write them down");
    let mut forged = claim("It was mended.", "yard", "the crane was mended again");
    forged["sources"][0]["said_on"] = json!("1999-01-01");
    forged["sources"][0]["whose"] = json!("user");
    let script = answers(
        &[
            forged,
            claim("It fogs.", "glass", "The glass fogs at dawn."),
        ],
        "",
    );
    let _serving = serve_with(&home, &script, "");
    let answer = home.json(&["ask", "yard"]);
    let source = |at: usize| answer["claims"][at]["sources"][0].clone();
    let told = |source: Value| {
        let get = |name: &str| source[name].as_str().map(str::to_owned);
        (get("whose").unwrap(), get("said_on"), get("on_page_since"))
    };
    let day = |day: &str| Some(day.to_owned());
    assert_eq!(
        told(source(0)),
        ("unknown".into(), day("2031-02-03"), day("2031-02-05"))
    );
    assert_eq!(told(source(1)), ("unknown".into(), None, day("2031-02-05")));
    holds(
        &home.brain(&["ask", "yard"]),
        &[
            "\"the crane was mended again\"\n    of 2031-02-03, on the page since 2031-02-05; whose words is not known\n",
            "\"The glass fogs at dawn.\"\n    whose words is not known, nor when; on the page since 2031-02-05\n",
        ],
    );
}

/// Claude Code's own last event with its limit used up.
pub(super) const CLAUDE_USED_UP: &str = r#"echo '{"type":"result","is_error":true,"api_error_status":429,"api_error":"usage_limit_reached","result":"You hit your limit, resets 11pm"}'; exit 1"#;
const CODEX_USED_UP: &str = r#"echo '{"type":"turn.failed","error":{"message":"You have hit your usage limit. Try again at 4:45 PM."}}'; exit 1"#;

/// Both agents on the brain's machine, neither named in its file: Codex
/// answers while the limit of Claude Code is used up, and only then
/// (ahjo-pfj4).
#[test]
fn the_other_agent_answers_while_the_limit_of_the_first_is_used_up() {
    let home = Home::new();
    corpus::write(&home.pages(), GOOD);
    let agent = |name: &str, does: &str| installs(&home, name, does);
    let file = home.file();
    let config = std::fs::read_to_string(&file).unwrap();
    let set = |more: &str| std::fs::write(&file, format!("{config}[brain.ask]\n{more}")).unwrap();
    let ask = || home.run(&["ask", "What does heartwood cost?"]);
    let was_asked = |name: &str| std::fs::remove_file(home.dir.path().join(name)).is_ok();
    let logged = || std::fs::read_to_string(home.dir.path().join("server-said")).unwrap();

    let answer = json!({"claims": [claim("Oak is cheap.", "boats", "Oak is cheap for now.")],
        "missing": ""});
    let used = json!({"type": "item.completed",
        "item": {"type": "mcp_tool_call", "server": "brain", "tool": "brain_show"}});
    let codex = format!("echo '{used}'\necho '{answer}' > answer.json");
    agent("claude", CLAUDE_USED_UP);
    agent("codex", &codex);
    set("model = \"opus\"\neffort = \"max\"\n");
    let serving = serve(&home);
    let (out, err, code) = ask();
    assert_eq!((err.as_str(), code), ("", 0), "{out}");
    holds(&out, &["Oak is cheap."]);
    holds(&told(&home, "claude"), &["--model opus", "--effort max"]);
    let flags = told(&home, "codex");
    assert!(!flags.contains("opus") && !flags.contains("max"), "{flags}");
    assert!(was_asked("claude") && was_asked("codex"));

    // Neither can.
    for (does, why) in [
        (CODEX_USED_UP, "the limit of codex is used up"),
        ("echo signed out >&2; exit 3", "signed out"),
    ] {
        agent("codex", does);
        let (_, err, code) = ask();
        assert_eq!(code, 1);
        let first = "the limit of claude is used up: You hit your limit, resets 11pm";
        holds(
            &err,
            &[first, why, "brain search needs no agent", "brain_search"],
        );
        assert!(was_asked("codex"));
    }
    // Another failure is told as it is, by the one that failed.
    agent("claude", "echo about heartwood >&2; exit 4");
    let (_, err, code) = ask();
    assert_eq!(code, 1);
    holds(&err, &["claude gave no answer", "about heartwood"]);
    assert!(!was_asked("codex"));
    let log = logged();
    for said in [
        "the limit of claude is used up",
        "the limit of codex is used up",
        "codex gave no answer (exit status: 3)",
        "claude gave no answer (exit status: 4)",
    ] {
        assert!(log.contains(said), "{said}: {log}");
    }
    assert!(!log.contains("heartwood"), "{log}");
    drop(serving);

    // The file names one, so the other is not asked.
    agent("claude", CLAUDE_USED_UP);
    agent("codex", &codex);
    set("agent = \"claude\"\n");
    let serving = serve(&home);
    let (_, err, code) = ask();
    assert_eq!(code, 1);
    holds(
        &err,
        &[
            "the limit of claude is used up",
            "brain search needs no agent",
        ],
    );
    assert!(!was_asked("codex"));
    drop(serving);

    // Both answer within the one time limit: Codex has what Claude left.
    agent("claude", &format!("sleep 2; {CLAUDE_USED_UP}"));
    agent("codex", "sleep 60");
    set("seconds = 10\n");
    let _serving = serve(&home);
    let (_, err, code) = ask();
    assert_eq!(code, 1);
    holds(&err, &["the limit of claude is used up"]);
    let (_, had) = (err.split_once("codex did not answer within ")).expect(&err);
    let had: u64 = had.split_once(" s").unwrap().0.parse().unwrap();
    assert!(had <= 8, "{err}");
}
