//! Ahjo Desk through its own program: an agent asks, the user answers, the
//! agent hears it, with nothing but `desk` and a fresh folder.

mod home;

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use ahjo_core::Error;
use ahjo_desk_contract::{Ask, AskAnswer, AskMark, AskShow, Verdict};
use home::{Home, PATIENCE, Ran, Serving, ran};
use serde_json::json;

const ASK: &[&str] = &[
    "ask",
    "--bead",
    "lamps-1",
    "--kind",
    "decide",
    "--title",
    "Which wood?",
    "--recommend",
    "Oak",
    "--option",
    "Oak — it lasts",
    "--option",
    "Ash",
];

/// What `show` says of an ask, but for where its marked pictures are kept.
fn words(home: &Home, id: &str) -> String {
    let shown = home.desk(&["show", id]);
    let lines = shown.lines().filter(|line| !line.starts_with("Composite "));
    lines.map(|line| format!("{line}\n")).collect()
}

#[test]
fn an_agent_asks_the_user_answers_and_the_agent_reads_it() {
    let home = Home::new("[desk]\nuser = \"Robin\"\nurl = \"https://desk.example\"\n");
    let (_, err, code) = home.run(&["list"]);
    assert_eq!(
        (code, err.as_str()),
        (1, "desk: Ahjo Desk \"main\" is not running\n")
    );

    let _server = home.serve();
    assert_eq!(home.desk(ASK), "Q1 https://desk.example/desk#Q1\n");
    assert_eq!(
        home.desk(&["show", "Q1"]),
        "Q1 round 1 decide lamps-1 open: Which wood?\n\
         Option Oak: it lasts\nOption Ash: \nRecommend: Oak\n"
    );
    let open = "Q1 decide lamps-1 open: Which wood? · 0 comments · 0 marks\n";
    assert_eq!(home.desk(&["list", "--open"]), open);
    assert_eq!(home.desk(&["list", "--kind", "look"]), "\n");
    assert_eq!(home.run(&["list", "--kind", "looks"]).2, 2);
    let (out, err, code) = home.run(&["wait", "Q1", "--timeout", "0.1"]);
    assert_eq!((out.as_str(), code), ("", 2));
    assert_eq!(err, "Q1: timed out waiting for an answer\n");

    let waiting = home
        .command(&["wait", "Q1"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    home.desk(&["answer", "Q1", "--pick", "Ash", "--comment", "lighter"]);
    let heard = String::from_utf8(waiting.wait_with_output().unwrap().stdout).unwrap();
    assert!(
        heard.ends_with("\nRobin (on the command line): picked Ash — \"lighter\"\n"),
        "{heard}"
    );

    let round = ["ask", "--round", "Q1", "--title", "Which ash?"];
    home.desk(&round);
    let (_, err, code) = home.run(&["answer", "Q1", "--verdict", "accept", "--round", "1"]);
    assert_eq!(code, 1);
    assert!(err.contains("Q1 is at round 2"), "{err}");
    let all = home.desk(&["show", "Q1", "--all-rounds"]);
    assert!(
        all.starts_with("Q1 round 2 decide lamps-1 open: Which ash?\n"),
        "{all}"
    );
    assert!(
        all.contains("\n\nQ1 round 1 decide lamps-1 answered: Which wood?\n"),
        "{all}"
    );

    let closed = "Q1 decide lamps-1 closed: Which ash? · 0 comments · 0 marks\n";
    assert_eq!(home.desk(&["close", "Q1"]), closed);
    assert_eq!(home.desk(&["list", "--open"]), "\n");
    let (_, err, code) = home.run(&["wait", "Q1"]);
    assert_eq!(
        (err.as_str(), code),
        ("desk: Q1 was closed without an answer\n", 1)
    );
}

/// An agent may wait for days, over every update of the server.
#[test]
fn a_waiting_agent_hears_an_answer_given_after_the_server_was_replaced() {
    let home = Home::new("");
    let first = home.serve();
    home.desk(ASK);
    let mut command = home.command(&["wait", "Q1"]);
    let waiting = command.stdout(Stdio::piped()).spawn().unwrap();
    // Long enough for it to be waiting; were it not yet, it would only
    // find less to do.
    std::thread::sleep(Duration::from_millis(500));
    drop(first);
    let _second = home.serve();
    home.desk(&["answer", "Q1", "--verdict", "accept"]);
    let answered = Instant::now();
    let heard = waiting.wait_with_output().unwrap();
    assert!(heard.status.success());
    assert!(
        String::from_utf8(heard.stdout)
            .unwrap()
            .ends_with("User (on the command line): accept\n")
    );
    // Told by the change, not at the end of one long wait.
    assert!(answered.elapsed() < Duration::from_secs(10));
}

#[test]
fn ten_agents_at_once_lose_nothing_and_share_no_number() {
    let home = Home::new("");
    let _server = home.serve();
    let ids: Vec<String> = std::thread::scope(|scope| {
        let agents: Vec<_> = (0..10)
            .map(|agent| {
                let home = &home;
                scope.spawn(move || {
                    let mut ids = Vec::new();
                    for n in 0..4 {
                        let title = format!("agent {agent} ask {n}");
                        let out = home.desk(&["ask", "--bead", "lamps-1", "--title", &title]);
                        let id = out.split(' ').next().unwrap().to_owned();
                        home.desk(&["answer", &id, "--comment", &title]);
                        ids.push(id);
                    }
                    ids
                })
            })
            .collect();
        (agents.into_iter())
            .flat_map(|agent| agent.join().unwrap())
            .collect()
    });
    assert_eq!(ids.iter().collect::<BTreeSet<_>>().len(), 40);
    assert_eq!(home.desk(&["list"]).lines().count(), 40);
    for id in ids {
        let shown = home.desk(&["show", &id]);
        let title = shown.lines().next().unwrap().split(": ").nth(1).unwrap();
        assert!(
            shown.contains(&format!(
                "User (on the command line): words only — \"{title}\""
            )),
            "{shown}"
        );
    }
}

/// Another machine of the user's keeps no desk and no settings: the home
/// says which desks there are and what the user is called.
#[test]
fn another_machine_asks_and_answers_at_the_home() {
    let home = Home::new(
        "[desk]\nuser = \"Robin\"\n[desk.desks.yard]\nprefix = \"Y\"\nrepo = \"yard\"\n\
         [desk.desks.boats]\nprefix = \"B\"\nrepo = \"boats\"\n",
    );
    for repo in ["yard", "boats"] {
        std::fs::create_dir(home.config().join(repo)).unwrap();
    }
    let server = home.serve_on("yard");
    let device = home.device();
    let (_, said, code) = device.run(&["list"]);
    assert_eq!(
        (said.as_str(), code),
        ("desk: Name a desk: boats, yard\n", 1)
    );
    fn yard<'a>(args: &[&'a str]) -> Vec<&'a str> {
        [args, &["--project", "yard"]].concat()
    }
    let posted = device.desk(&yard(&[ASK, &["--session", "shed"]].concat()));
    assert!(posted.starts_with("Y1 "), "{posted}");
    assert!(posted.contains("tells it when Robin answers"), "{posted}");
    device.desk(&yard(&["answer", "Y1", "--pick", "Oak"]));
    for args in [
        &["show", "Y1"][..],
        &["show", "Y1", "--json"],
        &["list"],
        &["wait", "Y1"],
    ] {
        assert_eq!(device.run(&yard(args)), home.run(&yard(args)), "{args:?}");
    }
    let (_, said, code) = device.run(&["serve"]);
    assert!(said.contains("runs on 127.0.0.1"), "{said}");
    assert_eq!(code, 1);
    drop(server);
    let (_, said, code) = device.run(&yard(ASK));
    assert!(said.contains("does not answer at"), "{said}");
    assert_eq!((said.lines().count(), code), (1, 1));
}

/// Killed at any moment, the server keeps every ask and answer it took, and
/// no part of another.
#[test]
fn a_killed_server_keeps_every_write_it_answered() {
    let home = Home::new("");
    // Each ask the command said was posted, and whether its answer was too.
    let mut kept: Vec<(String, String, bool)> = Vec::new();
    for kill in 0..6_u64 {
        let server = home.serve();
        let (is_over, taken) = (AtomicBool::new(false), AtomicUsize::new(0));
        std::thread::scope(|scope| {
            let writers: Vec<_> = (0..4)
                .map(|writer| {
                    let (home, is_over, taken) = (&home, &is_over, &taken);
                    scope.spawn(move || {
                        let mut posted = Vec::new();
                        for n in 0.. {
                            let title = format!("kill {kill} writer {writer} ask {n}");
                            let (out, _, code) =
                                home.run(&["ask", "--bead", "lamps-1", "--title", &title]);
                            if code == 0 {
                                let id = out.split(' ').next().unwrap().to_owned();
                                let answer = ["answer", &id, "--round", "1", "--comment", &title];
                                let is_answered = home.run(&answer).2 == 0;
                                taken.fetch_add(usize::from(is_answered), Ordering::AcqRel);
                                posted.push((id, title, is_answered));
                            }
                            if is_over.load(Ordering::Acquire) {
                                break;
                            }
                        }
                        posted
                    })
                })
                .collect();
            // However slow the machine is, some writes are done before a kill:
            // an answer more each time, and then a moment into the next.
            let started = Instant::now();
            while taken.load(Ordering::Acquire) <= usize::try_from(kill).unwrap() {
                assert!(started.elapsed() < Duration::from_secs(60), "no answer");
                std::thread::sleep(Duration::from_millis(1));
            }
            std::thread::sleep(Duration::from_millis(7 * kill));
            drop(server);
            is_over.store(true, Ordering::Release);
            for writer in writers {
                kept.extend(writer.join().unwrap());
            }
        });
    }
    let answers = kept.iter().filter(|(_, _, is_answered)| *is_answered);
    assert!(answers.count() > 0, "no answer was taken before a kill");
    let _server = home.serve();
    let listed = home.desk(&["list"]);
    let ids: BTreeSet<&str> = (listed.lines())
        .map(|line| line.split(' ').next().unwrap())
        .collect();
    assert_eq!(ids.len(), listed.lines().count());
    for (id, title, is_answered) in &kept {
        let shown = home.desk(&["show", id]);
        assert!(
            shown
                .lines()
                .next()
                .unwrap()
                .ends_with(&format!(": {title}")),
            "{shown}"
        );
        let answer = format!("words only — \"{title}\"");
        assert!(!is_answered || shown.contains(&answer), "lost: {shown}");
    }
    // A write nobody heard of is whole too.
    for id in ids {
        home.desk(&["show", id]);
    }
}

/// The words, the error output and the exit code are the Python desk's:
/// each was read from it.
#[test]
fn a_bad_ask_is_refused_as_the_desk_before_refused_it() {
    let home = Home::new("");
    let _server = home.serve();
    home.file("p/x.png", "x");
    home.file("p/y.png", "y");
    home.desk(ASK);
    let long = "x".repeat(2001);
    let flags: &[(&[&str], &str)] = &[
        (
            &["--bead", "lamps-1"],
            "Title must be text up to 2000 characters",
        ),
        (
            &["--bead", "lamps-1", "--title", " "],
            "Title cannot be empty",
        ),
        (
            &["--bead", "lamps-1", "--title", &long],
            "Title must be text up to 2000 characters",
        ),
        (&["--title", "T"], "Bead must be text up to 200 characters"),
        (&["--title", "T", "--bead", "a b"], "Invalid Bead ID"),
        (
            &["--title", "T", "--bead", "lamps-1", "--kind", "vote"],
            "Kind must be look, decide, do, grill, hands or completion",
        ),
        (
            &[
                "--title",
                "T",
                "--bead",
                "lamps-1",
                "--option",
                "A",
                "--option",
                "A — again",
            ],
            "Option names must be unique",
        ),
        (
            &["--title", "T", "--bead", "lamps-1", "--option", " — why"],
            "Option name cannot be empty",
        ),
        (
            &["--title", "T", "--bead", "lamps-1", "--session", "a:b"],
            "A session is a tmux session name",
        ),
        (&["--title", "T", "--round", "Q9"], "Unknown ask: Q9"),
        (&["--title", "T", "--round", "X1"], "Invalid Q number"),
        (
            &["--title", "T", "--bead", "lamps-1", "--compare", "flip"],
            "compare is swipe, fade or side",
        ),
        (
            &["--title", "T", "--bead", "lamps-1", "--kind", "grill"],
            "A grilling round needs a list of questions",
        ),
        (
            &["--title", "T", "--file", "ask.json"],
            "--title and --file both say what is asked: put it in the file",
        ),
        (
            &["--title", "T", "--round", "Q1", "--bead", "boats-1"],
            "A new round must keep the same Bead",
        ),
    ];
    for (flags, said) in flags {
        refused(&home, flags, said);
    }
    let files = [
        (r#"["T"]"#, "Ask must be an object"),
        (
            r#"{"bead": "lamps-1", "title": 5}"#,
            "Title must be text up to 2000 characters",
        ),
        (
            r#"{"bead": "lamps-1", "title": "T", "question": 5}"#,
            "question must be text up to 100000 characters",
        ),
        (
            r#"{"bead": "lamps-1", "title": "T", "options": "A"}"#,
            "Options must be a list",
        ),
        (
            r#"{"bead": "lamps-1", "title": "T", "options": ["A"]}"#,
            "Each option must be an object",
        ),
        (
            r#"{"bead": "lamps-1", "title": "T", "options": [{"why": "w"}]}"#,
            "Option name must be text up to 2000 characters",
        ),
        (
            r#"{"bead": "lamps-1", "title": "T", "folder": "/x"}"#,
            "Only a hands ask has a job folder",
        ),
        (
            r#"{"bead": "lamps-1", "title": "T", "ending": "failed", "retro": "r"}"#,
            "Only a completion notice has ending, retro",
        ),
        (
            r#"{"bead": "lamps-1", "title": "T", "session": "a", "tmux": {"id": "$1"}}"#,
            "tmux is the session's socket, id, created and pane, beside its name",
        ),
        (
            r#"{"bead": "lamps-1", "title": "T", "replies": [{"mark": "p", "text": "x"}]}"#,
            "Replies answer the marks of the round before: post them with --round",
        ),
        (
            r#"{"bead": "lamps-1", "title": "T", "media": "p/x.png"}"#,
            "Media must be a list",
        ),
        (
            r#"{"bead": "lamps-1", "title": "T", "media": [{"path": "p/x.png", "id": "m2"}, "p/y.png"]}"#,
            "Media IDs must be unique within an ask",
        ),
        (
            r#"{"bead": "lamps-1", "title": "T", "questions": []}"#,
            "A grilling round needs a list of questions",
        ),
        (
            r#"{"bead": "lamps-1", "title": "T", "questions": [{"title": "Q", "was": "1"}]}"#,
            "\"was\" names a question of the previous round: q1, q2, ...",
        ),
        (
            r##"{"bead": "lamps-1", "title": "T", "text": "# Plan\nmore"}"##,
            "\"text\" names a Markdown file to post, not the text itself",
        ),
        (
            r#"{"bead": "lamps-1", "title": "T", "text": "a.md", "doc": {"text": "x"}}"#,
            "\"text\" and \"doc\" both give a document: keep one",
        ),
        (
            r#"{"bead": "lamps-1", "title": "T", "kind": "hands", "session": "a"}"#,
            "The desk desk takes no hands jobs: its settings name no check for them",
        ),
    ];
    for (text, said) in files {
        std::fs::write(home.dir.path().join("ask.json"), text).unwrap();
        refused(&home, &["--file", "ask.json"], said);
    }
    assert_eq!(home.desk(&["list"]).lines().count(), 1);
}

fn refused(home: &Home, flags: &[&str], said: &str) {
    let args = [&["ask", "--no-review"], flags].concat();
    let expected = (String::new(), format!("desk: {said}\n"), 1);
    assert_eq!(home.run(&args), expected, "{flags:?}");
}

/// An ask names who asks: as told, or by its session. The computer's account,
/// `robin` here, asked nothing (ahjo-uoxx).
#[test]
fn an_ask_never_says_that_the_computers_account_asked() {
    let home = Home::new("");
    let _server = home.serve();
    let asker = |id: &str| {
        let ask: serde_json::Value =
            serde_json::from_str(&home.desk(&["show", id, "--json"])).unwrap();
        ask["asked_by"].clone()
    };
    home.desk(ASK);
    assert_eq!(asker("Q1"), "an agent");
    home.desk(&[ASK, &["--session", "shed"]].concat());
    assert_eq!(asker("Q2"), "shed");
    home.desk(&[ASK, &["--session", "shed", "--asked-by", "kim"]].concat());
    assert_eq!(asker("Q3"), "kim");
    home.desk(&["ask", "--round", "Q3", "--title", "T"]);
    assert_eq!(asker("Q3"), "kim");
    home.desk(&[
        "ask",
        "--round",
        "Q3",
        "--title",
        "T",
        "--session",
        "garden",
    ]);
    assert_eq!(asker("Q3"), "garden");
    home.desk(&[ASK, &["--session", "shed", "--asked-by", "robin"]].concat());
    home.desk(&["ask", "--round", "Q4", "--title", "T"]);
    assert_eq!(asker("Q4"), "shed");
}

/// A file made elsewhere says how its session is found once renamed.
#[test]
fn a_file_keeps_the_session_it_names() {
    let home = Home::new("");
    let _server = home.serve();
    let tmux = r#"{"socket": "/tmp/t", "id": "$4", "created": 5, "pane": "%6"}"#;
    let text = format!(r#"{{"bead": "lamps-1", "title": "T", "session": "yard", "tmux": {tmux}}}"#);
    std::fs::write(home.dir.path().join("ask.json"), text).unwrap();
    let said = home.desk(&["ask", "--file", "ask.json"]);
    assert!(
        said.contains("tmux session yard ($4, followed if renamed)"),
        "{said}"
    );
    // A round from another session is not told to the one before by its id.
    let said = home.desk(&["ask", "--round", "Q1", "--title", "T", "--session", "shed"]);
    assert!(said.contains("tmux session shed (by name only)"), "{said}");
}

/// What the user draws, which no command does: only the app marks.
fn marks(home: &Home, id: &str, round: i64, marks: serde_json::Value) -> Result<Ask, Error> {
    let revision = None;
    let marks = serde_json::from_value(marks).unwrap();
    home.call(&AskMark {
        desk: None,
        id: id.into(),
        round,
        revision,
        marks,
    })
}

#[test]
fn pictures_are_marked_and_the_next_round_answers_the_marks() {
    let home = Home::new("[desk]\nuser = \"Robin\"\n");
    let _server = home.serve();
    for name in ["room", "wide", "tall", "new", "x", "y"] {
        home.file(&format!("p/{name}.png"), name);
    }
    home.file("p/tall.mp4", "clip");
    let (_, said, code) = home.run_alone(&[
        "ask",
        "--bead",
        "lamps-1",
        "--title",
        "Which shade?",
        "--compare",
        "fade",
        "--media",
        "p/room.png",
        "--option",
        "Wide — calm",
        "--media",
        "p/wide.png",
        "--caption",
        "At dusk",
        "--option",
        "Tall",
        "--media",
        "p/tall.png",
        "p/tall.mp4",
    ]);
    assert_eq!((said.as_str(), code), ("", 0));
    let at = home.dir.path().join("p");
    let at = at.display();
    assert_eq!(
        home.desk(&["show", "Q1"]),
        format!(
            "Q1 round 1 look lamps-1 open: Which shade?\n\
         Option Wide: calm\nOption Tall: \n\
         m1: {at}/room.png\nm2: {at}/wide.png — \"At dusk\"\nm3: {at}/tall.png\n\
         m4: {at}/tall.mp4 (kept as posted, and may not play everywhere: ffprobe is not on PATH)\n\
         Compared by fade\n"
        )
    );
    let marked = marks(
        &home,
        "Q1",
        1,
        json!([
            {"id": "p1", "kind": "pin", "media": "m2", "points": [[0.25, 0.5]], "text": "warmer"},
            {"id": "p2", "kind": "stamp", "stamp": "keep", "media": "m2", "points": [[0.1, 0.2]]},
            {"id": "p4", "kind": "pin", "media": "m1", "points": [[0, 0]], "selector": "main > p", "quote": "Any\n words"},
            {"id": "p3", "kind": "box", "media": "m4", "points": [[0, 0], [0.5, 1]], "time": 75.25, "frame": 9},
        ]),
    )
    .unwrap();
    home.desk(&["answer", "Q1", "--pick", "Wide"]);
    let shown = words(&home, "Q1");
    assert!(
        shown.ends_with(
            "Robin (on the command line): picked Wide + 4 marks\n\
             m2: wide.png — \"At dusk\"\nm3: tall.png\n\
             m2 #1 (wide.png) at 25%,50% pin: \"warmer\"\n\
             m2 #2 (wide.png) at 10%,20% stamp keep: \"\"\n\
             m1 #1 (room.png) at 0%,0% on `main > p` \"Any words\" pin: \"\"\n\
             m4 #1 (tall.mp4) at 1:15.2 (frame 9) at 0%,0% → 50%,100% box: \"\"\n\
             Compared by fade\n"
        ),
        "{shown}"
    );

    // What was drawn over a page since changed takes nothing away.
    let late = home.call(&AskMark {
        desk: None,
        id: "Q1".into(),
        round: 1,
        revision: Some(marked.revision),
        marks: Vec::new(),
    });
    assert_eq!(late.unwrap_err().code, "ask_changed");

    let title = ["--bead", "lamps-1", "--title", "T"];
    refused(
        &home,
        &[&title[..], &["--reply", "p1", "x"]].concat(),
        "Replies answer the marks of the round before: post them with --round",
    );
    let round = ["--round", "Q1", "--title", "Again"];
    for (flags, said) in [
        (
            &["--reply", "p9", "x"][..],
            "A reply names a mark of round 1: 'p9' is not one (its marks: p1, p2, p4, p3)",
        ),
        (
            &["--reply", "p1", "x", "--reply", "p1", "y"],
            "Mark p1 has two replies",
        ),
        (
            &["--reply", "p1", "x", "--done", "p2"],
            "--done marks a --reply done; give the reply to p2 too",
        ),
    ] {
        refused(&home, &[&round[..], flags].concat(), said);
    }
    home.desk(&[
        "ask",
        "--no-review",
        "--round",
        "Q1",
        "--title",
        "Warmer",
        "--media",
        "p/new.png",
        "p/wide.png",
        "--reply",
        "p1",
        "Amber now",
        "--done",
        "p1",
        "--reply",
        "p3",
        "Cut",
    ]);
    let shown = home.desk(&["show", "Q1"]);
    assert!(
        shown.contains(
            "Reply to round 1 mark p1 (\"warmer\") on m2 (done): Amber now\n\
             Reply to round 1 mark p3 (\"box\"): Cut\n"
        ),
        "{shown}"
    );
    assert_eq!(
        marks(&home, "Q1", 1, json!([])).unwrap_err().code,
        "old_round"
    );
    let old = home.desk(&["show", "Q1", "--round", "1"]);
    assert!(old.contains("m2 #1 (wide.png)"), "{old}");
    let old = home.desk(&["show", "Q1", "--round", "1", "--json"]);
    let old: Ask = serde_json::from_str(&old).unwrap();
    assert_eq!(
        (old.id.as_str(), old.bead.as_str(), old.now.round),
        ("Q1", "lamps-1", 1)
    );
    assert!(old.history.is_empty());

    // A reply whose picture was made anew stands on the one in its place.
    marks(
        &home,
        "Q1",
        2,
        json!([{"id": "p1", "kind": "pin", "media": "m2", "points": [[0, 0]], "text": "and now"}]),
    )
    .unwrap();
    home.desk(&[
        "ask", "--round", "Q1", "--title", "Warmest", "--media", "p/x.png", "p/y.png", "--reply",
        "p1", "Redrawn",
    ]);
    let shown = home.desk(&["show", "Q1"]);
    assert!(
        shown.contains("mark p1 (\"and now\") on m2: Redrawn\n"),
        "{shown}"
    );
}

#[test]
fn a_mark_on_nothing_is_refused_and_leaves_the_marks_there() {
    let home = Home::new("");
    let _server = home.serve();
    home.file("p/a.png", "a");
    std::fs::write(home.dir.path().join("plan.md"), "# Plan\rÄ lamp 🙂 end\r\n").unwrap();
    home.desk(&[
        "ask", "--bead", "lamps-1", "--title", "Read", "--media", "p/a.png", "--text", "plan.md",
    ]);
    let kept = marks(
        &home,
        "Q1",
        1,
        json!([
            {"id": "b", "kind": "rewrite", "start": 9, "end": 13, "text": "light"},
            {"id": "a", "kind": "tick", "start": 0, "end": 6, "quote": "# Plan"},
        ]),
    )
    .unwrap();
    let on_words = &kept.now.marks[0];
    assert_eq!(
        (on_words.quote.as_deref(), on_words.line),
        (Some("lamp"), Some(2))
    );
    assert_eq!(on_words.before.as_deref(), Some("# Plan\nÄ "));
    assert_eq!(on_words.after.as_deref(), Some(" 🙂 end\n"));
    let at = json!([[0.5, 0.5]]);
    for (mark, said) in [
        (
            json!({"id": "a b", "kind": "pin", "media": "m1", "points": at}),
            "Marks need unique IDs",
        ),
        (
            json!({"id": "a", "kind": "pin", "media": "m2", "points": at}),
            "Mark references unknown media",
        ),
        (
            json!({"id": "a", "kind": "pin", "media": "m1"}),
            "Mark points must be normalized 0..1 coordinate pairs",
        ),
        (
            json!({"id": "a", "kind": "pin", "media": "m1", "points": [[0, 1.1]]}),
            "Mark points must be normalized 0..1 coordinate pairs",
        ),
        (
            json!({"id": "a", "kind": "pin", "media": "m1", "points": at, "color": "red"}),
            "Mark color must be #rrggbb",
        ),
        (
            json!({"id": "a", "kind": "pin", "media": "m1", "points": at, "time": -1}),
            "Video time must be nonnegative seconds",
        ),
        (
            json!({"id": "a", "kind": "stamp", "media": "m1", "points": at}),
            "A stamp mark says keep, lose or unclear in \"stamp\"",
        ),
        (
            json!({"id": "a", "kind": "note", "start": 3, "end": 3}),
            "A text mark needs 0 <= start < end within the document",
        ),
        (
            json!({"id": "a", "kind": "note", "start": 0, "end": 99}),
            "A text mark needs 0 <= start < end within the document",
        ),
        (
            json!({"id": "a", "kind": "note", "start": 0, "end": 6, "quote": "Plan"}),
            "Mark quote does not match the document",
        ),
    ] {
        let refused = marks(&home, "Q1", 1, json!([mark])).unwrap_err();
        assert_eq!(refused.message, said, "{mark}");
    }
    // The marks are reason enough for another round, which starts unmarked.
    home.desk(&["answer", "Q1", "--verdict", "send back"]);
    home.desk(&[
        "ask",
        "--round",
        "Q1",
        "--title",
        "Read again",
        "--text",
        "plan.md",
    ]);
    let now = home
        .call(&AskShow {
            desk: None,
            id: "Q1".into(),
        })
        .unwrap();
    assert!(now.now.marks.is_empty());
    assert_eq!(now.history[0].marks, kept.now.marks);
    let path = home.dir.path().join("plan.md");
    let old = home.desk(&["show", "Q1", "--round", "1"]);
    let said = format!(
        "User (on the command line): another round\n\
         Document: plan.md ({}), 2 lines as posted this round; --json has the text.\n\
         #1 line 1 tick: \"# Plan\"\n#2 line 2 rewrite: \"lamp\" → \"light\"\n",
        path.display()
    );
    assert!(old.contains(&said), "{old}");
    let (_, said, code) = home.run(&["answer", "Q1", "--verdict", "send back"]);
    assert_eq!(
        (said.as_str(), code),
        ("desk: Send back needs a reason\n", 1)
    );
}

#[test]
fn a_grilling_round_is_answered_question_by_question() {
    let home = Home::new("");
    let _server = home.serve();
    for name in ["cloth", "foot", "a"] {
        home.file(&format!("p/{name}.png"), name);
    }
    let file = |text: &serde_json::Value| {
        std::fs::write(home.dir.path().join("ask.json"), text.to_string()).unwrap();
    };
    file(&json!({"bead": "lamps-1", "title": "Shades", "questions": [
        {"title": "Cloth", "recommend": "Linen", "media": ["p/cloth.png"],
         "options": [{"name": "Linen", "why": "soft"}, {"name": "B: Silk"}]},
        {"title": "Height"}, {"title": "Cord"}, {"title": "Foot", "media": ["p/foot.png"]},
    ]}));
    home.desk(&["ask", "--file", "ask.json"]);
    let answer = |verdict: Verdict, answers: serde_json::Value| {
        home.call(&AskAnswer {
            desk: None,
            id: "Q1".into(),
            round: 1,
            revision: None,
            stored: 0,
            verdict,
            options: Vec::new(),
            comment: String::new(),
            answers: serde_json::from_value(answers).unwrap(),
            attachments: Vec::new(),
            marks: None,
            via: None,
            to_tell: false,
        })
    };
    for (verdict, answers, said) in [
        (
            Verdict::Accept,
            json!({}),
            "This page is out of date and does not show the questions: reload it",
        ),
        (
            Verdict::Grill,
            json!({}),
            "Answer at least one question, mark something or write a word",
        ),
        (
            Verdict::Grill,
            json!({"q1": {"pick": "Wool"}}),
            "Unknown option for q1",
        ),
        (
            Verdict::Grill,
            json!({"q9": {"comment": "x"}}),
            "Unknown question q9",
        ),
    ] {
        assert_eq!(answer(verdict, answers).unwrap_err().message, said);
    }
    marks(
        &home,
        "Q1",
        1,
        json!([{"id": "p", "kind": "pin", "media": "m2", "points": [[0, 0]], "text": "wider"}]),
    )
    .unwrap();
    let given = json!({"q1": {"pick": "Linen", "rec": true}, "q2": {"comment": " Knee\nhigh "}, "q3": {"comment": " "}});
    answer(Verdict::Grill, given).unwrap();
    assert_eq!(
        words(&home, "Q1"),
        "Q1 round 1 grill lamps-1 answered: Shades\n\
         Q1 Cloth\n  A. Linen: soft\n  B: Silk\n  Recommend: Linen\n  User: took the recommendation, A. Linen\n\
         Q2 Height\n  User: wrote \"Knee high\"\n\
         Q3 Cord\n  User: skipped\n\
         Q4 Foot\n  User: 1 pin only\n  m2 #1 (foot.png) at 0%,0% pin: \"wider\"\n\
         User: answered 2 of 4 questions + 1 pin\n\
         m1: cloth.png\n"
    );
    file(
        &json!({"title": "Shades 2", "questions": [{"title": "Cloth"}, {"title": "How tall", "was": "q2"}, {"title": "New"}]}),
    );
    home.desk(&["ask", "--round", "Q1", "--file", "ask.json"]);
    let shown = home.desk(&["show", "Q1"]);
    assert!(
        shown.contains(
            "Q1 Cloth\n  Round 1 (Cloth): User took the recommendation, A. Linen\n\
             Q2 How tall\n  Round 1 (Height): User wrote \"Knee high\"\nQ3 New\n"
        ),
        "{shown}"
    );

    // What was only marked is read in the round after too.
    file(
        &json!({"title": "Shades 3", "questions": [{"title": "Cloth", "media": ["p/a.png"]}, {"title": "New"}]}),
    );
    home.desk(&["ask", "--round", "Q1", "--file", "ask.json"]);
    marks(
        &home,
        "Q1",
        3,
        json!([{"id": "p", "kind": "pin", "media": "m1", "points": [[0, 0]]}]),
    )
    .unwrap();
    home.desk(&["ask", "--round", "Q1", "--file", "ask.json"]);
    let shown = home.desk(&["show", "Q1"]);
    assert!(
        shown.contains(
            "Q1 Cloth\n  Round 3 (Cloth): 1 pin only\nQ2 New\n  Round 3 (New): not answered\n"
        ),
        "{shown}"
    );
}

#[test]
fn a_notice_says_how_the_work_ended_and_only_the_user_closes_it() {
    let home = Home::new("");
    let _server = home.serve();
    let about = [
        "ask",
        "--no-review",
        "--kind",
        "completion",
        "--title",
        "Lamps",
    ];
    let says = [
        "--ending",
        "finished",
        "--outcome",
        "Lit",
        "--evidence",
        "Seen",
        "--retro",
        "Measure first",
    ];
    let notice = [&about[..], &["--bead", "lamps-1"], &says].concat();
    let refuses = |args: &[&str], said: &str| {
        assert_eq!(
            home.run(args),
            (String::new(), format!("desk: {said}\n"), 1),
            "{args:?}"
        );
    };
    refuses(&notice[..notice.len() - 2], "Retro cannot be empty");
    refuses(
        &[&notice[..], &["--option", "A"]].concat(),
        "A completion notice asks nothing, so it has no options; post a question as its own ask",
    );
    home.desk(&notice);
    assert!(
        home.desk(&["show", "Q1"])
            .ends_with("Ending: finished\nOutcome: Lit\nEvidence: Seen\nRetro: Measure first\n")
    );
    refuses(
        &notice,
        "Q1 is already the notice on lamps-1: post a round of it (--round Q1)",
    );
    refuses(
        &["close", "Q1"],
        "Only the user closes a completion notice, with Close work; withdraw it when the work goes on",
    );
    refuses(
        &["answer", "Q1", "--verdict", "accept"],
        "A completion notice takes Close work or Send back: reload the page",
    );
    home.desk(&[
        "answer",
        "Q1",
        "--verdict",
        "send back",
        "--comment",
        "One flickers",
    ]);
    refuses(
        &["answer", "Q1", "--verdict", "close work"],
        "Q1 is sent back: its next round can be answered",
    );
    let round = [&about[..], &["--round", "Q1"], &says].concat();
    home.desk(&round);
    home.desk(&["answer", "Q1", "--verdict", "close work"]);
    assert_eq!(
        home.desk(&["list"]),
        "Q1 completion lamps-1 closed: closed the work (on the command line) · 0 comments · 0 marks\n"
    );
    refuses(&["withdraw", "Q1"], "The work on Q1 is closed");
    refuses(
        &["take", "Q1", "--session", "shed"],
        "The work on Q1 is closed",
    );
    refuses(
        &round,
        "The work on Q1 is closed: post a new notice, which will name it",
    );
    // Work that goes on after all has a notice of its own.
    home.desk(&notice);
    assert!(
        home.desk(&["show", "Q2"])
            .contains("Ending: finished (follows Q1)\n")
    );
    home.desk(&["ask", "--bead", "lamps-1", "--title", "Which wood?"]);
    refuses(
        &[
            "ask",
            "--round",
            "Q3",
            "--title",
            "x",
            "--kind",
            "completion",
        ],
        "A Completion notice and an ask are not rounds of each other",
    );
    refuses(
        &["answer", "Q3", "--verdict", "close work"],
        "Close work answers a completion notice",
    );
}

#[test]
fn a_development_desk_runs_beside_the_installed_one() {
    let home = Home::new("");
    let _installed = home.serve();
    home.desk(ASK);
    let folder = home.dir.path().join("work");
    let dev = home
        .command(&["serve", "--dev", folder.to_str().unwrap()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let _dev = Serving(dev);
    let file = folder.join("dev.toml");
    let on_dev = |args: &[&str]| {
        let mut command = home.command(args);
        command.env("AHJO_DESK", Path::new(&file));
        ran(&mut command)
    };
    let started = Instant::now();
    while on_dev(&["list"]).2 != 0 {
        assert!(started.elapsed() < PATIENCE, "the server never answered");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(on_dev(&["list"]).0, "\n");
    assert_eq!(on_dev(ASK).2, 0);
    assert_eq!(home.desk(&["list"]).lines().count(), 1);
}

/// A home whose desk checks an ask with an agent the test writes: a shell
/// script called `claude`, which finds its prompt in the file `prompt`.
#[cfg(unix)]
fn checked_home(script: &str, check: &str) -> Home {
    let home = Home::new(&format!("[desk]\nuser = \"Robin\"\n{check}"));
    let script = format!(
        "cat > '{0}/prompt'\necho \"$*\" > '{0}/flags'\n{script}",
        home.dir.path().display()
    );
    home.program("claude", &script);
    std::fs::write(
        home.config().join("rules.md"),
        "Never ask about a wood by its Latin name.\n",
    )
    .unwrap();
    home
}

#[cfg(unix)]
impl Home {
    /// `desk`, with the agent the test wrote on PATH.
    fn checked(&self, args: &[&str]) -> Ran {
        let mut command = self.command(args);
        let bin = self.dir.path().join("bin");
        command.env("PATH", format!("{}:/usr/bin:/bin", bin.display()));
        ran(&mut command)
    }

    fn told(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(name)).unwrap()
    }
}

#[cfg(unix)]
const WORDING: &str =
    "[desk.check.wording]\nagent = \"claude\"\nmodel = \"small\"\nfiles = [\"rules.md\"]\n";

#[cfg(unix)]
#[test]
fn an_ask_is_checked_by_the_workspaces_own_rules_and_posted_when_nothing_is_wrong() {
    let says = |findings: &str| {
        format!("echo '{{\"structured_output\": {{\"findings\": [{findings}]}}}}'")
    };
    let home = checked_home(&says(""), WORDING);
    let _server = home.serve();
    let (out, err, code) = home.checked(ASK);
    assert_eq!((code, err.as_str()), (0, ""));
    assert!(out.starts_with("Q1 "), "{out}");
    let prompt = home.told("prompt");
    for part in [
        "Never ask about a wood by its Latin name.",
        "ask Robin the question",
        "title: Which wood?",
        "option 1: Oak — it lasts",
    ] {
        assert!(prompt.contains(part), "{part}: {prompt}");
    }
    assert!(home.told("flags").contains("--model small"));

    // An ask that could not be posted costs no read.
    std::fs::remove_file(home.dir.path().join("prompt")).unwrap();
    let (_, err, code) = home.checked(&["ask", "--title", "No Bead?"]);
    assert_eq!(code, 1);
    assert!(err.contains("Bead"), "{err}");
    assert!(!home.dir.path().join("prompt").exists());
    drop(home);

    let finding = "{\"quote\": \"Which wood?\", \"problem\": \"It does not say for what.\", \"fix\": \"Say it.\"}";
    let home = checked_home(&says(finding), WORDING);
    let _server = home.serve();
    let (out, err, code) = home.checked(ASK);
    assert_eq!((out.as_str(), code), ("", 1));
    let told = "\n1. \"Which wood?\": It does not say for what. Fix: Say it.\n";
    assert!(
        err.contains("nothing was posted") && err.contains(told),
        "{err}"
    );
    assert_eq!(home.desk(&["list"]), "\n");
    let (out, _, code) = home.checked(&[ASK, &["--no-review"]].concat());
    assert_eq!(code, 0);
    assert!(out.starts_with("Q1 "), "{out}");
}

#[cfg(unix)]
#[test]
fn an_ask_is_told_what_is_already_written_about_it() {
    let passage = |document: &str, quote: &str| {
        format!(
            "{{\"document\": \"{document}\", \"quote\": \"{quote}\", \"bears\": \"It settles it.\"}}"
        )
    };
    let home = checked_home(
        ". \"$(dirname \"$0\")/answer\"",
        "[desk.desks.lamps]\nprefix = \"L\"\nrepo = \"../../../lamps\"\nsources = [\"docs\"]\n\
         [desk.check.sources]\nagent = \"claude\"\n",
    );
    let docs = home.dir.path().join("lamps/docs");
    std::fs::create_dir_all(&docs).unwrap();
    std::fs::write(docs.join("wood.md"), "# Wood\n\nEvery lamp\nis of ash.\n").unwrap();
    std::fs::write(docs.join("picture.png"), [0xff, 0xfe]).unwrap();
    let folder = home.config().join("../../../lamps/docs");
    let wood = folder.join("wood.md").display().to_string();
    let made_up = passage(&wood, "Every lamp is of oak.");
    let answer = format!(
        "echo '{{\"structured_output\": {{\"passages\": [{}, {made_up}]}}}}'\n",
        passage(&wood, "Every lamp is of ash.")
    );
    std::fs::write(home.dir.path().join("bin/answer"), answer).unwrap();

    let _server = home.serve_on("lamps");
    let (out, err, code) = home.checked(&[ASK, &["--project", "lamps"]].concat());
    assert_eq!((out.as_str(), code), ("", 1), "{err}");
    assert!(err.contains("1 passage(s)"), "{err}");
    assert!(
        err.contains("\"Every lamp is of ash.\" (It settles it.)"),
        "{err}"
    );
    assert!(
        !err.contains("of oak"),
        "words that no document holds: {err}"
    );
}

#[cfg(unix)]
#[test]
fn an_ask_is_checked_against_the_documents_of_its_own_project_as_they_are_now() {
    let home = checked_home(
        "echo '{\"structured_output\": {\"passages\": []}}'",
        "[desk.desks.lamps]\nprefix = \"L\"\nrepo = \"../../../lamps\"\n\
         stores = { oil = \"../../../oil\" }\n\
         [desk.check.sources]\nagent = \"claude\"\n\
         in_repo = [\"*.md\", \"docs/*.md\", \"design/*/README.md\"]\n",
    );
    home.beads(&["lamps-1", "oil-1"]);
    home.file("lamps/VISION.md", "Lamps stand on the floor.");
    home.file("oil/VISION.md", "Oil is pressed cold.");
    home.file("oil/design/jars/README.md", "Jars are green.");
    home.file("oil/design/jars/notes.md", "Jars were blue.");
    let _server = home.serve_on("lamps");
    let told = |args: &[&str]| {
        let (_, err, code) = home.checked(&[args, &["--project", "lamps"]].concat());
        assert_eq!((code, err.as_str()), (0, ""));
        home.told("prompt")
    };
    let holds = |prompt: &str, are: &[&str], are_not: &[&str]| {
        are.iter()
            .for_each(|text| assert!(prompt.contains(text), "{text}: {prompt}"));
        are_not
            .iter()
            .for_each(|text| assert!(!prompt.contains(text), "{text}: {prompt}"));
    };
    let on_lamps = ["ask", "--bead", "lamps-1", "--title", "Which wood?"];
    let on_oil = ["ask", "--bead", "oil-1", "--title", "Which jar?"];
    holds(&told(&on_lamps), &["on the floor"], &["pressed cold"]);
    let oils = ["pressed cold", "are green"];
    holds(&told(&on_oil), &oils, &["on the floor", "were blue"]);

    home.file("oil/docs/lids.md", "Lids are cork.");
    std::fs::remove_file(home.dir.path().join("oil/VISION.md")).unwrap();
    let round = ["ask", "--round", "L2", "--title", "Which lid?"];
    let now = ["are green", "are cork"];
    holds(&told(&round), &now, &["pressed cold", "on the floor"]);

    for pattern in ["/docs/*.md", "../*.md", "docs/**/*.md", "docs/*.md/", ""] {
        let home = Home::new(&format!(
            "[desk.check.sources]\nagent = \"claude\"\nin_repo = [\"{pattern}\"]\n"
        ));
        let (_, err, code) = home.try_to_serve();
        assert_ne!(code, 0, "{pattern}");
        assert!(err.contains("in_repo names files"), "{pattern}: {err}");
    }
}

#[cfg(unix)]
#[test]
fn an_ask_that_could_not_be_checked_is_not_lost() {
    let slow = format!("{WORDING}seconds = 1\n");
    for (script, check, why) in [
        (
            "sleep 60",
            slow.as_str(),
            "claude did not answer within 1 s",
        ),
        ("echo signed out >&2; exit 3", WORDING, "signed out"),
        ("echo '{}'", WORDING, "claude gave no answer"),
    ] {
        let home = checked_home(script, check);
        let _server = home.serve();
        let (out, err, code) = home.checked(ASK);
        assert_eq!((out.as_str(), code), ("", 1));
        for part in [why, "Nothing was posted", "--no-review"] {
            assert!(err.contains(part), "{part}: {err}");
        }
    }

    // Rules that do not reach the agent are not rules it found kept.
    let home = checked_home(
        "echo '{\"structured_output\": {\"findings\": []}}'",
        "[desk.check.wording]\nagent = \"claude\"\nfiles = [\"rules\"]\n",
    );
    let rules = home.config().join("rules");
    std::fs::create_dir(&rules).unwrap();
    let _server = home.serve();
    for (file, text, why) in [
        (
            "rules.txt",
            "Be brief.".to_owned(),
            "there is nothing to read in",
        ),
        ("rules.md", "\n".to_owned(), "there is nothing to read in"),
        (
            "rules.md",
            "Be brief. ".repeat(60_001),
            "is too long to read",
        ),
    ] {
        std::fs::write(rules.join(file), text).unwrap();
        let (out, err, code) = home.checked(ASK);
        assert_eq!((out.as_str(), code), ("", 1));
        assert!(err.contains(why) && err.contains("--no-review"), "{err}");
    }
    // One too long beside one that is not is named, and the rest are read.
    std::fs::write(rules.join("short.md"), "Be kind.").unwrap();
    let (out, err, code) = home.checked(ASK);
    assert_eq!(code, 0, "{err}");
    assert!(
        out.starts_with("Q1 ") && err.contains("rules.md"),
        "{out}{err}"
    );

    let home = checked_home("", WORDING);
    let _server = home.serve();
    let (_, err, code) = home.run(ASK);
    assert_eq!(code, 1);
    assert!(err.contains("claude is not on PATH"), "{err}");
    std::fs::remove_file(home.config().join("rules.md")).unwrap();
    let (_, err, code) = home.checked(ASK);
    assert_eq!(code, 1);
    assert!(
        err.contains("rules.md") && err.contains("--no-review"),
        "{err}"
    );
    let (_, err, code) = home.checked(&[ASK, &["--no-review"]].concat());
    assert_eq!((code, err.as_str()), (0, ""));
}

#[cfg(unix)]
#[test]
fn what_an_agent_leaves_running_ends_with_it() {
    let home = checked_home(
        "sleep 600 &\necho '{\"structured_output\": {\"findings\": []}}'",
        &format!("{WORDING}seconds = 60\n"),
    );
    let _server = home.serve();
    // It holds the agent's output open: left alone, the read would time out.
    let (out, err, code) = home.checked(ASK);
    assert_eq!((code, err.as_str()), (0, ""));
    assert!(out.starts_with("Q1 "), "{out}");
}

#[test]
fn an_agent_reads_its_inbox_replies_and_takes_over() {
    let home = Home::new("[desk]\nuser = \"Robin\"\n");
    let _server = home.serve();
    home.desk(&[ASK, &["--session", "lamps-lead"]].concat());
    home.desk(ASK);
    let line = |id: &str, says: &str, comments: u8| {
        format!("{id} decide lamps-1 open: {says} · {comments} comments · 0 marks\n")
    };
    let both = line("Q1", "Which wood?", 0) + &line("Q2", "Which wood?", 0);
    assert_eq!(home.desk(&["inbox"]), both);
    assert_eq!(home.desk(&["inbox"]), "\n");
    assert_eq!(home.desk(&["inbox", "--as", "other"]), both);
    assert_eq!(home.desk(&["inbox", "--all"]), both);

    let in_session = |session: &str, args: &[&str]| {
        let mut command = home.command(args);
        command.env("DESK_SESSION", session);
        ran(&mut command)
    };
    let (out, _, code) = in_session("lamps-lead-2", &["reply", "Q1", "Sanded\nboth."]);
    assert_eq!((out, code), (line("Q1", "Which wood?", 1), 0));
    let named = ["reply", "Q1", "And oiled.", "--author", "varnisher"];
    assert_eq!(in_session("lamps-lead-2", &named).2, 0);
    home.desk(&["reply", "Q1", "From a script."]);
    assert_eq!(home.desk(&["inbox"]), line("Q1", "Which wood?", 3));
    let shown = home.desk(&["show", "Q1"]);
    let said = "\nlamps-lead-2: Sanded both.\nvarnisher (lamps-lead-2): And oiled.\n\
                agent: From a script.\n";
    assert!(shown.ends_with(said), "{shown}");
    // Neither the user's name nor the login every agent runs under.
    for user in ["robin", "Robin", "ROBIN "] {
        let (_, err, code) = home.run(&["reply", "Q1", "Yes!", "--author", user]);
        assert_eq!(code, 1);
        assert!(err.contains("speaks for an agent"), "{err}");
    }
    assert_eq!(home.run(&["reply", "Q1"]).2, 2);

    let (_, err, code) = home.run(&["take", "Q1", "Q2"]);
    assert_eq!(code, 1);
    assert!(err.contains("--session"), "{err}");
    let (out, _, code) = in_session("lamps-lead-2", &["take", "Q1", "Q2"]);
    let tied = |id| {
        format!(
            "{id} is tied to tmux session lamps-lead-2: the Desk app tells it when Robin answers.\n"
        )
    };
    assert_eq!((out, code), (tied("Q1") + &tied("Q2"), 0));
    let json = home.desk(&["show", "Q2", "--json"]);
    assert!(json.contains("\"session\":\"lamps-lead-2\""), "{json}");
}
