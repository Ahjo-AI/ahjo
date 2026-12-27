//! A seat whose quota is spent, with the real seat executor and a real tmux
//! session: the run keeps the session, waits also while the node starts
//! again, and has the same agent go on in it (ahjo-88tt.19).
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

/// A fake Claude that answers its first two turns with a spent quota that is
/// back a few seconds later, in the row Claude Code writes, and the third
/// with the run's output and done line.
fn fake_claude(transcripts: &Path) -> String {
    let file = transcripts.join("project/fake-session.jsonl");
    format!(
        r#"#!/bin/sh
mkdir -p "{dir}"
turn=0
printf '❯ '
while IFS= read -r line; do
  [ -n "$line" ] || continue
  turn=$((turn + 1))
  brief=$(printf '%s' "$line" | sed 's/^Read the file \(.*\) and execute it exactly.*$/\1/')
  run=$(grep -o 'run-id=[A-Za-z0-9_-]*' "$brief" | head -n 1 | cut -d= -f2)
  now=$(date -u +%Y-%m-%dT%H:%M:%SZ)
  printf '{{"type":"user","origin":{{"kind":"human"}},"promptSource":"typed","timestamp":"%s","cwd":"%s","sessionId":"fake-conversation","message":{{"role":"user","content":"%s"}}}}\n' "$now" "$PWD" "$line" >> "{file}"
  if [ "$turn" -le 2 ]; then
    back=$(($(date +%s) + 3))
    printf '{{"type":"assistant","timestamp":"%s","cwd":"%s","sessionId":"fake-conversation","isApiErrorMessage":true,"apiError":"usage_limit_reached","error":"rate_limit","quotaLimits":{{"status":"rejected","resetsAt":%s,"rateLimitType":"five_hour"}},"message":{{"id":"msg_%s","role":"assistant","model":"<synthetic>","stop_reason":"stop_sequence","content":[{{"type":"text","text":"Your limit is reached"}}]}}}}\n' "$now" "$PWD" "$back" "$turn" >> "{file}"
  else
    printf '{{"type":"assistant","timestamp":"%s","cwd":"%s","sessionId":"fake-conversation","message":{{"id":"msg_%s","role":"assistant","model":"claude-fable-9","stop_reason":"end_turn","content":[{{"type":"text","text":"```ahjo-outputs\\n{{\\"port_out\\":{{\\"text\\":\\"built\\"}}}}\\n```\\n<<<AHJO-DONE run-id=%s status=ok artifact=port_out>>>"}}]}}}}\n' "$now" "$PWD" "$turn" "$run" >> "{file}"
  fi
  printf '\n❯ '
done
"#,
        dir = file.parent().unwrap().display(),
        file = file.display(),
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
async fn the_same_agent_goes_on_in_its_session_when_its_quota_is_back() {
    let Some(server) = Server::start() else {
        return;
    };
    let fakes = server.dir().join("fakes");
    std::fs::create_dir(&fakes).unwrap();
    write_script(
        &fakes.join("claude"),
        fake_claude(&server.dir().join("claude-projects")),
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
    until("the quota to be spent", &server, || {
        kinds(&c, &id, "run_blocked") == 1
    })
    .await;
    let run = c.run(&id).unwrap();
    assert_eq!(run.block_code, "seat_quota_spent", "{run:?}");
    assert!(!run.resume_at.is_empty());
    let sessions = server.run(&["list-sessions", "-F", "#{session_id}"]);

    // The node starts again while the run waits.
    let stopping = c.clone();
    tokio::task::spawn_blocking(move || {
        stopping
            .shutdown(Instant::now() + Duration::from_secs(10))
            .unwrap()
    })
    .await
    .unwrap();
    drop(c);
    let c = coordinator(&node, &server, &root);

    until("the quota to be spent again", &server, || {
        kinds(&c, &id, "run_blocked") == 2
    })
    .await;
    assert_eq!(c.run(&id).unwrap().block_code, "seat_quota_spent");
    assert_eq!(
        server.run(&["list-sessions", "-F", "#{session_id}"]),
        sessions,
        "the seat's session lives on"
    );
    until("the run to end", &server, || c.run(&id).unwrap().r#final).await;
    let run = c.run(&id).unwrap();
    assert_eq!(run.status, "succeeded", "{run:?}");
    let ledger = root.join("runs").join(format!("{id}.ndjson"));
    let events = ahjo_relay_engine::Ledger::new(ledger, &id).read().unwrap();
    let resumes: Vec<_> = (events.iter())
        .filter(|e| e.kind == "run_resumed")
        .map(|e| e.actor.as_str())
        .collect();
    assert_eq!(resumes, ["ahjo:quota", "ahjo:quota"]);
    // One attempt, whose agent had its brief and was asked twice to go on.
    assert!(events.iter().all(|e| e.attempt <= 1));
    assert_eq!(kinds(&c, &id, "seat_dispatch"), 3);
    let stopping = c.clone();
    tokio::task::spawn_blocking(move || {
        stopping
            .shutdown(Instant::now() + Duration::from_secs(10))
            .unwrap()
    })
    .await
    .unwrap();
}
