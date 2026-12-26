//! `issue end-work` over a real tmux on a scratch socket: the sessions
//! started for an issue end, and every reason to keep one keeps it. Linux
//! and macOS only; skips without tmux unless `AHJO_REQUIRE_TMUX=1`.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use ahjo_core::Error;
use ahjo_node_kit::{Area, Built, Command, Effect, Listing, Setup};
use ahjo_relays_contract::run_commands::{RunList, RunShow, RunShown, RunsListed};
use ahjo_testkit::node::Node;
use ahjo_testkit::tmux::{Server, write_script};
use serde_json::{Value, json};

static BD: OnceLock<String> = OnceLock::new();

/// The session a running relay has a seat in, by id; none while the runs
/// cannot be read.
static SEAT: Mutex<Option<String>> = Mutex::new(None);

/// Whether the node has another run, which could not be read.
static TORN: AtomicBool = AtomicBool::new(false);

fn issue(setup: &Setup) -> anyhow::Result<Built> {
    ahjo_issue::build_with(
        setup,
        ahjo_issue::Bd::new(BD.get().unwrap()),
        ahjo_issue::Gh::new("/nonexistent/gh-must-not-run"),
    )
}

/// The real area, a second's quiet being idle.
fn terminals(setup: &Setup) -> anyhow::Result<Built> {
    let timings = ahjo_terminals::Timings {
        engine: ahjo_terminals::EngineTimings {
            active_for: Duration::from_secs(1),
        },
        ..Default::default()
    };
    ahjo_terminals::build_timed(setup, timings)
}

/// Relays as this command reaches it: one running run, with one seat.
struct Runs(String);

impl Area for Runs {
    fn commands(&self) -> Vec<Command> {
        let node = self.0.clone();
        let list = Command::for_request(Effect::Reads, move |_: RunList| {
            let node = node.clone();
            async move {
                if SEAT.lock().unwrap().is_none() {
                    return Err(Error::new("broken", "the runs are unreadable"));
                }
                let torn = json!({ "run_id": "run_torn", "why": "its last line is cut off" });
                let unread = TORN.load(SeqCst).then_some(torn);
                let unread: Vec<Value> = unread.into_iter().collect();
                Ok(serde_json::from_value::<RunsListed>(
                    json!({ "node": node, "unread": unread, "runs": [{
                    "run_id": "r1", "number": 3, "status": "running", "final": false,
                    "relay_slug": "review", "relay_id": "", "relay_rev": 1, "input_card_id": "",
                    "issue": "", "event_count": 0, "resume_allowed": false, "started_by": "",
                    "started_at": "", "updated_at": "", "input_excerpt": "", "outputs": [],
                    "sessions": []
                }] }),
                )
                .unwrap())
            }
        });
        let node = self.0.clone();
        let show = Command::for_request(Effect::Reads, move |_: RunShow| {
            let node = node.clone();
            async move {
                let seat = SEAT.lock().unwrap().clone();
                Ok(serde_json::from_value::<RunShown>(json!({
                    "why": "", "next": [], "outputs": [], "asks": [], "node": node,
                    "state": {
                        "run_id": "r1", "status": "running", "final": false,
                        "resume_allowed": false, "epoch": 0, "relay_slug": "review",
                        "relay_id": "", "relay_rev": 1, "input_card_id": "", "issue": "",
                        "cwd": "", "repository": "", "base": "", "context_paths": [],
                        "inputs": [], "event_count": 0, "started_by": "", "started_at": "",
                        "updated_at": ""
                    },
                    "seats": [{
                        "dispatch_id": "", "seat_id": "a", "node": node, "session": "seated",
                        "session_id": seat, "outcome": "", "available": true
                    }]
                }))
                .unwrap())
            }
        });
        vec![list, show]
    }
}

const AREAS: &[Listing] = &[
    Listing {
        build: &terminals,
        ..ahjo_terminals::LISTING
    },
    Listing {
        build: &issue,
        ..ahjo_issue::LISTING
    },
    ahjo_scheduled::LISTING,
    Listing {
        name: "relays",
        kinds: &[],
        commands: &["run_list", "run_show"],
        build: &|setup| Built::now(Runs(setup.node.id.to_string())),
    },
];

/// Writes without end, as an agent at work does.
const BUSY: &str = "#!/bin/bash\nwhile :; do echo working; sleep 0.1; done\n";

struct Work {
    node: Node,
    tmux: Server,
    folder: PathBuf,
}

impl Work {
    async fn call(&self, command: &str, args: Value) -> Value {
        let answer = self.node.call(command, args).await;
        answer.unwrap_or_else(|error| panic!("{command}: {}", error.message))
    }

    /// Starts a session for `issue`, in the one folder all share, and
    /// answers its id.
    async fn launch(&self, name: &str, issue: &str) -> String {
        let args = json!({
            "folder": self.folder, "name": name, "issue": issue, "harness": "shell",
        });
        let started = self.call("session_launch", args).await;
        started["session"].as_str().unwrap().to_owned()
    }

    /// The written-out reference of the store's issue `id`.
    fn reference(&self, id: &str) -> String {
        format!("bead:{}:{}#{id}", self.node.id(), self.folder.display())
    }

    /// Every session started for es-1's work, by name: what comes of it,
    /// and why it stays.
    async fn end(&self, check: bool) -> BTreeMap<String, String> {
        let args = json!({ "ref": "es-1", "check": check });
        let answer = self.call("issue_end_work", args).await;
        let sessions = answer["sessions"].as_array().unwrap().iter();
        sessions
            .map(|s| {
                let outcome = s["outcome"].as_str().unwrap();
                let why = s["why"].as_str().map(|why| format!(": {why}"));
                let name = s["name"].as_str().unwrap().to_owned();
                (name, format!("{outcome}{}", why.unwrap_or_default()))
            })
            .collect()
    }

    /// `end` with check, once it says `wanted`: a session just started
    /// counts as working for a second.
    async fn settles(&self, wanted: &[(&str, &str)]) {
        let wanted: BTreeMap<String, String> = wanted
            .iter()
            .map(|(name, outcome)| ((*name).to_owned(), (*outcome).to_owned()))
            .collect();
        let deadline = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(20));
        loop {
            let found = self.end(true).await;
            if found == wanted {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "never as wanted: {found:#?}, wanted {wanted:#?}"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    fn live(&self) -> Vec<String> {
        let listed = self.tmux.run(&["list-sessions", "-F", "#{session_name}"]);
        let mut names: Vec<String> = listed.lines().map(str::to_owned).collect();
        names.sort();
        names
    }

    fn runs(&self, session: &str, program: &str) {
        self.tmux
            .run(&["send-keys", "-t", &format!("={session}:"), program, "Enter"]);
    }
}

fn is_alive(pid: &str) -> bool {
    let kill = std::process::Command::new("kill")
        .args(["-0", pid])
        .stderr(std::process::Stdio::null())
        .status();
    kill.unwrap().success()
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_idle_sessions_started_for_the_work_end() {
    let Some(tmux) = Server::start_in("end-work") else {
        return;
    };
    // Keeps the server when every other session ends; never marked.
    tmux.new_session("keeper", 100, 30);
    let dir = tmux.dir().canonicalize().unwrap();
    let bd = dir.join("bd");
    write_script(&bd, include_str!("fixtures/work/fake-bd.sh"));
    BD.set(bd.display().to_string()).unwrap();
    let busy = dir.join("busy");
    write_script(&busy, BUSY);
    let folder = dir.join("store");
    ahjo_testkit::beads::store(&folder, "es");
    // A listed project whose folder was deleted: it stops nothing.
    let deleted = dir.join("deleted");
    // A list that is named and cannot be read hides every session.
    let private = dir.join("private.json");
    std::fs::write(&private, r#"{"roots": []}"#).unwrap();
    let launch = dir.join("launch.conf");
    std::fs::write(
        &launch,
        format!(
            "harness busy {}\nroot {}\nsize 100x30\n",
            busy.display(),
            dir.display()
        ),
    )
    .unwrap();
    let config = format!(
        "[terminals]\nsocket = {:?}\nlaunch = {:?}\nprivate_workspaces = {:?}\n\
         [issue]\nprojects = [\"beads {}\", \"beads {}\"]\n",
        tmux.socket_path(),
        launch,
        private,
        folder.display(),
        deleted.display()
    );
    let node = Node::start(AREAS, &config).await.unwrap();
    let work = Work { node, tmux, folder };

    // es-2 is under es-1; es-3 and es-4 are other work.
    for title in ["Root", "Child", "Other", "Assigned"] {
        let args = json!({
            "project": work.folder, "title": title, "description": "D", "type": "task",
        });
        work.call("issue_create", args).await;
    }
    work.call("issue_edit", json!({ "ref": "es-2", "parent": "es-1" }))
        .await;
    // A lead has the root itself, unfinished: that is this work.
    for (issue, who) in [("es-1", "root"), ("es-4", "assigned")] {
        let assignee = format!("{who} · claude-code · medium");
        work.call("issue_claim", json!({ "ref": issue, "assignee": assignee }))
            .await;
    }

    for name in [
        "root", "assigned", "prompted", "runs", "moved", "turns", "busy",
    ] {
        let issue = if name == "moved" { "es-3" } else { "es-1" };
        work.launch(name, issue).await;
    }
    work.launch("child", "es-2").await;
    work.launch("elsewhere", "es-3").await;
    let seated = work.launch("seated", "es-1").await;
    *SEAT.lock().unwrap() = Some(seated);
    // In the same folder, marked by nobody, and marked by hand alone.
    let folder = work.folder.display().to_string();
    for name in ["unmarked", "marked"] {
        work.tmux
            .run(&["new-session", "-d", "-s", name, "-c", &folder]);
    }
    for name in ["marked", "moved"] {
        let deadline = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(20));
        let edit = json!({ "session": name, "issue": "es-1" });
        while let Err(error) = work.node.call("session_edit", edit.clone()).await {
            assert!(Instant::now() < deadline, "{name}: {}", error.message);
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    let prompt = json!({
        "name": "nudge", "prompt": "true", "sessions": ["prompted"], "every": 600,
    });
    work.call("scheduled_create", prompt).await;
    work.runs("runs", "sleep 1000");
    work.runs("busy", &busy.display().to_string());
    // A session with several windows ends without tmux crashing (ahjo-w1e9).
    for name in ["root", "child"] {
        work.tmux
            .run(&["new-window", "-d", "-t", &format!("={name}:")]);
    }
    // A process left in each session that ends, which ends with it.
    let mut inside = Vec::new();
    for name in ["root", "child"] {
        let file = dir.join(format!("{name}.pid"));
        work.runs(name, &format!("sleep 1000 & echo $! > {}", file.display()));
        let pid = ahjo_testkit::tmux::eventually("the process inside", || {
            let pid = std::fs::read_to_string(&file).ok()?;
            let pid = pid.trim();
            (!pid.is_empty()).then(|| pid.to_owned())
        });
        inside.push(pid.await);
    }

    let stays = [
        ("assigned", "stays: it has es-4, which is not finished"),
        ("busy", "stays: its agent is working"),
        ("prompted", "stays: the scheduled prompt nudge sends to it"),
        ("runs", "stays: it runs sleep"),
        ("seated", "stays: the relay run review 3 has a seat in it"),
    ];
    let all = |ends: &[(&'static str, &'static str)]| [&stays[..], ends].concat();
    let would = "would_end";
    work.settles(&all(&[("root", would), ("child", would), ("turns", would)]))
        .await;
    let before = work.live();

    // What cannot be read ends nothing, whatever the rest says.
    let seat = SEAT.lock().unwrap().take();
    let args = json!({ "ref": "es-1" });
    let error = work.node.call("issue_end_work", args).await;
    let error = error.unwrap_err();
    assert_eq!(error.code, "not_read", "{}", error.message);
    assert!(error.message.contains("relay runs"), "{}", error.message);
    *SEAT.lock().unwrap() = seat;
    // So does one run among others that could not be read (ahjo-cr70).
    TORN.store(true, SeqCst);
    let args = json!({ "ref": "es-1" });
    let error = work.node.call("issue_end_work", args).await;
    TORN.store(false, SeqCst);
    let error = error.unwrap_err();
    assert_eq!(error.code, "not_read", "{}", error.message);
    let why = "the relay run run_torn could not be read: its last line is cut off";
    assert!(error.message.contains(why), "{}", error.message);
    // So do sessions that could not be listed now (ahjo-uruy).
    let socket = work.tmux.socket_path().to_owned();
    let mode = |mode| {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&socket, PermissionsExt::from_mode(mode)).unwrap();
    };
    mode(0o000);
    let args = json!({ "ref": work.reference("es-1") });
    let error = work.node.call("issue_end_work", args).await;
    mode(0o700);
    let error = error.unwrap_err();
    assert_eq!(error.code, "not_read", "{}", error.message);
    assert!(error.message.contains("the sessions"), "{}", error.message);
    // So does a listed store that is there and cannot be read; it is named.
    std::fs::create_dir_all(deleted.join(".beads")).unwrap();
    let args = json!({ "ref": work.reference("es-1") });
    let error = work.node.call("issue_end_work", args).await;
    let error = error.unwrap_err();
    assert_eq!(error.code, "not_read", "{}", error.message);
    let named = error.message.contains(&deleted.display().to_string());
    assert!(named, "{}", error.message);
    std::fs::remove_dir_all(&deleted).unwrap();
    assert_eq!(work.live(), before, "checking ends nothing");

    // One that starts work between the look and the click stays.
    work.runs("turns", "sleep 1000");
    let turned = ("turns", "stays: it runs sleep");
    work.settles(&all(&[("root", would), ("child", would), turned]))
        .await;
    // Told which to end, it ends no other, whatever else would.
    let args = json!({ "ref": "es-1", "only": [] });
    let none = work.call("issue_end_work", args).await;
    let root = none["sessions"].as_array().unwrap().iter();
    let root = root.into_iter().find(|s| s["name"] == "root").unwrap();
    assert_eq!(root["outcome"], "stays", "{none}");
    assert_eq!(root["why"], "it was not named", "{none}");
    assert_eq!(work.live(), before, "none was named");
    let ended = work.end(false).await;
    assert_eq!(ended["root"], "ended", "{ended:?}");
    assert_eq!(ended["child"], "ended", "{ended:?}");
    assert_eq!(ended["turns"], "stays: it runs sleep", "{ended:?}");
    assert_eq!(ended.len(), 8, "{ended:?}");
    let left: Vec<String> = before
        .into_iter()
        .filter(|name| name != "root" && name != "child")
        .collect();
    assert_eq!(work.live(), left);
    for pid in inside {
        let gone = ahjo_testkit::tmux::eventually("the process inside ends", || {
            (!is_alive(&pid)).then_some(())
        });
        gone.await;
    }

    // Again, it changes nothing.
    work.settles(&all(&[turned])).await;
    work.end(false).await;
    assert_eq!(work.live(), left);
    work.node.stop().await;
}
