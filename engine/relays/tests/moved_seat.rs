//! A seat whose agent changed folder while it worked is still followed on its
//! later turns, with the real seat executor and a real tmux session. Claude
//! writes the folder its shell stands in on every transcript row, so the
//! output correction after a rejected output block was recorded in another
//! folder than the seat's; Ahjo then never saw the turn, and the run blocked
//! as `seat_stuck` after the agent had answered (ahjo-8045).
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

/// A fake Claude that takes two briefs in one conversation. Its first answer
/// names a folder as a text ref, which the output contract rejects, and it
/// has changed folder by then; its second answer is valid.
fn fake_claude(transcripts: &Path) -> String {
    let file = transcripts.join("project/fake-session.jsonl");
    format!(
        r#"#!/bin/sh
turn() {{
  printf '❯ '
  IFS= read -r line
  brief=$(printf '%s' "$line" | sed 's/^Read the file \(.*\) and execute it exactly.*$/\1/')
  run=$(grep -o 'run-id=[A-Za-z0-9_-]*' "$brief" | head -n 1 | cut -d= -f2)
  now=$(date -u +%Y-%m-%dT%H:%M:%SZ)
  printf '{{"type":"user","origin":{{"kind":"human"}},"promptSource":"typed","timestamp":"%s","cwd":"%s","sessionId":"fake-conversation","message":{{"role":"user","content":"%s"}}}}\n' "$now" "$PWD" "$line" >> "{file}"
  cd "$1"
  printf '{{"type":"assistant","timestamp":"%s","cwd":"%s","sessionId":"fake-conversation","message":{{"id":"msg_%s","role":"assistant","model":"claude-fable-9","stop_reason":"end_turn","content":[{{"type":"text","text":"```ahjo-outputs\\n{{\\"port_out\\":{{\\"text\\":\\"built\\"%s}}}}\\n```\\n<<<AHJO-DONE run-id=%s status=ok artifact=port_out>>>"}}]}}}}\n' "$now" "$PWD" "$2" "$3" "$run" >> "{file}"
  printf '\n'
}}
mkdir -p "{dir}" "$PWD/place"
turn "$PWD/place" 1 ",\\\"ref\\\":\\\"$PWD/place\\\""
turn "$PWD" 2 ""
printf '❯ '
exec sleep 600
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

fn kinds(c: &Coordinator, id: &str, kind: &str) -> usize {
    c.run(id)
        .unwrap()
        .events
        .iter()
        .filter(|e| e.kind == kind)
        .count()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_correction_is_followed_after_the_agent_changed_folder() {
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
    let executor = Box::new(SeatExecutor::new(
        Arc::new(seats),
        tokio::runtime::Handle::current(),
    ));
    let c = Coordinator::open(&root, RunSettings::default(), executor).unwrap();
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

    // Without the fix the correction is never seen and the run sits until
    // the seat is given up as stuck, minutes later.
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let run = c.run(&id).unwrap();
        if run.r#final || run.status == "blocked" {
            break;
        }
        if Instant::now() > deadline {
            let screens: Vec<String> = server
                .run(&["list-sessions", "-F", "#{session_name}"])
                .lines()
                .map(|s| server.run(&["capture-pane", "-p", "-t", s]))
                .collect();
            panic!(
                "the run did not end: {:?}\n{}",
                run.events,
                screens.join("\n")
            );
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let run = c.run(&id).unwrap();
    assert_eq!(run.status, "succeeded", "{:?}", run.events);
    assert_eq!(
        kinds(&c, &id, "seat_dispatch"),
        2,
        "the brief, then one correction of its output"
    );
    assert_eq!(kinds(&c, &id, "seat_created"), 1, "a second seat was made");
    // The run's events say the second dispatch is a correction, and why
    // the first answer was rejected (ahjo-bch6).
    let dispatches: Vec<_> = (run.events.iter())
        .filter(|e| e.kind == "seat_dispatch")
        .map(|e| (e.phase.as_str(), e.detail.as_str()))
        .collect();
    assert_eq!(dispatches[0], ("initial", ""), "{dispatches:?}");
    assert_eq!(dispatches[1].0, "output-correction", "{dispatches:?}");
    assert!(
        dispatches[1].1.starts_with("invalid_output_ref"),
        "{dispatches:?}"
    );
    node.stop().await;
}
