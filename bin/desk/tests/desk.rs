//! Ahjo Desk through its own program: an agent asks, the user answers, the
//! agent hears it, with nothing but `desk` and a fresh folder.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// How long a step may take on a busy machine.
const PATIENCE: Duration = Duration::from_secs(60);

/// A home of the test's own with one desk server's file in it.
struct Home {
    dir: tempfile::TempDir,
}

/// What a command printed, its error output and its exit code.
type Ran = (String, String, i32);

impl Home {
    fn new(file: &str) -> Home {
        Home::with(&format!(
            "[server]\ndata = \"data\"\nlisten = \"127.0.0.1:0\"\n{file}"
        ))
    }

    fn with(text: &str) -> Home {
        let home = Home {
            dir: tempfile::tempdir().unwrap(),
        };
        let folder = home.config();
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("main.toml"), text).unwrap();
        home
    }

    /// Another machine of the user's, which has only `desk` and the address
    /// of this one's server.
    fn device(&self) -> Home {
        let at = std::fs::read_to_string(self.config().join("data/listen")).unwrap();
        Home::with(&format!("[server]\nhome = \"{}\"\n", at.trim()))
    }

    fn config(&self) -> PathBuf {
        self.dir.path().join(".config/ahjo/desk")
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_desk"));
        command
            .args(args)
            .current_dir(self.dir.path())
            .env_clear()
            .env("HOME", self.dir.path())
            .env("XDG_CONFIG_HOME", self.dir.path().join(".config"))
            .env("APPDATA", self.dir.path().join(".config"))
            .env("USER", "robin");
        // Windows opens no socket without it.
        if let Some(root) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", root);
        }
        command
    }

    fn run(&self, args: &[&str]) -> Ran {
        ran(self.command(args))
    }

    /// What a command that must succeed printed.
    fn desk(&self, args: &[&str]) -> String {
        let (out, err, code) = self.run(args);
        assert_eq!((code, err.as_str()), (0, ""), "desk {args:?}: {out}");
        out
    }

    fn serve(&self) -> Serving {
        self.until_it_answers(&["list"])
    }

    /// The same, for a home of several desks.
    fn serve_on(&self, desk: &str) -> Serving {
        self.until_it_answers(&["list", "--project", desk])
    }

    fn until_it_answers(&self, list: &[&str]) -> Serving {
        let child = self
            .command(&["serve"])
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let serving = Serving(child);
        let started = Instant::now();
        while self.run(list).2 != 0 {
            assert!(started.elapsed() < PATIENCE, "the server never answered");
            std::thread::sleep(Duration::from_millis(10));
        }
        serving
    }
}

fn ran(mut command: Command) -> Ran {
    let done = command.output().unwrap();
    (
        String::from_utf8(done.stdout).unwrap(),
        String::from_utf8(done.stderr).unwrap(),
        done.status.code().unwrap(),
    )
}

/// A server process, killed outright when dropped.
struct Serving(Child);

impl Drop for Serving {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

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

#[test]
fn an_agent_asks_the_user_answers_and_the_agent_reads_it() {
    let home = Home::new("[desk]\nuser = \"Robin\"\nurl = \"https://desk.example\"\n");
    let (_, err, code) = home.run(&["list"]);
    assert_eq!(
        (code, err.as_str()),
        (1, "desk: Ahjo Desk \"main\" is not running\n")
    );

    let _server = home.serve();
    assert_eq!(home.desk(ASK), "Q1 https://desk.example/#Q1\n");
    assert_eq!(
        home.desk(&["show", "Q1"]),
        "Q1 round 1 decide lamps-1 open: Which wood?\n\
         Option Oak: it lasts\nOption Ash: \nRecommend: Oak\n"
    );
    let open = "Q1 decide lamps-1 open: Which wood? · 0 comments · 0 marks\n";
    assert_eq!(home.desk(&["list", "--open"]), open);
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
            r#"{"bead": "lamps-1", "title": "T", "replies": []}"#,
            "Replies answer the marks of the round before: post them with --round",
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
}

/// What this desk cannot show yet is refused, never left out unsaid.
#[test]
fn what_the_desk_does_not_take_yet_is_refused() {
    let home = Home::new("");
    let _server = home.serve();
    for text in [
        r#"{"bead": "lamps-1", "title": "T", "media": ["/x.png"]}"#,
        r#"{"bead": "lamps-1", "title": "T", "options": [{"name": "A", "media": ["/x.png"]}]}"#,
        r#"{"bead": "lamps-1", "title": "T", "kind": "grill", "questions": [{"title": "Q"}]}"#,
        r#"{"bead": "lamps-1", "title": "T", "kind": "completion", "ending": "failed"}"#,
    ] {
        std::fs::write(home.dir.path().join("ask.json"), text).unwrap();
        let (out, err, code) = home.run(&["ask", "--file", "ask.json"]);
        assert_eq!((out.as_str(), code), ("", 1), "{text}");
        assert!(err.starts_with("desk: This desk does not take "), "{err}");
    }
    assert_eq!(home.desk(&["list"]), "\n");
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
        ran(command)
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
    use std::os::unix::fs::PermissionsExt;
    let home = Home::new(&format!("[desk]\nuser = \"Robin\"\n{check}"));
    let at = |name: &str| home.dir.path().join(name);
    std::fs::create_dir(at("bin")).unwrap();
    let script = format!(
        "#!/bin/sh\ncat > '{0}/prompt'\necho \"$*\" > '{0}/flags'\n{script}\n",
        home.dir.path().display()
    );
    std::fs::write(at("bin/claude"), script).unwrap();
    std::fs::set_permissions(at("bin/claude"), PermissionsExt::from_mode(0o755)).unwrap();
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
        ran(command)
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
