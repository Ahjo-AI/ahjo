//! A relay seat on Freehand: the seat starts it, waits at its composer,
//! sends the brief, and ends the step when Freehand's journal shows a reply
//! with the done line and the session idle. The seat is staffed by a saved
//! agent, which its shell names.
use ahjo_relay_engine::{
    Coordinator, LocalSeats, RunSettings, SeatExecutor, Store, TranscriptRoots,
};
use ahjo_relay_model::{AttemptTokens, Effort, Harness, RunStart, SAVED_AGENT_SCHEMA, SavedAgent};
use ahjo_testkit::{
    node::Node,
    tmux::{Server, stubbed_path, write_script},
};
use std::{collections::BTreeMap, sync::Arc, time::Duration};

/// A fake Freehand: its composer between two rules, and once a brief
/// pointer is entered, a session folder whose journal holds a command and
/// then the reply with the run's output and done line.
fn fake_freehand(sessions: &std::path::Path) -> String {
    let dir = sessions.join("20261210-120000-fake01");
    format!(
        r#"#!/bin/bash
effort=$(printf '%s\n' "$@" | sed -n '/^--effort$/{{n;p;}}')
rule=──────────────────────────────────────────────────────────────────────
# The composer between its rules, the text in it wrapped as Freehand does.
composer() {{
  printf '\033[2J\033[H%s\n' "$rule"
  if [ -z "$1" ]; then
    printf '› Ask anything · / commands · @ files\n'
  else
    printf '› %s\n' "$1" | fold -w 70
  fi
  printf '%s\n  gpt-6-luna · %s\n' "$rule" "$effort"
}}
# For good, before anything can be typed: a read that changes the terminal
# for itself, or gives up after a time, can lose a letter that comes just then.
stty -icanon -echo
printf '%s' "$AHJO_SAVED_AGENT" > "{dir}.agent"
composer ""
line=""
shown=""
while :; do
  if read -t 0; then
    IFS= read -r -n1 c
    [ -z "$c" ] && break
    line="$line$c"
  else
    if [ "$line" != "$shown" ]; then
      composer "$line"
      shown=$line
    fi
    sleep 0.1
  fi
done
brief=$(printf '%s' "$line" | sed 's/^Read the file \(.*\) and execute it exactly.*$/\1/')
run=$(grep -o 'run-id=[A-Za-z0-9_-]*' "$brief" | head -n 1 | cut -d= -f2)
mkdir -p "{dir}/log" "{dir}/.state"
printf '{{"id":"20261210-120000-fake01","cwd":"%s","interactive":true}}\n' "$PWD" > "{dir}/session.json"
printf '{{"provider":"openai-responses","model":"gpt-6-luna","reasoning_effort":"%s"}}\n' "$effort" > "{dir}/config.json"
printf '{{"status":"running"}}\n' > "{dir}/.state/meta.json"
{{
printf '{{"ts":1,"turn":0,"kind":"user","text":"<context>\\nwho\\n</context>\\n\\n%s"}}\n' "$line"
printf '{{"ts":2,"turn":1,"kind":"model_call","model":"gpt-6-luna","request_model":"gpt-6-luna","input_tokens":1300,"cached_tokens":0,"cache_write_tokens":0,"output_tokens":40}}\n'
printf '{{"ts":2,"turn":1,"kind":"tool_call","tool":"bash","args":"{{}}"}}\n'
printf '{{"ts":3,"turn":1,"kind":"tool_result","tool":"bash","exit_code":0}}\n'
printf '{{"ts":4,"turn":2,"kind":"model_call","model":"gpt-6-luna","request_model":"gpt-6-luna","input_tokens":1450,"cached_tokens":1152,"cache_write_tokens":0,"output_tokens":60}}\n'
printf '{{"ts":4,"turn":2,"kind":"assistant","text":"```ahjo-outputs\\n{{\\"port_out\\":{{\\"text\\":\\"done\\"}}}}\\n```\\n<<<AHJO-DONE run-id=%s status=ok artifact=port_out>>>"}}\n' "$run"
}} >> "{dir}/log/journal.jsonl"
sleep 1
printf '{{"status":"idle"}}\n' > "{dir}/.state/meta.json"
composer ""
exec sleep 600
"#,
        dir = dir.display(),
    )
}

const RELAY: &str = r#"schema = 7
id = "msn_free"
slug = "free"
title = "Free"
rev = 1

[[input_card]]
id = "inp_free"
title = "Free"
goal = "Say done"

[[step]]
id = "fmn_work"
formation = "solo"
title = "Work"
[step.brief]
goal = "Say done."
[[step.input]]
id = "port_in"
label = "Input"
[[step.output]]
id = "port_out"
label = "Result"
[[step.seat]]
id = "seat_work"
label = "Worker"
agent = "writer"
harness = "freehand"
model = "default"
effort = "high"

[[end]]
id = "end_done"
title = "Done"
outcome = "done"

[[wire]]
id = "edge_start"
from = "inp_free:out"
to = "fmn_work:port_in"

[[wire]]
id = "edge_done"
from = "fmn_work:port_out"
to = "end_done:in"
"#;

#[tokio::test(flavor = "multi_thread")]
async fn a_freehand_seat_runs_a_step_to_its_done_line() {
    let Some(server) = Server::start() else {
        return;
    };
    let sessions = server.dir().join("freehand-sessions");
    let fakes = server.dir().join("fakes");
    std::fs::create_dir(&fakes).unwrap();
    std::fs::create_dir(&sessions).unwrap();
    write_script(&fakes.join("freehand"), fake_freehand(&sessions));
    // A session takes the PATH of the node that starts it, which is this
    // process: the fake must come first or the real harness would run.
    // SAFETY: this file's only test, before anything reads the environment.
    unsafe { std::env::set_var("PATH", stubbed_path(&fakes)) };

    let config = format!("[terminals]\nsocket = {:?}\n", server.socket_path());
    let node = Node::start(&[ahjo_terminals::LISTING], &config)
        .await
        .unwrap();
    let roots = TranscriptRoots {
        freehand: sessions.clone(),
        ..TranscriptRoots::default()
    };
    let seats = LocalSeats::new(
        node.sessions(),
        server.dir().join("seats"),
        "local".into(),
        roots,
    );
    let root = server.dir().join("relays-root");
    std::fs::create_dir_all(root.join("relays")).unwrap();
    std::fs::write(root.join("relays/free.relay.toml"), RELAY).unwrap();
    Store::new(&root)
        .saved_agents()
        .create(SavedAgent {
            schema: SAVED_AGENT_SCHEMA,
            id: "writer".into(),
            name: "Writer".into(),
            instructions: "Write.".into(),
            harness: Harness::OpenAiCodex,
            model: "gpt-6".into(),
            effort: Effort::Medium,
            ..SavedAgent::default()
        })
        .unwrap();
    let coordinator = Coordinator::open(
        &root,
        RunSettings::default(),
        Box::new(SeatExecutor::new(
            Arc::new(seats),
            tokio::runtime::Handle::current(),
        )),
    )
    .unwrap();
    let workspace = server.dir().join("work");
    std::fs::create_dir(&workspace).unwrap();
    // Its server stalls for longer than it is given elsewhere: the step waits.
    server.new_session("other", 80, 24);
    let hangs = server.hang();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(6));
        drop(hangs);
    });
    let run = coordinator
        .start_relay(RunStart {
            relay: "free".into(),
            input_card_id: "inp_free".into(),
            expected_rev: 1,
            cwd: workspace.to_string_lossy().into(),
            inputs: BTreeMap::from([("brief".into(), "go".into())]),
            ..Default::default()
        })
        .unwrap();
    let projection = tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let projection = coordinator.run(&run).unwrap();
            if projection.r#final || projection.status == "blocked" {
                break projection;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        let screens: Vec<String> = server
            .run(&["list-sessions", "-F", "#{session_name}"])
            .lines()
            .map(|s| server.run(&["capture-pane", "-p", "-t", s]))
            .collect();
        panic!("the run did not end:\n{}", screens.join("\n"))
    });
    assert_eq!(projection.status, "succeeded", "{projection:?}");

    let agent = std::fs::read_to_string(sessions.join("20261210-120000-fake01.agent"));
    assert_eq!(agent.unwrap(), "writer", "the agent the seat's shell names");

    let attempts = coordinator.attempts(&run, None).unwrap();
    let [seat] = attempts.steps[0].attempts[0].seats.as_slice() else {
        panic!("one seat: {attempts:?}");
    };
    assert_eq!(
        (
            seat.harness.as_str(),
            seat.model.as_str(),
            seat.effort.as_str(),
            seat.conversation.as_str(),
        ),
        ("freehand", "gpt-6-luna", "high", "20261210-120000-fake01")
    );
    assert_eq!(
        seat.tokens,
        Some(AttemptTokens {
            input: 1300 + 1450 - 1152,
            cache_write: 0,
            cache_read: 1152,
            output: 100,
        })
    );
    node.stop().await;
}
