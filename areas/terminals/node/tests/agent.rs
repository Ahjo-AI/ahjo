//! An agent given work end to end, as ChatGPT drives it over MCP: find the
//! project, launch an agent on it with a brief, follow it with the long
//! poll, answer its menu and send it more. The agent is a stand-in script; a real
//! Claude Code or Codex needs a sign-in. Linux and macOS only; skips
//! without tmux unless `AHJO_REQUIRE_TMUX=1`.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ahjo_core::Error;
use ahjo_issue_contract::{Found, IssueRef, Resolver, Resolving};
use ahjo_node_kit::{Area, Built, Listing, Setup};
use ahjo_testkit::node::Node;
use ahjo_testkit::tmux::{
    Server, compile_program, eventually, runs_in, session_text, write_script,
};
use serde_json::{Value, json};

/// A stand-in coding agent. At its prompt it has bracketed paste on, as
/// Claude Code and Codex have; a message is worked on for a second of
/// output, and one that says "menu" is first asked about with a
/// numbered menu, answered by a key, and drawn over once answered as
/// theirs are. With `--ask-first` it asks before its
/// first prompt, as a harness asks to trust a folder. With `--menu-late`
/// it asks once a paste is in, as Codex draws its update menu late; with
/// `--quit` it exits before any prompt. With `--composer` it shows a
/// pasted message in a composer whose hint makes one that starts `1. ` read
/// as a menu, until Enter.
const STAND_IN: &str = r#"#!/bin/bash
menu() {
  printf 'Do you want to proceed?\n\xe2\x9d\xaf 1. Yes\n  2. No\n\nEsc to cancel\n'
  read -rsn1 key
  printf '\033[5A\033[J'
  echo "picked $key"
}
prompt() { printf '> \033[?2004h'; }
[ "$1" = --ask-first ] && menu
[ "$1" = --quit ] && { echo 'no account has quota left'; exit 1; }
prompt
if [ "$1" = --menu-late ]; then
  # Ready, then a menu over the prompt that took a paste.
  read -rsd '~' _; read -rsd '~' _
  sleep 0.3
  echo; menu; sleep 600
fi
if [ "$1" = --composer ]; then
  read -rsd '~' _; read -rsd '~' brief
  printf '\n\xe2\x9d\xaf %s\n\nEsc to cancel\n' "${brief%$'\e[201'}"
  read -rsn1 _
  printf '\033[2J\033[H'
  for i in 1 2 3 4 5 6 7 8 9; do echo "working $i"; sleep 0.2; done
  prompt; sleep 600
fi
while IFS= read -r line; do
  printf '\033[?2004l'
  line=${line//$'\e[200~'/}
  line=${line//$'\e[201~'/}
  echo "got: $line"
  [[ $line == *menu* ]] && menu
  for i in 1 2 3 4 5 6; do echo "working $i"; sleep 0.2; done
  echo "done: $line"
  prompt
done
"#;

/// The area with its waits shortened to what the stand-in needs: it
/// writes at least every 0.2 s while it works, so a second's quiet is idle.
const TERMINALS: Listing = Listing {
    build: &build,
    ..ahjo_terminals::LISTING
};

fn build(setup: &Setup) -> anyhow::Result<Built> {
    // Longer than a paste settles before its Enter, as the node's is.
    build_asking_for(setup, Duration::from_millis(1500))
}

/// [`TERMINALS`] giving up on a question sooner than a paste settles before
/// its Enter, as a node that stalls between the two does.
const HASTY_TERMINALS: Listing = Listing {
    build: &|setup| build_asking_for(setup, Duration::from_millis(300)),
    ..ahjo_terminals::LISTING
};

fn build_asking_for(setup: &Setup, asks_for: Duration) -> anyhow::Result<Built> {
    let timings = ahjo_terminals::Timings {
        engine: ahjo_terminals::EngineTimings {
            active_for: Duration::from_secs(1),
        },
        agent: ahjo_terminals::AgentTimings {
            asks_for,
            look_every: Duration::from_millis(100),
        },
    };
    ahjo_terminals::build_timed(setup, timings)
}

/// Issues as Terminals reaches it: `korpi-<n>` up to 99 is in Korpi's store.
struct Tracker(PathBuf);

impl Resolver for Tracker {
    fn resolve<'a>(&'a self, written: &'a str) -> Resolving<'a> {
        Box::pin(async move {
            let id = written.rsplit('#').next().unwrap_or_default().to_owned();
            let number = id
                .strip_prefix("korpi-")
                .and_then(|n| n.parse::<u32>().ok());
            match number {
                Some(1..100) => Ok(IssueRef::Bead {
                    node: "n".into(),
                    folder: self.0.join("projects/games/korpi").display().to_string(),
                    id,
                }),
                _ => Err(Error::new("not_found", format!("no issue {written}"))),
            }
        })
    }
    fn existing<'a>(&'a self, written: &'a str) -> Resolving<'a, Found> {
        Box::pin(async move {
            let reference = self.resolve(written).await?;
            let title = "Plan the island: the shore".to_owned();
            Ok(Found { reference, title })
        })
    }
}

struct NoPage;
impl Area for NoPage {}

const TRACKER: Listing = Listing {
    name: "tracker",
    kinds: &[],
    commands: &[],
    build: &|setup| {
        // The stand-ins' folder holds the node's own.
        let dir = setup.config.section::<TrackerConfig>("tracker")?.dir;
        setup
            .provided
            .provide::<dyn Resolver>(std::sync::Arc::new(Tracker(dir)))?;
        Built::now(NoPage)
    },
};

#[derive(Default, serde::Deserialize)]
struct TrackerConfig {
    dir: PathBuf,
}

struct Agents {
    node: Node,
    config: String,
    projects: PathBuf,
    tmux: Server,
}

impl Agents {
    async fn start(name: &str) -> Option<Agents> {
        Self::start_with(name, TERMINALS).await
    }

    async fn start_with(name: &str, terminals: Listing) -> Option<Agents> {
        let tmux = Server::start_in(name)?;
        let dir = tmux.dir().canonicalize().unwrap();
        let projects = dir.join("projects");
        for project in ["games/korpi", "korpikuusi", "games/kauri"] {
            std::fs::create_dir_all(projects.join(project).join(".beads")).unwrap();
            std::fs::write(projects.join(project).join(".beads/metadata.json"), "{}").unwrap();
        }
        std::fs::create_dir_all(projects.join("games/korpi/.git")).unwrap();
        let stand_in = dir.join("stand-in");
        write_script(&stand_in, STAND_IN);
        let launch = dir.join("launch.conf");
        std::fs::write(
            &launch,
            format!(
                "harness stand-in {0}\nharness asker {0} --ask-first\nharness claude {2}\nharness late {0} --menu-late\nharness quitter {0} --quit\nharness composer {0} --composer\nroot {1}\nsize 100x30\n",
                stand_in.display(),
                projects.display(),
                dir.join("claude").display()
            ),
        )
        .unwrap();
        let bd = ahjo_testkit::beads::fake_bd(&dir);
        // A list naming no workspace: one that is named and missing would
        // make every session private.
        std::fs::write(dir.join("private.json"), r#"{"roots": []}"#).unwrap();
        let config = format!(
            "[terminals]\nsocket = {:?}\nlaunch = {:?}\nbd = {:?}\nprivate_workspaces = {:?}\n[tracker]\ndir = {:?}\n",
            tmux.socket_path(),
            launch,
            bd,
            dir.join("private.json"),
            dir
        );
        let node = Node::start(&[terminals, TRACKER], &config).await.unwrap();
        Some(Agents {
            node,
            config,
            projects,
            tmux,
        })
    }

    async fn call(&self, tool: &str, arguments: Value) -> Result<Value, String> {
        self.node
            .call(tool, arguments)
            .await
            .map_err(|error| error.message)
    }

    fn project(&self, path: &str) -> String {
        self.projects.join(path).display().to_string()
    }
}

fn screen(answer: &Value) -> &str {
    answer["screen"].as_str().unwrap_or_default()
}

/// Gives `folder`'s store a config, as the stand-in `bd` prints it.
fn register(folder: &Path, config: Value) {
    std::fs::create_dir_all(folder.join(".beads")).unwrap();
    std::fs::write(folder.join(".beads/metadata.json"), "{}").unwrap();
    std::fs::write(folder.join(".beads/config.json"), config.to_string()).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_project_list_is_the_stores_with_their_names_and_status() {
    let Some(h) = Agents::start("project-register").await else {
        return;
    };
    register(
        &h.projects.join("games/korpi"),
        json!({"custom.project.name": "Korpi RPG", "custom.project.status": "paused"}),
    );
    register(
        &h.projects.join("games/archon"),
        json!({"custom.project.status": "retired"}),
    );
    // A Git repository without a store is no project.
    std::fs::create_dir_all(h.projects.join("code/git-only/.git")).unwrap();
    let broken = h.projects.join("games/broken");
    register(&broken, json!({}));
    std::fs::write(broken.join(".beads/broken"), "").unwrap();

    let listed = |answer: &Value| -> Vec<(String, String, String)> {
        answer["projects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| {
                let path = p["path"].as_str().unwrap();
                let at = Path::new(path).strip_prefix(&h.projects).unwrap();
                (
                    at.display().to_string(),
                    p["name"].as_str().unwrap().to_owned(),
                    p["status"].as_str().unwrap_or("").to_owned(),
                )
            })
            .collect()
    };
    let list = h.call("project_list", json!({})).await.unwrap();
    let row =
        |at: &str, name: &str, status: &str| (at.to_owned(), name.to_owned(), status.to_owned());
    assert_eq!(
        listed(&list),
        [
            row("games/broken", "broken", ""),
            row("games/kauri", "kauri", ""),
            row("games/korpi", "Korpi RPG", "paused"),
            row("korpikuusi", "korpikuusi", ""),
        ],
        "{list}"
    );
    let all = h
        .call("project_list", json!({ "retired": true }))
        .await
        .unwrap();
    assert!(
        listed(&all).contains(&row("games/archon", "archon", "retired")),
        "{all}"
    );

    // The store's name finds its project; a retired one only when asked.
    let found = h
        .call("project_search", json!({ "query": "rpg" }))
        .await
        .unwrap();
    assert_eq!(
        found["projects"][0]["path"],
        h.project("games/korpi"),
        "{found}"
    );
    let retired = h
        .call("project_search", json!({ "query": "archon" }))
        .await
        .unwrap();
    assert_eq!(retired["projects"], json!([]), "{retired}");
    let asked = h
        .call(
            "project_search",
            json!({ "query": "archon", "retired": true }),
        )
        .await
        .unwrap();
    assert_eq!(asked["projects"][0]["status"], "retired", "{asked}");

    // Launched by name, a retired project is not found, and the refusal
    // says how to find it; by its path it launches.
    let by_name = h
        .call("session_launch", json!({ "folder": "archon" }))
        .await
        .unwrap_err();
    assert!(
        by_name.contains("no project") && by_name.contains("--retired"),
        "{by_name}"
    );
    let by_path = h
        .call(
            "session_launch",
            json!({ "folder": h.project("games/archon") }),
        )
        .await
        .unwrap();
    assert_eq!(by_path["folder"], h.project("games/archon"), "{by_path}");

    // A store that cannot be read lists as unreadable, with why, and is not
    // launched by name: whether it is retired is not known.
    let broken = list["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["path"] == h.project("games/broken"))
        .unwrap();
    assert_eq!(broken["unreadable"], "database is locked", "{list}");
    let launched = h
        .call("session_launch", json!({ "folder": "broken" }))
        .await
        .unwrap_err();
    assert!(
        launched.contains("could not be read") && launched.contains("database is locked"),
        "{launched}"
    );
    h.node.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_brief_is_handed_to_an_agent_followed_and_answered() {
    let Some(h) = Agents::start("agent-brief").await else {
        return;
    };

    // A fragment finds the project; its own name comes first.
    let found = h
        .call("project_search", json!({ "query": "korpi" }))
        .await
        .unwrap();
    let paths: Vec<&str> = found["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["path"].as_str().unwrap())
        .collect();
    assert_eq!(
        paths,
        [h.project("games/korpi"), h.project("korpikuusi")],
        "{found}"
    );
    assert_eq!(found["projects"][0]["git"], true);
    let none = h
        .call("project_search", json!({ "query": "nowhere" }))
        .await
        .unwrap();
    assert!(none["none"].as_str().unwrap().contains("absolute path"));
    let fragment = h
        .call("project_search", json!({ "query": "kor" }))
        .await
        .unwrap();
    assert_eq!(
        fragment["projects"][0]["path"],
        h.project("games/korpi"),
        "{fragment}"
    );

    // A fragment two projects answer as well is refused, naming both.
    let tied = h
        .call(
            "session_launch",
            json!({ "folder": "kor", "brief": "Fix the build." }),
        )
        .await
        .unwrap_err();
    assert!(
        tied.contains("games/korpi") && tied.contains("korpikuusi"),
        "{tied}"
    );

    // A brief is for an agent: a shell is not given one.
    let shell = h
        .call(
            "session_launch",
            json!({ "folder": "korpi", "brief": "Fix the build.", "harness": "shell" }),
        )
        .await
        .unwrap_err();
    assert!(shell.contains("no agent harness"), "{shell}");
    let issue = h
        .call(
            "session_launch",
            json!({ "folder": "korpi", "brief": "Fix the build.", "issue": "korpi-700" }),
        )
        .await
        .unwrap_err();
    assert!(issue.contains("no issue korpi-700"), "{issue}");
    assert!(
        listed(&h, "korpi").await.is_null(),
        "refused before it starts"
    );

    // The old order, a harness where the folder goes, is refused, naming
    // the order there is; nothing starts.
    let url = h.node.url();
    let mut refused = Vec::new();
    let old = ["launch", "stand-in", "korpi", "--node", &url].map(str::to_owned);
    let code = ahjo_node_kit::cli::run("session", &old, &mut refused)
        .await
        .unwrap();
    assert_ne!(code, 0, "{}", String::from_utf8_lossy(&refused));
    let listed = h.call("session_list", json!({})).await.unwrap();
    assert_eq!(listed["sessions"], json!([]), "{listed}");
    let old = h
        .call(
            "session_launch",
            json!({ "folder": "stand-in", "brief": "korpi" }),
        )
        .await
        .unwrap_err();
    assert!(
        old.contains("not a folder") && old.contains("--harness stand-in"),
        "{old}"
    );
    // A fragment no project answers is refused, naming where it looked.
    let nowhere = h
        .call("session_launch", json!({ "folder": "nowhere" }))
        .await
        .unwrap_err();
    assert!(
        nowhere.contains(&h.projects.display().to_string()),
        "{nowhere}"
    );

    // Without a brief, a fragment and no harness start the launcher's first
    // agent in the project, and the answer says which, where and named what.
    let plain = h
        .call("session_launch", json!({ "folder": "kauri" }))
        .await
        .unwrap();
    assert_eq!(plain["name"], "kauri", "{plain}");
    assert_eq!(plain["folder"], h.project("games/kauri"), "{plain}");
    assert_eq!(plain["harness"], "stand-in", "{plain}");
    assert!(plain.get("brief_sent").is_none(), "{plain}");
    runs_in(&h.tmux, "kauri", Path::new(&h.project("games/kauri"))).await;
    h.call("session_delete", json!({ "session": "kauri" }))
        .await
        .unwrap();

    // The agent starts in the project, takes the brief and works on it.
    let started = h
        .call(
            "session_launch",
            json!({ "folder": "korpi", "brief": "Fix the build.", "issue": "korpi-7", "name": "korpi" }),
        )
        .await
        .unwrap();
    assert_eq!(started["name"], "korpi", "{started}");
    assert_eq!(started["folder"], h.project("games/korpi"));
    assert_eq!(started["harness"], "stand-in");
    assert_eq!(started["brief_sent"], true, "{started}");
    assert_eq!(started["state"], "working", "{started}");
    assert!(
        started["say"]
            .as_str()
            .unwrap()
            .starts_with("Opened korpi in Swarm"),
        "{started}"
    );
    assert!(
        screen(&started).contains("got: Fix the build."),
        "{started}"
    );

    // The long poll answers once the agent stops working, not at its end.
    let begun = Instant::now();
    let done = h
        .call("session_show", json!({ "session": "korpi", "wait": 60 }))
        .await
        .unwrap();
    assert_eq!(done["state"], "idle", "{done}");
    assert!(
        screen(&done).contains("done: Your issue: korpi-7"),
        "the issue ends the brief: {done}"
    );
    assert!(begun.elapsed() < Duration::from_secs(30), "{done}");
    let quick = Instant::now();
    let again = h
        .call("session_show", json!({ "session": "korpi", "wait": 60 }))
        .await
        .unwrap();
    assert_eq!(again["state"], "idle");
    assert!(
        quick.elapsed() < Duration::from_secs(5),
        "an agent not working is not waited on"
    );

    // A follow-up that brings a menu: the poll stops at the question.
    let replied = h
        .call(
            "session_reply",
            json!({ "session": "korpi", "text": "show me the menu" }),
        )
        .await
        .unwrap();
    assert_eq!(replied["sent"], "text");
    let asked = h
        .call("session_show", json!({ "session": "korpi", "wait": 30 }))
        .await
        .unwrap();
    assert_eq!(asked["state"], "needs-input", "{asked}");
    assert_eq!(asked["question"], "Do you want to proceed?", "{asked}");

    // A menu takes an option's number, not words.
    let words = h
        .call(
            "session_reply",
            json!({ "session": "korpi", "text": "yes, go on" }),
        )
        .await
        .unwrap_err();
    assert!(words.contains("number of an option"), "{words}");
    let picked = h
        .call("session_reply", json!({ "session": "korpi", "text": "1" }))
        .await
        .unwrap();
    assert_eq!(picked["sent"], "key");
    let after = h
        .call("session_show", json!({ "session": "korpi", "wait": 30 }))
        .await
        .unwrap();
    assert_eq!(after["state"], "idle", "{after}");
    assert!(screen(&after).contains("picked 1"), "{after}");

    // A second agent in the project gets a session of its own.
    let second = h
        .call(
            "session_launch",
            json!({ "folder": h.project("games/korpi"), "brief": "Write the notes." }),
        )
        .await
        .unwrap();
    assert_eq!(second["name"], "korpi-2", "{second}");

    // A session that ended is gone, not an error.
    h.call("session_delete", json!({ "session": "korpi-2" }))
        .await
        .unwrap();
    let gone = h
        .call("session_show", json!({ "session": "korpi-2" }))
        .await
        .unwrap();
    assert_eq!(gone["state"], "gone");
    h.node.stop().await;
}

/// An agent that asks something before its first prompt, as a harness asks
/// to trust a folder, is not sent the brief: the answer is the user's.
#[tokio::test(flavor = "multi_thread")]
async fn a_brief_waits_for_no_question_and_says_so() {
    let Some(h) = Agents::start("agent-ask").await else {
        return;
    };
    let begun = Instant::now();
    let started = h
        .call(
            "session_launch",
            json!({ "folder": "kauri", "brief": "Tidy the island.", "harness": "asker", "name": "kauri-ask" }),
        )
        .await
        .unwrap();
    assert_eq!(started["brief_sent"], false, "{started}");
    assert_eq!(started["state"], "needs-input", "{started}");
    assert_eq!(started["question"], "Do you want to proceed?");
    assert!(
        started["say"].as_str().unwrap().contains("not sent"),
        "{started}"
    );
    assert!(
        begun.elapsed() < Duration::from_secs(30),
        "a question ends the wait"
    );
    assert!(!screen(&started).contains("got:"), "{started}");

    // Answered, the agent comes to its prompt and the brief goes as a reply.
    h.call(
        "session_reply",
        json!({ "session": "kauri-ask", "text": "1" }),
    )
    .await
    .unwrap();
    let ready = h
        .call("session_show", json!({ "session": "kauri-ask" }))
        .await
        .unwrap();
    assert_ne!(ready["state"], "needs-input", "{ready}");
    h.call(
        "session_reply",
        json!({ "session": "kauri-ask", "text": "Tidy the island." }),
    )
    .await
    .unwrap();
    let done = h
        .call(
            "session_show",
            json!({ "session": "kauri-ask", "wait": 30 }),
        )
        .await
        .unwrap();
    assert!(screen(&done).contains("done: Tidy the island."), "{done}");
    h.node.stop().await;
}

/// A stand-in Claude Code 2.1.337 in a folder it does not trust: bracketed
/// paste on, it asks whether to trust the folder with options that carry
/// no numbers, `No, exit` chosen. The arrows move the choice and Enter
/// takes it: no quits, yes comes to its prompt, which echoes what it gets.
/// With `--unread` it asks in words no screen reader knows, and Enter
/// quits it.
const TRUST: &str = r#"
use std::io::{self, BufRead, Write};

fn ask(yes: bool, unread: bool) {
    let mut screen = String::from("\x1b[?2004h\x1b[2J\x1b[H");
    if unread {
        screen.push_str(" Trust the files here? Enter leaves.");
    } else {
        let mark = |on: bool| if on { " ❯ " } else { "   " };
        screen.push_str(&format!(
            " Accessing workspace:\n\n /work/kauri\n\n Quick safety check: Is this a project you \
             created or one you trust? (Like your own\n code, or work from your team).\n\n Claude \
             Code'll be able to read, edit, and execute files here.\n\n Security guide\n\n\
             {}No, exit\n{}Yes, I trust this folder\n\n Enter to confirm · Esc to cancel",
            mark(!yes),
            mark(yes)
        ));
    }
    print!("{screen}");
    io::stdout().flush().unwrap();
}

fn main() {
    let unread = std::env::args().any(|a| a == "--unread");
    std::process::Command::new("stty").arg("-echo").status().unwrap();
    let mut lines = io::stdin().lock().lines();
    ask(false, unread);
    let Some(Ok(answer)) = lines.next() else { return };
    if unread || !answer.contains("\x1b[B") {
        println!("\nClaude Code didn't start because this folder isn't trusted.");
        std::process::exit(1);
    }
    print!("\x1b[2J\x1b[H");
    loop {
        print!("❯ \x1b[?2004h");
        io::stdout().flush().unwrap();
        let Some(Ok(line)) = lines.next() else { return };
        println!("\x1b[?2004lgot: {}", line.replace("\x1b[200~", "").replace("\x1b[201~", ""));
    }
}
"#;

/// Claude Code's folder-trust question, whose options carry no numbers,
/// holds the brief: pasted with its Enter, it would choose `No, exit` and
/// quit (ahjo-iclt). Answered with the second option, the agent comes to
/// its prompt and takes the brief as a reply.
#[tokio::test(flavor = "multi_thread")]
async fn a_brief_waits_for_claudes_trust_question() {
    let Some(h) = Agents::start("agent-trust").await else {
        return;
    };
    compile_program(&h.tmux.dir().canonicalize().unwrap().join("claude"), TRUST);
    let begun = Instant::now();
    let started = h
        .call(
            "session_launch",
            json!({ "folder": "kauri", "brief": "Tidy the island.", "harness": "claude", "name": "kauri-trust" }),
        )
        .await
        .unwrap();
    assert_eq!(started["brief_sent"], false, "{started}");
    assert_eq!(started["state"], "needs-input", "{started}");
    assert_eq!(
        started["question"],
        "Is this a project you created or one you trust?"
    );
    assert!(
        begun.elapsed() < Duration::from_secs(30),
        "a question ends the wait"
    );
    assert!(!screen(&started).contains("didn't start"), "{started}");

    // The second option is the one under the chosen one.
    let trusted = h
        .call(
            "session_reply",
            json!({ "session": "kauri-trust", "text": "2" }),
        )
        .await
        .unwrap();
    assert_eq!(trusted["sent"], "key", "{trusted}");
    assert_ne!(trusted["state"], "needs-input", "{trusted}");
    assert!(!screen(&trusted).contains("didn't start"), "{trusted}");
    h.call(
        "session_reply",
        json!({ "session": "kauri-trust", "text": "Tidy the island." }),
    )
    .await
    .unwrap();
    let sessions = h.node.sessions();
    eventually("the agent takes the brief", || {
        session_text(sessions.as_ref(), "kauri-trust")?
            .contains("got: Tidy the island.")
            .then_some(())
    })
    .await;
    h.node.stop().await;
}

/// A harness that quits as its brief goes in did not take it, whatever
/// made it quit: a launch says so, rather than that the brief was sent
/// (ahjo-iclt).
#[tokio::test(flavor = "multi_thread")]
async fn a_harness_that_quits_as_its_brief_goes_in_did_not_take_it() {
    let Some(h) = Agents::start("agent-quits").await else {
        return;
    };
    compile_program(&h.tmux.dir().canonicalize().unwrap().join("claude"), TRUST);
    let begun = Instant::now();
    let started = h
        .call(
            "session_launch",
            json!({ "folder": "kauri", "brief": "Tidy the island.", "harness": "claude", "flags": "--unread", "name": "kauri-quits" }),
        )
        .await
        .unwrap();
    assert_eq!(started["brief_sent"], false, "{started}");
    let say = started["say"].as_str().unwrap();
    assert!(say.contains("quit"), "{started}");
    assert!(!say.contains("session_reply"), "{started}");
    let sessions = h.node.sessions();
    eventually("the harness's reason on screen", || {
        session_text(sessions.as_ref(), "kauri-quits")?
            .contains("didn't start")
            .then_some(())
    })
    .await;
    let front = h.tmux.display("kauri-quits", "#{pane_current_command}");
    assert_ne!(front, "claude", "Claude Code is gone: {started}");
    assert!(
        begun.elapsed() < Duration::from_secs(30),
        "the quit ends the wait: {started}"
    );
    h.node.stop().await;
}

/// A question drawn after the brief was pasted does not get its Enter,
/// which would answer it (ahjo-jxtq).
#[tokio::test(flavor = "multi_thread")]
async fn a_menu_that_comes_after_the_paste_is_not_answered() {
    let Some(h) = Agents::start("agent-late-menu").await else {
        return;
    };
    let started = h
        .call(
            "session_launch",
            json!({ "folder": "kauri", "brief": "Tidy the island.", "harness": "late", "name": "kauri-late" }),
        )
        .await
        .unwrap();
    assert_eq!(started["brief_sent"], false, "{started}");
    assert_eq!(started["state"], "needs-input", "{started}");
    let say = started["say"].as_str().unwrap();
    assert!(say.contains("withheld Enter"), "{started}");
    let sessions = h.node.sessions();
    let text = session_text(sessions.as_ref(), "kauri-late").unwrap();
    assert!(!text.contains("picked"), "the menu was answered: {text}");
    h.node.stop().await;
}

/// A brief that starts with a numbered line reads as a menu while its
/// composer holds it. However long that takes, the brief is on its way, and
/// the answer does not say it was not sent (ahjo-nsb6).
#[tokio::test(flavor = "multi_thread")]
async fn a_brief_on_its_way_in_is_not_said_to_be_unsent() {
    let Some(h) = Agents::start_with("agent-composer", HASTY_TERMINALS).await else {
        return;
    };
    let started = h
        .call(
            "session_launch",
            json!({ "folder": "kauri", "brief": "1. Tidy the island.", "harness": "composer", "name": "kauri-one" }),
        )
        .await
        .unwrap();
    assert_eq!(started["brief_sent"], true, "{started}");
    let sessions = h.node.sessions();
    eventually("the agent works on it", || {
        let text = session_text(sessions.as_ref(), "kauri-one")?;
        text.contains("working").then_some(())
    })
    .await;
    h.node.stop().await;
}

/// A harness that exits before it takes its brief leaves its shell, which
/// must not be given it (ahjo-jxtq).
#[tokio::test(flavor = "multi_thread")]
async fn a_brief_is_not_typed_into_the_shell_of_a_harness_that_quit() {
    let Some(h) = Agents::start("agent-quit-early").await else {
        return;
    };
    let ran = h.tmux.dir().canonicalize().unwrap().join("ran");
    let begun = Instant::now();
    let started = h
        .call(
            "session_launch",
            json!({ "folder": "kauri", "brief": format!("touch '{}'", ran.display()), "harness": "quitter", "name": "kauri-quit" }),
        )
        .await
        .unwrap();
    assert_eq!(started["brief_sent"], false, "{started}");
    let say = started["say"].as_str().unwrap();
    assert!(say.contains("quit before"), "{started}");
    assert!(!say.contains("session_reply"), "{started}");
    assert!(
        screen(&started).contains("no account has quota left"),
        "{started}"
    );
    assert!(!screen(&started).contains("touch"), "{started}");
    assert!(!ran.exists(), "the shell ran the brief");
    assert!(
        begun.elapsed() < Duration::from_secs(20),
        "the quit ends the wait"
    );
    h.node.stop().await;
}

/// A stand-in Claude Code, laid out as a live pane was when `session show`
/// read it as idle mid-turn (ahjo-xb6): its editor between rules, a footer
/// saying `esc to interrupt` while a turn runs, and its background agents
/// listed under the footer, the editor eleven rows above the bottom. Idle,
/// it is quiet. A message is met with a second and a half of silence, as
/// Claude Code takes a moment before it draws its turn; then the turn runs,
/// its spinner cycling every frame Claude Code draws off macOS, `*` among
/// them, until `stop` comes. Each frame is drawn in place in one write, so
/// no look sees half a frame.
const CLAUDE: &str = r#"
use std::io::{self, BufRead, Write};
use std::sync::mpsc;
use std::time::Duration;

fn main() {
    let (lines, read) = mpsc::channel();
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines() {
            lines.send(line.unwrap()).unwrap();
        }
    });
    let frames = ['·', '✢', '*', '✶', '✻', '✽'];
    let mut turn: Option<(String, usize)> = None;
    let mut drawn = false;
    loop {
        match read.recv_timeout(Duration::from_millis(80)) {
            Ok(line) if line.trim() == "stop" => (turn, drawn) = (None, false),
            Ok(line) => {
                std::thread::sleep(Duration::from_millis(1500));
                turn = Some((line, 0));
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
        // Idle, it draws once and is quiet.
        if turn.is_none() && std::mem::replace(&mut drawn, true) {
            continue;
        }
        let rule = "─".repeat(80);
        let (said, status, footer) = match &mut turn {
            Some((line, frame)) => {
                *frame += 1;
                let spinner = frames[*frame % frames.len()];
                (
                    format!("❯ {line}"),
                    format!("{spinner} Boogieing… ({}s · ↓ 1.2k tokens)", *frame / 12),
                    " · esc to interrupt",
                )
            }
            None => ("Claude Code".to_owned(), "✻ Churned for 1m 49s".to_owned(), ""),
        };
        let mut rows = vec![
            said,
            String::new(),
            status,
            String::new(),
            rule.clone(),
            "❯ ".to_owned(),
            rule,
            format!("  ⏵⏵ bypass permissions on (shift+tab to cycle){footer}"),
            String::new(),
            "  ● main".to_owned(),
        ];
        for lane in 1..=7 {
            rows.push(format!("  ◯ general-purpose  Lane {lane} … 33s · ↓ 57.9k tokens"));
        }
        // No newline, so stdout holds the frame until the flush.
        let mut frame = String::new();
        for (i, row) in rows.iter().enumerate() {
            frame.push_str(&format!("\x1b[{};1H{row}\x1b[K", i + 1));
        }
        frame.push_str("\x1b[J\x1b[6;3H");
        let mut out = io::stdout().lock();
        out.write_all(frame.as_bytes()).unwrap();
        out.flush().unwrap();
    }
}
"#;

/// The state of the session named `name` as `session list` has it.
async fn listed(h: &Agents, name: &str) -> Value {
    let listed = h.call("session_list", json!({})).await.unwrap();
    listed["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == name)
        .cloned()
        .unwrap_or_default()
}

/// A Claude Code session is working from a send until its turn ends, and
/// `session show --wait` waits that long: from the moment of the send,
/// before the agent draws anything, and whatever spinner frame or rows
/// under the footer it shows when looked at (ahjo-xb6).
#[tokio::test(flavor = "multi_thread")]
async fn a_claude_turn_is_working_until_it_ends() {
    let Some(h) = Agents::start("agent-claude").await else {
        return;
    };
    // A real executable named claude, so tmux reports the harness; the
    // launcher has it as `claude`.
    compile_program(&h.tmux.dir().canonicalize().unwrap().join("claude"), CLAUDE);
    h.call(
        "session_launch",
        json!({ "harness": "claude", "folder": h.project("games/kauri"), "name": "claude" }),
    )
    .await
    .unwrap();
    let sessions = h.node.sessions();
    eventually("the stand-in is drawn", || {
        session_text(sessions.as_ref(), "claude")?
            .contains("Churned")
            .then_some(())
    })
    .await;
    let deadline = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(10));
    while listed(&h, "claude").await["harness"] != "claude-code" {
        assert!(Instant::now() < deadline, "the harness is never known");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let idle = h
        .call("session_show", json!({ "session": "claude" }))
        .await
        .unwrap();
    assert_eq!(idle["state"], "idle", "{idle}");

    // Right after the send the agent has drawn nothing yet: a wait does
    // not end on the idle screen, and is still on when the turn shows.
    h.call(
        "session_send",
        json!({ "session": "claude", "text": "Map the glossary." }),
    )
    .await
    .unwrap();
    let begun = Instant::now();
    let first = h
        .call("session_show", json!({ "session": "claude", "wait": 3 }))
        .await
        .unwrap();
    assert_eq!(first["state"], "working", "{first}");
    assert!(begun.elapsed() >= Duration::from_secs(3), "{first}");
    // Looked at many times over the spinner's frames, it is always working.
    for _ in 0..12 {
        let now = h
            .call("session_show", json!({ "session": "claude" }))
            .await
            .unwrap();
        assert_eq!(now["state"], "working", "{now}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // A wait lasts while the turn runs.
    let begun = Instant::now();
    let waited = h
        .call("session_show", json!({ "session": "claude", "wait": 2 }))
        .await
        .unwrap();
    assert_eq!(waited["state"], "working", "{waited}");
    assert!(begun.elapsed() >= Duration::from_secs(2), "{waited}");

    // The turn ends during a wait: the wait ends with it.
    let show = h.call("session_show", json!({ "session": "claude", "wait": 30 }));
    let stop = async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        h.call(
            "session_send",
            json!({ "session": "claude", "text": "stop" }),
        )
        .await
        .unwrap();
    };
    let begun = Instant::now();
    let (done, ()) = tokio::join!(show, stop);
    let done = done.unwrap();
    assert_eq!(done["state"], "idle", "{done}");
    assert!(screen(&done).contains("Churned"), "{done}");
    let took = begun.elapsed();
    assert!(
        took >= Duration::from_secs(1) && took < Duration::from_secs(20),
        "{took:?}: {done}"
    );
    h.node.stop().await;
}

/// One `session wait` on the session `kauri`, from `since`.
async fn wait_on(h: &Agents, since: Option<&str>, seconds: u64) -> Value {
    h.call(
        "session_wait",
        json!({ "session": ["kauri"], "since": since, "seconds": seconds }),
    )
    .await
    .unwrap()
}

/// Waits from `since` until the session's state and report are as `wanted`
/// says, each wait answering because something changed, never because it
/// ran out. Returns the answer that matched.
async fn wait_until(h: &Agents, since: &str, wanted: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(20));
    let mut cursor = since.to_owned();
    loop {
        let answer = wait_on(h, Some(&cursor), 30).await;
        assert_eq!(answer["changed"], true, "a wait ran out: {answer}");
        if wanted(&answer["sessions"][0]) {
            return answer;
        }
        assert!(Instant::now() < deadline, "never as wanted: {answer}");
        cursor = answer["cursor"].as_str().unwrap().to_owned();
    }
}

/// ahjo-y5sq: a program that shows sessions' states (Totem) follows them
/// with `session wait` instead of listing every two seconds. Without a
/// cursor it answers at once; from a cursor it waits while nothing changes
/// and answers as soon as the agent works, finishes, its report is seen or
/// the session goes.
#[tokio::test(flavor = "multi_thread")]
async fn a_wait_answers_when_an_agents_state_changes() {
    let Some(h) = Agents::start("agent-wait").await else {
        return;
    };
    h.call(
        "session_launch",
        json!({ "harness": "stand-in", "folder": h.project("games/kauri"), "name": "kauri" }),
    )
    .await
    .unwrap();
    let now = wait_on(&h, None, 0).await;
    let idle = match now["sessions"][0]["state"] == "idle" {
        true => now,
        false => {
            wait_until(&h, now["cursor"].as_str().unwrap(), |s| {
                s["state"] == "idle"
            })
            .await
        }
    };
    let id = idle["sessions"][0]["session"].as_str().unwrap().to_owned();
    assert_eq!(idle["sessions"][0]["name"], "kauri", "{idle}");
    let cursor = idle["cursor"].as_str().unwrap().to_owned();

    // Nothing happens: the wait runs its time and says so.
    let begun = Instant::now();
    let quiet = wait_on(&h, Some(&cursor), 1).await;
    assert!(begun.elapsed() >= Duration::from_secs(1), "{quiet}");
    assert_eq!(quiet["changed"], false, "{quiet}");
    assert_eq!(quiet["cursor"], cursor.as_str(), "{quiet}");

    // The agent is given work: the wait answers as it starts.
    let send = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        h.call(
            "session_send",
            json!({ "session": "kauri", "text": "Fix it." }),
        )
        .await
        .unwrap();
    };
    let begun = Instant::now();
    let (working, ()) = tokio::join!(wait_on(&h, Some(&cursor), 30), send);
    assert_eq!(working["changed"], true, "{working}");
    assert_eq!(working["sessions"][0]["state"], "working", "{working}");
    assert!(begun.elapsed() < Duration::from_secs(10), "{working}");

    // Its turn ends and its hook reports: finished, and news.
    let cursor = working["cursor"].as_str().unwrap().to_owned();
    let idle = wait_until(&h, &cursor, |s| s["state"] == "idle").await;
    let url = format!(
        "{}/api/agent/event?session=%24{}&event=finished",
        h.node.url(),
        &id[1..]
    );
    tokio::task::spawn_blocking(move || {
        ahjo_node_kit::hook::report(&[url, "{\"message\":\"Fixed it\"}".into()])
    })
    .await
    .unwrap();
    let finished = wait_until(&h, idle["cursor"].as_str().unwrap(), |s| {
        s["state"] == "finished"
    })
    .await;
    let report = &finished["sessions"][0]["report"];
    assert_eq!(report["summary"], "Fixed it", "{finished}");
    assert_eq!(report["seen"], false, "{finished}");

    // Someone looks at it: seen.
    h.call("session_mark_seen", json!({ "session": "kauri" }))
        .await
        .unwrap();
    let seen = wait_until(&h, finished["cursor"].as_str().unwrap(), |s| {
        s["report"]["seen"] == true
    })
    .await;

    // The session ends: gone, under the name it was asked by.
    h.call("session_delete", json!({ "session": "kauri" }))
        .await
        .unwrap();
    let gone = wait_until(&h, seen["cursor"].as_str().unwrap(), |s| {
        s["state"] == "gone"
    })
    .await;
    assert_eq!(gone["sessions"][0]["session"], "kauri", "{gone}");
    h.node.stop().await;
}

/// A session launched by path in a folder inside a project is named after
/// the project's folder and its own (ahjo-9exi): `engine` alone grouped
/// with nothing. The node names it from the projects it last walked and
/// never waits on a walk for a launch.
#[tokio::test]
async fn a_session_in_a_folder_inside_a_project_starts_with_the_projects_name() {
    let Some(h) = Agents::start("project-names").await else {
        return;
    };
    let engine = h.projects.join("games/kauri/engine");
    std::fs::create_dir_all(&engine).unwrap();
    let launch = |folder: String| {
        let h = &h;
        async move {
            h.call("session_launch", json!({ "folder": folder }))
                .await
                .unwrap()["name"]
                .as_str()
                .unwrap()
                .to_owned()
        }
    };
    let first = launch(engine.display().to_string()).await;
    assert!(
        first == "engine" || first == "kauri-engine",
        "before a walk, the folder alone or with its project: {first}"
    );
    // Once the node has walked its projects, the name carries the project.
    h.call("project_list", json!({})).await.unwrap();
    let second = launch(engine.display().to_string()).await;
    assert!(second.starts_with("kauri-engine"), "{second}");
    assert_eq!(launch(h.project("games/kauri")).await, "kauri");
    h.node.stop().await;
}

/// A stand-in harness that tmux knows by its own name and that does
/// nothing: the agent whose session a command line is run from.
const IDLE_CLAUDE: &str = r#"
fn main() {
    loop {
        std::thread::sleep(std::time::Duration::from_secs(60));
    }
}
"#;

/// Text an agent sends from its session starts with the line naming that
/// session, its harness and what of its model and effort it knows; the
/// command line finds the session from its tmux pane. A shell's pane, or
/// a process in no pane, has no sender.
#[tokio::test(flavor = "multi_thread")]
async fn a_brief_from_an_agents_session_names_that_session() {
    use ahjo_node_kit::from::{META, Session};
    let Some(h) = Agents::start("agent-from").await else {
        return;
    };
    let dir = h.tmux.dir().canonicalize().unwrap();
    compile_program(&dir.join("claude"), IDLE_CLAUDE);
    h.tmux.run(&[
        "new-session",
        "-d",
        "-s",
        "lead",
        &dir.join("claude").display().to_string(),
    ]);
    h.tmux.new_session("perttu", 100, 30);
    eventually("the lead's harness runs", || {
        (h.tmux.display("=lead:", "#{pane_current_command}") == "claude").then_some(())
    })
    .await;
    let socket = format!("{},1,0", h.tmux.socket_path().display());
    let in_pane = |session: &str| {
        let pane = h.tmux.display(&format!("={session}:"), "#{pane_id}");
        let socket = socket.clone();
        move |name: &str| match name {
            "TMUX" => Some(socket.clone()),
            "TMUX_PANE" => Some(pane.clone()),
            "CLAUDE_EFFORT" => Some("high".to_owned()),
            name => std::env::var(name).ok().filter(|_| name == "AHJO_TMUX"),
        }
    };
    let lead = Session::of(&in_pane("lead"))
        .await
        .expect("the lead's session");
    let id = h.tmux.display("=lead:", "#{session_id}");
    assert_eq!(
        lead,
        Session {
            name: "lead".into(),
            id: id.clone(),
            harness: Some("claude-code".into()),
            model: None,
            effort: Some("high".into()),
            // What this machine calls private is no matter here.
            is_open: lead.is_open,
        }
    );
    assert_eq!(
        Session::of(&in_pane("perttu")).await,
        None,
        "a shell is no agent"
    );
    let outside = |name: &str| in_pane("lead")(name).filter(|_| name != "TMUX_PANE");
    assert_eq!(Session::of(&outside).await, None, "in no pane, no sender");

    let meta = json!({ META: lead });
    let started = h
        .node
        .call_with_meta(
            "session_launch",
            json!({ "folder": "korpi", "brief": "Fix the build.", "issue": "korpi-7", "name": "korpi" }),
            meta,
        )
        .await
        .unwrap();
    let from = format!("[from lead ({id}) · claude-code · high · korpi-7]");
    assert!(
        screen(&started).contains(&format!("got: {from}")),
        "the line comes first: {started}"
    );
    h.node.stop().await;
}

/// A stand-in Claude Code that tmux knows by its name: at its prompt it has
/// bracketed paste on, and it echoes each line it is given.
const ECHO_CLAUDE: &str = r#"
use std::io::{self, BufRead, Write};

fn main() {
    // Only what it got shows, each line once.
    let _ = std::process::Command::new("stty").arg("-echo").status();
    print!("\x1b[?2004h");
    io::stdout().flush().unwrap();
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { return };
        println!("got: {}", line.replace("\x1b[200~", "").replace("\x1b[201~", ""));
    }
}
"#;

/// The text an agent's call sends names that agent only when it goes to an
/// agent as words: not to a shell, which would run the line, not as a
/// menu's answer or a slash command, not as an unsubmitted draft. A text
/// passed on keeps its sender's line under the forwarder's; one that
/// starts with the forwarder's own line gets no second.
#[tokio::test(flavor = "multi_thread")]
async fn a_send_names_its_agent_only_to_an_agent_and_only_in_words() {
    use ahjo_node_kit::from::META;
    let Some(h) = Agents::start("agent-send-from").await else {
        return;
    };
    compile_program(
        &h.tmux.dir().canonicalize().unwrap().join("claude"),
        ECHO_CLAUDE,
    );
    h.call(
        "session_launch",
        json!({ "folder": "kauri", "harness": "claude", "name": "echo" }),
    )
    .await
    .unwrap();
    eventually("the echoing claude runs", || {
        (h.tmux.display("=echo:", "#{pane_current_command}") == "claude").then_some(())
    })
    .await;
    h.tmux.new_session("perttu", 100, 30);
    let meta = json!({ META: { "name": "lead", "id": "$1", "harness": "claude-code" } });
    let send = |session: &'static str, text: &'static str, more: Value| {
        let mut args = json!({ "session": session, "text": text });
        args.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        let meta = meta.clone();
        let node = &h.node;
        async move {
            node.call_with_meta("session_send", args, meta)
                .await
                .unwrap()
        }
    };
    // The echo's screen once it shows `wanted`.
    let agents = &h;
    let shows = |wanted: &'static str| async move {
        let deadline = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(10));
        loop {
            let read = agents
                .call("session_read", json!({ "session": "echo" }))
                .await
                .unwrap();
            let text = read["text"].as_str().unwrap_or_default().to_owned();
            if text.contains(wanted) {
                return text;
            }
            assert!(Instant::now() < deadline, "never showed {wanted:?}: {text}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let lead = "got: [from lead ($1) · claude-code]";

    send("echo", "Look at this.", json!({ "issue": "korpi-7" })).await;
    let screen = shows("got: Look at this.").await;
    assert!(
        screen.contains("got: [from lead ($1) · claude-code · korpi-7]\ngot: Look at this."),
        "{screen}"
    );
    send("echo", "1", json!({})).await;
    send("echo", "/compact", json!({})).await;
    send("echo", "a draft", json!({ "enter": false })).await;
    h.call(
        "session_send_keys",
        json!({ "session": "echo", "keys": ["Enter"] }),
    )
    .await
    .unwrap();
    let screen = shows("got: a draft").await;
    assert!(
        screen.contains("got: 1\ngot: /compact\n"),
        "keys go as they are: {screen}"
    );
    assert!(
        !screen.contains(lead),
        "keys and a draft name no one: {screen}"
    );

    send("echo", "[from ops ($9)]\nPassed on.", json!({})).await;
    let screen = shows("got: Passed on.").await;
    assert!(
        screen.contains(&format!("{lead}\ngot: [from ops ($9)]\ngot: Passed on.")),
        "the forwarder above the sender: {screen}"
    );
    send(
        "echo",
        "[from lead ($1) · claude-code · korpi-7]\nMine.",
        json!({}),
    )
    .await;
    let screen = shows("got: Mine.").await;
    assert!(
        screen
            .contains("got: Passed on.\ngot: [from lead ($1) · claude-code · korpi-7]\ngot: Mine."),
        "the sender's own line once: {screen}"
    );

    let shell = h
        .node
        .call_with_meta(
            "session_send",
            json!({ "session": "perttu", "text": "echo shell-$((6*7))" }),
            meta.clone(),
        )
        .await
        .unwrap();
    assert_eq!(shell["sent"], true);
    let screen = eventually("the shell ran it", || {
        let screen = h.tmux.run(&["capture-pane", "-p", "-t", "=perttu:"]);
        screen
            .lines()
            .any(|l| l.trim() == "shell-42")
            .then_some(screen)
    })
    .await;
    assert!(!screen.contains("[from"), "a shell is no agent: {screen}");
    h.node.stop().await;
}

/// A Python stand-in for Freehand: its composer, and a running turn once a
/// line comes in. Run through its `#!` line, it shows as `python3` in tmux,
/// as Freehand does.
const FREEHAND: &str = r#"#!/usr/bin/python3
import sys, time
rule = "─" * 60
def draw(working):
    sys.stdout.write("\033[2J\033[H")
    if working:
        sys.stdout.write("● Working (3s · esc to interrupt)\n\n")
    sys.stdout.write(rule + "\n")
    hint = "Write to the model; it reads this before its next step" if working else "Ask anything · / commands · @ files"
    sys.stdout.write("› " + hint + "\n" + rule + "\n")
    sys.stdout.write("  gpt-6-luna · high   " + ("enter queues a message" if working else "? for shortcuts") + "\n")
    sys.stdout.flush()
draw(False)
for line in sys.stdin:
    draw(True)
time.sleep(600)
"#;

/// A pane running Freehand is a Freehand session: Python by tmux's name,
/// Freehand by its own, idle at its composer and working once sent to.
#[tokio::test(flavor = "multi_thread")]
async fn a_freehand_session_is_known_through_its_python() {
    let Some(h) = Agents::start("agent-freehand").await else {
        return;
    };
    let fake = h.tmux.dir().canonicalize().unwrap().join("freehand");
    write_script(&fake, FREEHAND);
    // Started as a user would start it, not through the launcher.
    h.tmux.run(&[
        "new-session",
        "-d",
        "-s",
        "fh",
        "-x",
        "100",
        "-y",
        "30",
        &fake.to_string_lossy(),
    ]);
    let deadline = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(10));
    while listed(&h, "fh").await["harness"] != "freehand" {
        assert!(Instant::now() < deadline, "the harness is never known");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        h.tmux
            .display("fh", "#{pane_current_command}")
            .starts_with("python"),
        "tmux names the interpreter"
    );
    let idle = h
        .call("session_show", json!({ "session": "fh" }))
        .await
        .unwrap();
    assert_eq!(idle["state"], "idle", "{idle}");
    h.call(
        "session_send",
        json!({ "session": "fh", "text": "Map the glossary." }),
    )
    .await
    .unwrap();
    eventually("the turn shows", || {
        session_text(h.node.sessions().as_ref(), "fh")?
            .contains("esc to interrupt")
            .then_some(())
    })
    .await;
    let working = h
        .call("session_show", json!({ "session": "fh" }))
        .await
        .unwrap();
    assert_eq!(working["state"], "working", "{working}");
    h.node.stop().await;
}

/// A session belongs to the project it was started in, wherever its pane
/// goes; one started in a private workspace stays private and tells agents
/// neither its folder nor its project.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_belongs_to_the_project_it_was_started_in() {
    let Some(h) = Agents::start("session-project").await else {
        return;
    };
    let root = h.tmux.dir().canonicalize().unwrap();
    let worktree = root.join("copies/korpi-fix");
    std::fs::create_dir_all(&worktree).unwrap();
    std::fs::create_dir_all(h.projects.join("games/korpi/.git/worktrees/fix")).unwrap();
    std::fs::write(
        worktree.join(".git"),
        format!("gitdir: {}/.git/worktrees/fix\n", h.project("games/korpi")),
    )
    .unwrap();
    let secret = h.projects.join("secret");
    register(&secret, json!({}));
    std::fs::write(
        root.join("private.json"),
        json!({ "roots": [{ "path": secret }] }).to_string(),
    )
    .unwrap();
    let start = |name: &str, folder: &Path| {
        let folder = folder.display().to_string();
        h.tmux.run(&[
            "new-session",
            "-d",
            "-s",
            name,
            "-c",
            &folder,
            "-x",
            "100",
            "-y",
            "30",
        ]);
    };
    start("inside", &h.projects.join("games/korpi"));
    start("beside", &worktree);
    start("nowhere", &root);
    start("hidden", &secret);
    // A worktree of a private project, outside the private workspace.
    let copy = root.join("copies/secret-fix");
    std::fs::create_dir_all(&copy).unwrap();
    std::fs::create_dir_all(secret.join(".git/worktrees/fix")).unwrap();
    std::fs::write(
        copy.join(".git"),
        format!("gitdir: {}/.git/worktrees/fix\n", secret.display()),
    )
    .unwrap();
    start("hidden-copy", &copy);
    // A relay step's copies of a private folder and of a project's.
    for (step, original) in [
        ("secret-step", secret.clone()),
        ("korpi-step", h.projects.join("games/korpi")),
    ] {
        let holder = root.join("folder-attempts").join(step);
        std::fs::create_dir_all(holder.join("work")).unwrap();
        ahjo_node_kit::copied::mark(&holder, &original).unwrap();
        start(step, &holder.join("work"));
    }
    // A step of a run started in the private folder's copy.
    let holder = root.join("folder-attempts/secret-again");
    std::fs::create_dir_all(holder.join("work")).unwrap();
    let first = root.join("folder-attempts/secret-step/work");
    ahjo_node_kit::copied::mark(&holder, &first).unwrap();
    start("secret-again", &holder.join("work"));
    // More that stand for the private folder, or may: each a folder by the
    // name of its session.
    let mut stands = Vec::new();
    let mut stand = |name: &'static str, folder: std::path::PathBuf| {
        std::fs::create_dir_all(&folder).unwrap();
        start(name, &folder);
        stands.push(name);
    };
    let copy_of = |name: &str, source: &Path| {
        let holder = root.join("folder-attempts").join(name);
        std::fs::create_dir_all(&holder).unwrap();
        ahjo_node_kit::copied::mark(&holder, source).unwrap();
        holder.join("work")
    };
    let worktree_of = |name: &str, main: &Path| {
        let folder = root.join("copies").join(name);
        let own = main.join(".git/worktrees").join(name);
        std::fs::create_dir_all(&own).unwrap();
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(".git"), format!("gitdir: {}\n", own.display())).unwrap();
        folder
    };
    // A project's copy put in the private folder with its mark, and run from
    // there.
    let moved = secret.join("moved");
    std::fs::create_dir_all(moved.join("work")).unwrap();
    ahjo_node_kit::copied::mark(&moved, &h.projects.join("games/korpi")).unwrap();
    stand("from-moved", copy_of("from-moved", &moved.join("work")));
    // A copy whose mark does not read.
    let unread = root.join("folder-attempts/unread");
    std::fs::create_dir_all(unread.join(ahjo_node_kit::copied::MARK)).unwrap();
    stand("unread", unread.join("work"));
    // A worktree made of a private copy, and a copy of that worktree.
    let of_copy = worktree_of("of-copy", &first);
    stand("of-copy", of_copy.clone());
    stand("of-that", copy_of("of-that", &of_copy));
    // A copy of a folder in a private project's worktree, which is gone.
    let brief = worktree_of("brief", &secret);
    std::fs::create_dir_all(brief.join("docs")).unwrap();
    let docs = copy_of("docs", &brief.join("docs"));
    std::fs::remove_dir_all(&brief).unwrap();
    stand("docs", docs);
    // A worktree left of a private copy that was cleared.
    let cleared = copy_of("cleared", &secret);
    let left = worktree_of("left", &cleared);
    std::fs::remove_dir_all(cleared.parent().unwrap()).unwrap();
    stand("left", left);
    let deadline = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(20));
    let early = loop {
        let found = listed(&h, "hidden-copy").await;
        if !found.is_null() {
            break found;
        }
        assert!(Instant::now() < deadline, "hidden-copy is never listed");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert!(early.get("launch_folder").is_none(), "{early}");
    h.call("project_list", json!({})).await.unwrap();
    for name in ["inside", "hidden"] {
        h.tmux.run(&[
            "send-keys",
            "-t",
            name,
            &format!("cd {}", root.display()),
            "Enter",
        ]);
        eventually("the pane moved", || {
            (h.tmux.display(name, "#{pane_current_path}") == root.display().to_string())
                .then_some(())
        })
        .await;
    }

    let deadline = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(20));
    while listed(&h, "inside").await["project"]["folder"] != h.project("games/korpi")
        || listed(&h, "beside").await["project"]["folder"] != h.project("games/korpi")
        || listed(&h, "korpi-step").await["project"]["folder"] != h.project("games/korpi")
        || listed(&h, "secret-step").await.is_null()
        || listed(&h, "secret-again").await.is_null()
    {
        assert!(
            Instant::now() < deadline,
            "{} {} {} {} {}",
            listed(&h, "inside").await,
            listed(&h, "beside").await,
            listed(&h, "korpi-step").await,
            listed(&h, "secret-step").await,
            listed(&h, "secret-again").await
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let inside = listed(&h, "inside").await;
    assert_eq!(
        inside["launch_folder"],
        h.project("games/korpi"),
        "{inside}"
    );
    assert_eq!(inside["project"]["name"], "korpi", "{inside}");
    let nowhere = listed(&h, "nowhere").await;
    assert_eq!(nowhere["launch_folder"], root.display().to_string());
    assert!(nowhere.get("project").is_none(), "{nowhere}");
    let asked = async |name: &str| {
        let session = json!({ "session": name });
        h.call("session_list_windows", session).await.unwrap()["private"].clone()
    };
    for name in &stands {
        while listed(&h, name).await.is_null() {
            assert!(Instant::now() < deadline, "{name} is never listed");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    let hidden = ["hidden", "hidden-copy", "secret-step", "secret-again"];
    for name in hidden.into_iter().chain(stands) {
        // Asked, it reads the folder first: until then every one is private.
        assert_eq!(asked(name).await, true, "{name}");
        let hidden = listed(&h, name).await;
        assert!(
            hidden.get("project").is_none() && hidden.get("launch_folder").is_none(),
            "{hidden}"
        );
    }
    // A pane that goes into a private workspace makes its session private
    // as asked, before the session list has read its folder again, and so
    // does a pane beside the one shown.
    assert_eq!(asked("hidden").await, true);
    assert_eq!(asked("nowhere").await, false);
    let secret = secret.display().to_string();
    h.tmux
        .run(&["split-window", "-d", "-t", "nowhere", "-c", &secret]);
    eventually("the second pane in the private workspace", || {
        (h.tmux.display("nowhere:.1", "#{pane_current_path}") == secret).then_some(())
    })
    .await;
    assert_eq!(asked("nowhere").await, true);
    // Other areas are told the same, by name.
    let mut names = h.node.sessions().private_names().await.unwrap();
    names.sort();
    let private = [
        "docs",
        "from-moved",
        "hidden",
        "hidden-copy",
        "left",
        "nowhere",
        "of-copy",
        "of-that",
        "secret-again",
        "secret-step",
        "unread",
    ];
    assert_eq!(names, private);
    // They are not told from an earlier listing while the server refuses one.
    let socket = h.tmux.socket_path();
    let mode = |mode| std::fs::set_permissions(&socket, PermissionsExt::from_mode(mode)).unwrap();
    mode(0o000);
    let refused = h.node.sessions().private_names().await;
    mode(0o700);
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("could not be listed"), "{refused}");
    let after = h.node.sessions().private_names().await.unwrap();
    assert_eq!(after.len(), private.len());
    // A project made since, inside another, is found for a session in it.
    let new = h.projects.join("games/korpi/tools");
    std::fs::create_dir_all(&new).unwrap();
    start("older", &new);
    while listed(&h, "older").await["project"]["folder"] != h.project("games/korpi") {
        assert!(Instant::now() < deadline, "{}", listed(&h, "older").await);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    register(&new, json!({}));
    start("newer", &new);
    while listed(&h, "newer").await["project"]["folder"] != new.display().to_string() {
        assert!(Instant::now() < deadline, "{}", listed(&h, "newer").await);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let of = async |project: &str| {
        let found = h
            .call("session_list", json!({ "project": project }))
            .await?;
        let mut names: Vec<String> = (found["sessions"].as_array().unwrap().iter())
            .map(|s| s["name"].as_str().unwrap().to_owned())
            .collect();
        names.sort();
        Ok::<_, String>(names)
    };
    assert_eq!(
        of("korpi").await.unwrap(),
        ["beside", "inside", "korpi-step"]
    );
    assert_eq!(
        of(&h.project("games/korpi")).await.unwrap(),
        ["beside", "inside", "korpi-step"]
    );
    assert_eq!(of("secret").await.unwrap(), Vec::<String>::new());
    let none = of(&root.display().to_string()).await.unwrap_err();
    assert!(none.contains("not a project's folder"), "{none}");
    h.node.stop().await;
}

/// A session launched for an issue is marked with it before its harness
/// starts, and stays so through a rename and a node restart; `session
/// edit` changes the issue and never makes a session dedicated.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_knows_the_issue_it_works_on() {
    let Some(h) = Agents::start("session-issue").await else {
        return;
    };
    let reference = |n: u32| format!("bead:n:{}#korpi-{n}", h.project("games/korpi"));
    // The stand-in writes what its session is marked with as it starts.
    let marks = h.tmux.dir().join("marks");
    write_script(
        &h.tmux.dir().canonicalize().unwrap().join("stand-in"),
        format!(
            "#!/bin/bash\n{} -S {} display -p -t \"$TMUX_PANE\" '#{{@ahjo-dedicated}} #{{@ahjo-issue}}' > {}\n{}",
            std::env::var("AHJO_TMUX").unwrap_or_else(|_| "tmux".into()),
            h.tmux.socket_path().display(),
            marks.display(),
            STAND_IN.trim_start_matches("#!/bin/bash\n"),
        ),
    );
    let started = h
        .call(
            "session_launch",
            json!({ "folder": "korpi", "issue": "korpi-7" }),
        )
        .await
        .unwrap();
    assert_eq!(started["brief_sent"], true, "{started}");
    assert_eq!(started["name"], "plan-the-island-the-shore", "{started}");
    assert!(
        screen(&started).contains("got: You lead issue korpi-7."),
        "{started}"
    );
    assert_eq!(
        std::fs::read_to_string(&marks).unwrap().trim(),
        format!(
            "{} {1} {1}",
            started["session"].as_str().unwrap(),
            reference(7)
        ),
        "marked before the harness started"
    );
    let found = listed(&h, "plan-the-island-the-shore").await;
    assert_eq!(found["issue"], reference(7), "{found}");
    assert_eq!(found["dedicated"], true, "{found}");

    let before = listed(&h, "plan-the-island-the-shore").await;
    assert!(before["created"].as_i64() > Some(0), "{before}");
    h.call(
        "session_edit",
        json!({ "session": "plan-the-island-the-shore", "name": "lead" }),
    )
    .await
    .unwrap();
    let again = Node::start(&[TERMINALS, TRACKER], &h.config).await.unwrap();
    let seen = again.call("session_list", json!({})).await.unwrap();
    let lead = &seen["sessions"][0];
    assert_eq!(
        (&lead["name"], &lead["issue"]),
        (&json!("lead"), &json!(reference(7)))
    );
    assert_eq!(lead["dedicated"], true, "{lead}");
    // What finds it after the rename.
    assert_eq!(
        (&lead["id"], &lead["created"]),
        (&before["id"], &before["created"])
    );
    again.stop().await;

    // The issue it was started for leaves the mark; another takes it off,
    // and coming back does not bring it on again.
    let set = async |session: &str, issue: &str| {
        h.call(
            "session_edit",
            json!({ "session": session, "issue": issue }),
        )
        .await
    };
    assert_eq!(set("lead", "korpi-7").await.unwrap()["dedicated"], true);
    assert!(set("lead", "korpi-700").await.is_err());
    assert_eq!(listed(&h, "lead").await["dedicated"], true);
    for n in [8, 7] {
        let changed = set("lead", &format!("korpi-{n}")).await.unwrap();
        assert_eq!(changed["issue"], reference(n), "{changed}");
        assert_eq!(changed["dedicated"], false, "{changed}");
    }
    // What tmux holds decides, not what the list last read: an issue changed
    // behind the node's back is another issue.
    let id = started["session"].as_str().unwrap();
    let mark = format!("{id} {}", reference(7));
    h.tmux
        .run(&["set-option", "-t", "lead", "@ahjo-dedicated", &mark]);
    assert_eq!(set("lead", "korpi-7").await.unwrap()["dedicated"], true);
    h.tmux
        .run(&["set-option", "-t", "lead", "@ahjo-issue", &reference(8)]);
    let back = set("lead", "korpi-7").await.unwrap();
    assert_eq!(back["dedicated"], false, "{back}");
    // Nor does a value set for the whole server bring the mark back.
    h.tmux.run(&["set-option", "-g", "@ahjo-dedicated", &mark]);
    for n in [8, 7] {
        let changed = set("lead", &format!("korpi-{n}")).await.unwrap();
        assert_eq!(changed["dedicated"], false, "{changed}");
    }
    h.tmux.run(&["set-option", "-gu", "@ahjo-dedicated"]);
    // A taken name is refused with the issue left as it was.
    h.tmux
        .run(&["new-session", "-d", "-s", "taken", "-x", "100", "-y", "30"]);
    h.call(
        "session_edit",
        json!({ "session": "lead", "name": "taken", "issue": "korpi-8" }),
    )
    .await
    .unwrap_err();
    assert_eq!(listed(&h, "lead").await["issue"], reference(7));
    let none = set("lead", "").await.unwrap();
    assert!(none.get("issue").is_none(), "{none}");
    let bare = listed(&h, "lead").await;
    assert!(
        bare.get("issue").is_none() && bare.get("dedicated").is_none(),
        "{bare}"
    );

    // A shell takes no brief, so its session is only marked. A copy is
    // another session, started for nothing.
    let shell = h
        .call(
            "session_launch",
            json!({ "folder": "korpi", "issue": "korpi-9", "harness": "shell", "name": "bench" }),
        )
        .await
        .unwrap();
    assert!(
        shell.get("brief_sent").is_none_or(Value::is_null),
        "{shell}"
    );
    let bench = listed(&h, "bench").await;
    assert_eq!(
        (&bench["issue"], &bench["dedicated"]),
        (&json!(reference(9)), &json!(true))
    );
    // A value set for the whole server dedicates no session.
    let mark = h.tmux.display("bench", "#{@ahjo-dedicated}");
    h.tmux
        .run(&["set-option", "-g", "@ahjo-issue", &reference(9)]);
    h.tmux.run(&["set-option", "-g", "@ahjo-dedicated", &mark]);
    h.tmux
        .run(&["new-session", "-d", "-s", "other", "-x", "100", "-y", "30"]);
    let deadline = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(20));
    let other = loop {
        let found = listed(&h, "other").await;
        if found.get("issue").is_some() {
            break found;
        }
        assert!(Instant::now() < deadline, "other is never listed: {found}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert!(other.get("dedicated").is_none(), "{other}");
}
