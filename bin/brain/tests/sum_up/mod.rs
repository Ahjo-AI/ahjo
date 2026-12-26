//! `brain sum-up`, with the fake coding agent of `brain ask`.
#![cfg(unix)]

use serde_json::{Value, json};

use super::ask::{
    CLAUDE_USED_UP, answer_with, ends_after, installs, never_answers, serve, serve_with, told,
};
use super::{Home, holds, in_git};

const SPAN: [&str; 6] = [
    "--from",
    "2031-02-01",
    "--to",
    "2031-02-21",
    "--zone",
    "UTC",
];

fn span() -> Value {
    json!({"from": "2031-02-01", "to": "2031-02-21", "zone": "UTC"})
}

fn page(summary: &str, body: &str) -> String {
    format!("---\nkind: note\nsummary: \"{summary}\"\n---\n# Page\n\n{body}\n")
}

/// A brain with three weeks of changes, and a commit before and after them.
fn changed() -> Home {
    let home = in_git(&[]);
    let desk = "---\nkind: research\norigin: desk\nsummary: \"Asked\"\n---\n# Which wood\n\nOak, says the desk.\n";
    home.write(
        "knowledge/boats/oak.md",
        &page("Oak", "Oak is cheap for now. Pine never lasts."),
    );
    home.write(
        "knowledge/boats/sail.md",
        &page("Sail", "The sail is made of hemp."),
    );
    home.write(
        "knowledge/boats/crane.md",
        &page("Crane", "The crane lifts nine tons."),
    );
    home.commit_at("2031-01-10T12:00:00Z", "Before");
    // Written and corrected within the days.
    home.write(
        "knowledge/boats/tar.md",
        &page("Tar", "Tar dries in a single day."),
    );
    home.commit_at("2031-02-03T12:00:00Z", "Of tar");
    home.write(
        "knowledge/boats/tar.md",
        &page("Tar", "Tar dries in three whole weeks."),
    );
    home.write(
        "knowledge/boats/oak.md",
        &page("Oak", "Oak costs twice what it did. Pine never lasts."),
    );
    home.write("evidence/desk-wood.md", desk);
    home.write(
        "knowledge/_inbox/rumour.md",
        &page("Rumour", "The yard is sold to a stranger."),
    );
    home.git(&["mv", "knowledge/boats/crane.md", "knowledge/boats/hoist.md"]);
    home.git(&["rm", "-q", "knowledge/boats/sail.md"]);
    home.commit_at("2031-02-10T12:00:00Z", "Correct it");
    home.write(
        "knowledge/boats/oak.md",
        &page("Oak", "Oak is not to be had at all."),
    );
    home.commit_at("2031-03-01T12:00:00Z", "After");
    home
}

fn stated(statement: &str, page: &str, quote: &str, given: &[&str]) -> Value {
    let at = given.iter().position(|it| *it == page).unwrap() + 1;
    json!({"statement": statement, "page": at, "quote": quote})
}

/// The pages in the order they are given: those that lost words, then the new.
const GIVEN: [&str; 3] = ["oak", "sail", "tar"];

#[test]
fn a_statement_stands_only_on_words_that_its_page_had_at_that_end_of_the_days() {
    let home = changed();
    let says = |statement, page, quote| stated(statement, page, quote, &GIVEN);
    let answer = json!({
        "changed": [
            {"was": says("Oak is cheap.", "oak", "Oak is cheap for now."),
             "now": says("Oak costs double.", "oak", "Oak costs twice what it did.")},
            {"was": says("The sail is hemp.", "sail", "The sail is made of hemp."), "now": null},
            // Never held when the days began.
            {"was": says("Tar dries in a day.", "tar", "Tar dries in a single day."),
             "now": says("Tar takes weeks.", "tar", "Tar dries in three whole weeks.")},
            {"was": says("Pine rots.", "oak", "Pine never lasts."), "now": null},
            // As it is today, and not as the days ended.
            {"was": says("Oak was sold.", "oak", "Oak is cheap for now."),
             "now": says("Oak is out.", "oak", "Oak is not to be had at all.")},
        ],
        "new": [
            says("Tar takes three weeks.", "tar", "Tar dries in three\nwhole weeks."),
            says("Pine is weak.", "oak", "Pine never lasts."),
            says("Tar is quick.", "tar", "Tar dries in a single day."),
            json!({"statement": "From nowhere.", "page": 9, "quote": "Nothing of the kind."}),
        ],
    });
    let _serving = serve_with(&home, &answer_with_no_tool(&answer), "");
    let summed = home.call("span_sum_up", &json!({"span": span()}));

    assert_eq!(summed["span"], span());
    let changed = summed["changed"].as_array().unwrap();
    assert_eq!(changed.len(), 2, "{summed}");
    assert_eq!(
        changed[0]["was"],
        json!({"text": "Oak is cheap.", "path": "knowledge/boats/oak.md", "title": "Page",
            "is_there": true, "quote": "Oak is cheap for now."})
    );
    assert_eq!(changed[0]["now"]["text"], "Oak costs double.");
    assert_eq!(changed[1]["was"]["is_there"], false);
    assert!(changed[1].get("now").is_none());
    let new = summed["new"].as_array().unwrap();
    assert_eq!(new.len(), 1, "{summed}");
    let left = (summed["unsupported"].as_array().unwrap().iter())
        .map(|one| one["why"].to_string())
        .collect::<Vec<_>>();
    let why = [
        "tar.md was not there when the days began",
        "oak.md still has the words quoted",
        "when the days ended: knowledge/boats/oak.md does not have the words quoted",
        "oak.md had the words quoted before",
        "when the days ended: knowledge/boats/tar.md does not have the words quoted",
        "it was given no page 9",
    ];
    assert_eq!(left.len(), why.len(), "{left:?}");
    for (left, why) in left.iter().zip(why) {
        holds(left, &[why]);
    }
    assert_eq!(
        summed["read"],
        json!({"pages": 3, "cut": [], "left_out": [], "desk_records": 1, "inbox": 1,
            "unchanged": 1, "reordered": 0})
    );

    // It is given the words that changed and no tools.
    let prompt = told(&home, "prompt");
    holds(
        &prompt,
        &[
            "=== Page 1: Page, a page that changed\n--- GONE\nOak is cheap for now. Pine never lasts.\n--- STILL\nPine never lasts.\n--- CAME\n",
            "=== Page 2: Page, a page that was deleted\n",
            "=== Page 3: Page, a new page\n",
        ],
    );
    for absent in [
        "single day",
        "says the desk",
        "nine tons",
        "a stranger",
        "not to be had",
    ] {
        assert!(!prompt.contains(absent), "{absent}: {prompt}");
    }
    let flags = told(&home, "flags");
    assert!(!flags.contains("--mcp-config"), "{flags}");
    // Nothing is written into the brain.
    assert_eq!(home.git(&["status", "--porcelain"]), "");

    let (out, err, code) = home.run(&[&["sum-up"], &SPAN[..]].concat());
    assert_eq!((err.as_str(), code), ("", 0), "{out}");
    holds(
        &out,
        &[
            "2031-02-01 to 2031-02-21, UTC\n\nNo longer true:\n\nOak is cheap.\n    knowledge/boats/oak.md  \"Oak is cheap for now.\"\n  now: Oak costs double.\n",
            "knowledge/boats/sail.md (deleted)  \"The sail",
            "New:\n\nTar takes three weeks.\n",
            "Left out, as no page bears it out:\n  Tar dries in a day. Now: Tar takes weeks. (",
            "Read: the changed words of 3 page(s)\nNot read: 1 desk record(s), 1 page(s) in the inbox, 1 page(s) that say what they said",
        ],
    );
}

/// A page deleted in the days is gone, though another was moved to its path.
#[test]
fn a_deleted_page_is_not_the_one_that_has_its_path_now() {
    let home = in_git(&[]);
    let (sail, crane) = ("knowledge/boats/sail.md", "knowledge/boats/crane.md");
    home.write(sail, &page("Sail", "The sail is made of hemp."));
    home.write(crane, &page("Crane", "The crane lifts nine tons."));
    home.commit_at("2031-01-10T12:00:00Z", "Before");
    home.git(&["rm", "-q", sail]);
    home.commit_at("2031-02-03T12:00:00Z", "No sail");
    home.git(&["mv", crane, sail]);
    home.commit_at("2031-02-10T12:00:00Z", "The crane in its place");
    let was = json!({"statement": "The sail is hemp.", "page": 1,
        "quote": "The sail is made of hemp."});
    let answer = json!({"changed": [{"was": was, "now": null}], "new": []});
    let _serving = serve_with(&home, &answer_with_no_tool(&answer), "");
    let summed = home.call("span_sum_up", &json!({"span": span()}));
    let was = &summed["changed"][0]["was"];
    assert_eq!(
        (&was["path"], &was["is_there"]),
        (&json!(sail), &json!(false)),
        "{summed}"
    );
}

/// What an agent prints that used no tool.
fn answer_with_no_tool(answer: &Value) -> String {
    let said = answer_with(answer);
    let lines = said.lines().filter(|line| !line.contains("tool_use"));
    lines.collect::<Vec<_>>().join("\n")
}

#[test]
fn nothing_to_say_a_failure_and_no_agent_are_told_apart() {
    let home = changed();
    let at = home.dir.path().display().to_string();
    let nothing = answer_with_no_tool(&json!({"changed": [], "new": []}));
    let script = format!("echo began >> '{at}/runs'\n{nothing}");
    let _serving = serve_with(&home, &script, "");
    let sum_up = || home.run(&[&["sum-up"], &SPAN[..]].concat());
    let (out, err, code) = sum_up();
    assert_eq!((err.as_str(), code), ("", 1));
    holds(&out, &["There is nothing to say of these days."]);
    assert_eq!(told(&home, "runs"), "began\n");

    // Days without a change cost no agent.
    let quiet = json!({"from": "2031-01-20", "to": "2031-01-25", "zone": "UTC"});
    let summed = home.call("span_sum_up", &json!({ "span": quiet }));
    assert_eq!(
        (&summed["new"], &summed["read"]["pages"]),
        (&json!([]), &json!(0))
    );
    assert_eq!(told(&home, "runs"), "began\n");

    // Page text may talk the agent into a tool; the answer is then not used.
    let program = home.dir.path().join(".local/bin/claude");
    let other = answer_with(&json!({"changed": [], "new": []}));
    for (does, why) in [
        ("echo signed out >&2; exit 3".to_owned(), "signed out"),
        (other, "which it was not given"),
    ] {
        std::fs::write(&program, format!("#!/bin/sh\ncat > /dev/null\n{does}\n")).unwrap();
        let (out, err, code) = sum_up();
        assert_eq!((out.as_str(), code), ("", 1), "{err}");
        holds(&err, &[why, "brain days needs no agent"]);
        let refused = home.refusal("span_sum_up", &json!({"span": span()}));
        assert_eq!(refused, "agent_failed");
    }
    std::fs::remove_file(&program).unwrap();
    let (_, err, code) = sum_up();
    assert_eq!(code, 1);
    holds(&err, &["which is not installed there", "or use brain days"]);
    let refused = home.refusal("span_sum_up", &json!({"span": span()}));
    assert_eq!(refused, "no_agent");
}

#[test]
fn codex_sums_up_while_the_limit_of_claude_is_used_up() {
    let home = changed();
    installs(&home, "claude", CLAUDE_USED_UP);
    let nothing = json!({"changed": [], "new": []});
    installs(&home, "codex", &format!("echo '{nothing}' > answer.json"));
    let _serving = serve(&home);
    let (out, err, code) = home.run(&[&["sum-up"], &SPAN[..]].concat());
    assert_eq!((err.as_str(), code), ("", 1), "{out}");
    holds(&out, &["There is nothing to say of these days."]);
    assert!(!told(&home, "claude").is_empty() && !told(&home, "codex").is_empty());
}

#[test]
fn days_with_too_much_say_what_was_left_out() {
    let home = in_git(&[]);
    for at in 0..120 {
        let lines = (0..30).map(|line| format!("- plank {at} has the mark {line}\n"));
        let text = page("Plank", &lines.collect::<String>());
        home.write(&format!("knowledge/planks/plank-{at}.md"), &text);
    }
    home.commit_at("2031-02-10T12:00:00Z", "Planks");
    let answer = answer_with_no_tool(&json!({"changed": [], "new": []}));
    let _serving = serve_with(&home, &answer, "");
    let summed = home.call("span_sum_up", &json!({"span": span()}));
    let count = |of: &str| summed["read"][of].as_array().unwrap().len();
    let given = summed["read"]["pages"].as_u64().unwrap() as usize;
    assert!((60..80).contains(&given), "{given}");
    assert_eq!((count("cut"), count("left_out")), (given, 120 - given));
    let size = told(&home, "prompt").len();
    assert!((40_000..=48_000).contains(&size), "{size}");
    let (out, _, _) = home.run(&[&["sum-up"], &SPAN[..]].concat());
    holds(
        &out,
        &[
            "Read only in part, for want of room: ",
            "Not read, for want of room: ",
            " more",
        ],
    );
}

/// A caller with a key that gives up picks the answer up, and the agent is
/// started once.
#[test]
fn a_slow_answer_is_picked_up_with_its_key() {
    let home = changed();
    let at = home.dir.path().display().to_string();
    let new = stated(
        "Tar is slow.",
        "tar",
        "Tar dries in three whole weeks.",
        &GIVEN,
    );
    let answer = answer_with_no_tool(&json!({"changed": [], "new": [new]}));
    let _serving = serve_with(
        &home,
        &format!("echo began >> '{at}/runs'\nstays\n{answer}"),
        "",
    );
    let asked = json!({"span": span(), "key": "february"});
    let first = home.call("span_sum_up", &asked);
    assert_eq!(
        (&first["running"], &first["new"]),
        (&json!(true), &json!([]))
    );
    std::fs::write(home.dir.path().join("go"), "").unwrap();
    let second = home.call("span_sum_up", &asked);
    assert_eq!(second["new"][0]["text"], "Tar is slow.");
    assert!(second.get("running").is_none());
    assert_eq!(told(&home, "runs"), "began\n");
}

/// Whoever chose other days has left; no agent goes on with the old ones.
#[test]
fn an_agent_ends_when_its_caller_without_a_key_leaves() {
    let home = changed();
    let (_serving, at) = never_answers(&home);
    let mut asking = home.command(&[&["sum-up"], &SPAN[..]].concat());
    let mut asking = asking.spawn().unwrap();
    ends_after(&at, || {
        asking.kill().unwrap();
        asking.wait().unwrap();
    });
}

/// Titles and what is written around the words count too.
#[test]
fn a_great_many_small_pages_keep_to_the_same_size() {
    let home = in_git(&[]);
    // A commit of more than 300 pages is left out whole.
    for part in 0..4 {
        for at in 0..250 {
            let title = format!("Plank {part} {at}, {}", "sawn and dried ".repeat(20));
            let text = format!("---\nkind: note\nsummary: \"\"\n---\n# {title}\n\nIt is oak.\n");
            home.write(&format!("knowledge/planks/plank-{part}-{at}.md"), &text);
        }
        home.commit_at(&format!("2031-02-1{part}T12:00:00Z"), "Planks");
    }
    let answer = answer_with_no_tool(&json!({"changed": [], "new": []}));
    let _serving = serve_with(&home, &answer, "");
    let summed = home.call("span_sum_up", &json!({"span": span()}));
    let size = told(&home, "prompt").len();
    // Room is kept for the most that is written around a page.
    assert!((30_000..=48_000).contains(&size), "{size}");
    let left = summed["read"]["left_out"].as_array().unwrap().len();
    assert_eq!(
        left as u64 + summed["read"]["pages"].as_u64().unwrap(),
        1000
    );
}

/// The brain still says it, on a page that nobody touched in the days.
#[test]
fn what_another_page_still_says_is_not_told_as_untrue() {
    let home = in_git(&[]);
    let desk = "---\nkind: research\norigin: desk\nsummary: \"Asked\"\n---\n# Asked\n\nPine is dear this year.\n";
    home.write("evidence/desk-pine.md", desk);
    home.write(
        "knowledge/yard/gate.md",
        &page("Gate", "It creaks. The gate is **shut** at\nnight."),
    );
    home.write(
        "knowledge/yard/yard.md",
        &page("Yard", "Pine is dear this year. The gate is shut at night."),
    );
    home.commit_at("2031-01-10T12:00:00Z", "Before");
    home.write(
        "knowledge/yard/yard.md",
        &page("Yard", "Pine costs little now."),
    );
    home.commit_at("2031-02-10T12:00:00Z", "Pine");
    let was = |quote| json!({"was": stated("Untrue.", "yard", quote, &["yard"]), "now": null});
    let answer = json!({"new": [], "changed": [
        was("The gate is shut at night"),
        was("Pine is dear this year. The gate is shut at night."),
        was("Pine is dear this year."),
    ]});
    let _serving = serve_with(&home, &answer_with_no_tool(&answer), "");
    let summed = home.call("span_sum_up", &json!({"span": span()}));
    holds(
        &told(&home, "prompt"),
        &["--- STILL\nThe gate is shut at night.\n--- CAME\n"],
    );
    let left = summed["unsupported"].as_array().unwrap();
    assert_eq!(left.len(), 1, "{summed}");
    holds(&left[0]["why"].to_string(), &["another page still has"]);
    assert_eq!(summed["changed"].as_array().unwrap().len(), 2);

    // With nothing left, that is not told as nothing to say.
    let answer = json!({"new": [], "changed": [was("The gate is shut at night.")]});
    let program = home.dir.path().join(".local/bin/claude");
    let answer = answer_with_no_tool(&answer);
    std::fs::write(&program, format!("#!/bin/sh\ncat > /dev/null\n{answer}\n")).unwrap();
    let (out, _, code) = home.run(&[&["sum-up"], &SPAN[..]].concat());
    assert_eq!(code, 1);
    holds(
        &out,
        &["What was written of these days could not be shown to be true."],
    );
    assert!(!out.contains("nothing to say"), "{out}");
}
