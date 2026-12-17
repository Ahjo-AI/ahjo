//! An upgrade in the middle of a seat's turn, with the real seat executor
//! and a real tmux session: the node stops, the agent goes on working in its
//! session, and the next node takes the run up again by itself, in the same
//! session, without sending the work again (ahjo-y33).
use ahjo_relay_engine::{Coordinator, LocalSeats, RunSettings, SeatExecutor, TranscriptRoots};
use ahjo_relay_model::RunStart;
use ahjo_testkit::{
    node::Node,
    tmux::{Server, stubbed_path, write_script},
};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

/// A fake Claude whose turn runs a tool until `release` exists, then ends
/// with the run's output and done line.
fn fake_claude(transcripts: &Path, release: &Path) -> String {
    let file = transcripts.join("project/fake-session.jsonl");
    format!(
        r#"#!/bin/sh
printf '❯ '
IFS= read -r line
brief=$(printf '%s' "$line" | sed 's/^Read the file \(.*\) and execute it exactly.*$/\1/')
run=$(grep -o 'run-id=[A-Za-z0-9_-]*' "$brief" | head -n 1 | cut -d= -f2)
now=$(date -u +%Y-%m-%dT%H:%M:%SZ)
mkdir -p "{dir}"
printf '{{"type":"user","origin":{{"kind":"human"}},"promptSource":"typed","timestamp":"%s","cwd":"%s","sessionId":"fake-conversation","message":{{"role":"user","content":"%s"}}}}\n' "$now" "$PWD" "$line" >> "{file}"
printf '{{"type":"assistant","timestamp":"%s","cwd":"%s","sessionId":"fake-conversation","message":{{"id":"msg_1","role":"assistant","model":"claude-fable-9","stop_reason":"tool_use","content":[{{"type":"tool_use","id":"tool_1","name":"Bash","input":{{"command":"build"}}}}]}}}}\n' "$now" "$PWD" >> "{file}"
printf '\n❯ '
while [ ! -e "{release}" ]; do sleep 0.2; done
now=$(date -u +%Y-%m-%dT%H:%M:%SZ)
printf '{{"type":"user","timestamp":"%s","cwd":"%s","sessionId":"fake-conversation","message":{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"tool_1","content":"built"}}]}}}}\n' "$now" "$PWD" >> "{file}"
printf '{{"type":"assistant","timestamp":"%s","cwd":"%s","sessionId":"fake-conversation","message":{{"id":"msg_2","role":"assistant","model":"claude-fable-9","stop_reason":"end_turn","content":[{{"type":"text","text":"```ahjo-outputs\\n{{\\"port_out\\":{{\\"text\\":\\"built\\"}}}}\\n```\\n<<<AHJO-DONE run-id=%s status=ok artifact=port_out>>>"}}]}}}}\n' "$now" "$PWD" "$run" >> "{file}"
printf '\n❯ '
exec sleep 600
"#,
        dir = file.parent().unwrap().display(),
        file = file.display(),
        release = release.display(),
    )
}

const RELAY: &str = r#"schema = 7
id = "msn_build"
slug = "build"
title = "Build"
rev = 1

[[input_card]]
id = "inp_build"
title = "Build"
goal = "Build it"

[[step]]
id = "fmn_work"
formation = "solo"
title = "Work"
[step.brief]
goal = "Build it."
[[step.input]]
id = "port_in"
label = "Input"
[[step.output]]
id = "port_out"
label = "Result"
[[step.seat]]
id = "seat_work"
label = "Worker"
agent = "builder"
harness = "claude-code"
model = "default"
effort = "high"

[[end]]
id = "end_done"
title = "Done"
outcome = "done"

[[wire]]
id = "edge_start"
from = "inp_build:out"
to = "fmn_work:port_in"

[[wire]]
id = "edge_done"
from = "fmn_work:port_out"
to = "end_done:in"
"#;

fn coordinator(node: &Node, server: &Server, root: &Path) -> Coordinator {
    let executor = || {
        let seats = LocalSeats::new(
            node.sessions(),
            server.dir().join("seats"),
            "local".into(),
            TranscriptRoots {
                claude: server.dir().join("claude-projects"),
                codex: server.dir().join("codex-sessions"),
                pi: server.dir().join("pi-sessions"),
                grok: server.dir().join("grok-sessions"),
                grok_host: server.dir().join("grok-host-sessions"),
                antigravity: server.dir().join("antigravity"),
                freehand: server.dir().join("freehand-sessions"),
            },
        );
        Box::new(SeatExecutor::new(
            Arc::new(seats),
            tokio::runtime::Handle::current(),
        ))
    };
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match Coordinator::open(root, RunSettings::default(), executor()) {
            Ok(c) => return c,
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => panic!("open: {e}"),
        }
    }
}

fn kinds(c: &Coordinator, id: &str, kind: &str) -> usize {
    c.run(id)
        .unwrap()
        .events
        .iter()
        .filter(|e| e.kind == kind)
        .count()
}

async fn until(what: &str, server: &Server, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done() {
        if Instant::now() > deadline {
            let screens: Vec<String> = server
                .run(&["list-sessions", "-F", "#{session_name}"])
                .lines()
                .map(|s| server.run(&["capture-pane", "-p", "-t", s]))
                .collect();
            let ledgers = std::process::Command::new("sh")
                .args(["-c", "cat \"$1\"/relays-root/runs/*.ndjson; find \"$1\"/seats -name '*.json*' -exec sh -c 'echo == $0; cat $0' {} \\;", "sh"])
                .arg(server.dir())
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
            panic!(
                "waited for {what}:\n{}\n{}",
                screens.join("\n"),
                ledgers.unwrap_or_default()
            );
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upgrade_mid_turn_reattaches_to_the_same_session_without_sending_again() {
    let Some(server) = Server::start() else {
        return;
    };
    let release = server.dir().join("release");
    let fakes = server.dir().join("fakes");
    std::fs::create_dir(&fakes).unwrap();
    write_script(
        &fakes.join("claude"),
        fake_claude(&server.dir().join("claude-projects"), &release),
    );
    // A session takes the PATH of the node that starts it, which is this
    // process: the fake must come first or the real harness would run.
    // SAFETY: this file's only test, before anything reads the environment.
    unsafe { std::env::set_var("PATH", stubbed_path(&fakes)) };

    let config = format!("[terminals]\nsocket = {:?}\n", server.socket_path());
    let node = Node::start(&[ahjo_terminals::LISTING], &config)
        .await
        .unwrap();
    let root = server.dir().join("relays-root");
    std::fs::create_dir_all(root.join("relays")).unwrap();
    std::fs::write(root.join("relays/build.relay.toml"), RELAY).unwrap();
    let workspace = server.dir().join("work");
    std::fs::create_dir(&workspace).unwrap();

    let c = coordinator(&node, &server, &root);
    let id = c
        .start_relay(RunStart {
            relay: "build".into(),
            input_card_id: "inp_build".into(),
            expected_rev: 1,
            cwd: workspace.to_string_lossy().into(),
            inputs: BTreeMap::from([("brief".into(), "go".into())]),
            ..Default::default()
        })
        .unwrap();
    let transcript = server
        .dir()
        .join("claude-projects/project/fake-session.jsonl");
    until("the agent to be working", &server, || {
        kinds(&c, &id, "seat_dispatch") == 1
            && std::fs::read_to_string(&transcript).is_ok_and(|t| t.contains("msg_1"))
    })
    .await;
    let sessions = server.run(&["list-sessions", "-F", "#{session_id}"]);

    // The node stops, as an upgrade stops it, while the agent works.
    let stopping = c.clone();
    tokio::task::spawn_blocking(move || {
        stopping
            .shutdown(Instant::now() + Duration::from_secs(10))
            .unwrap()
    })
    .await
    .unwrap();
    let run = c.run(&id).unwrap();
    assert_eq!(
        (run.status.as_str(), run.block_code.as_str()),
        ("blocked", "coordinator_shutdown")
    );
    drop(c);
    // The node itself restarts on its config folder, which an upgrade
    // keeps; a test node removes its folder when it stops, so keep a copy.
    let node_dir = node.dir().to_path_buf();
    let kept = server.dir().join("node-folder");
    let copy = |from: &Path, to: &Path| {
        assert!(
            std::process::Command::new("cp")
                .arg("-a")
                .arg(from)
                .arg(to)
                .status()
                .unwrap()
                .success()
        );
    };
    copy(&node_dir, &kept);
    node.stop().await;
    assert_eq!(
        server.run(&["list-sessions", "-F", "#{session_id}"]),
        sessions,
        "the seat's session lives on"
    );

    // The upgraded node starts in the same config folder and takes the run
    // up by itself.
    copy(&kept, &node_dir);
    let node = Node::start_in(node_dir, &[ahjo_terminals::LISTING], &config)
        .await
        .unwrap();

    let c = coordinator(&node, &server, &root);
    let ledger =
        ahjo_relay_engine::Ledger::new(root.join("runs").join(format!("{id}.ndjson")), &id);
    assert!(
        ledger
            .read()
            .unwrap()
            .iter()
            .any(|e| e.kind == "run_resumed" && e.actor == "ahjo:restart"),
        "the restart resumed the run"
    );
    std::fs::write(&release, "").unwrap();
    until("the run to end", &server, || {
        let run = c.run(&id).unwrap();
        run.r#final || run.status == "blocked"
    })
    .await;
    let run = c.run(&id).unwrap();
    assert_eq!(run.status, "succeeded", "{:?}", run.events);
    assert_eq!(
        kinds(&c, &id, "seat_dispatch"),
        1,
        "the work was sent again"
    );
    assert_eq!(kinds(&c, &id, "seat_created"), 1, "a second seat was made");
    node.stop().await;
}
