//! A two-step relay authored and driven through the same CLI as a user.
#![cfg(unix)]
use ahjo_node_kit::{Built, Listing, Setup};
use ahjo_relay_engine::{ExecutionSink, Executor, LabExecutor, StepExecution, StepResult};
use ahjo_term::Sessions;
use ahjo_testkit::{
    node::Node,
    sessions::{self, FakeSessions},
};
use serde_json::{Value, json};
use std::sync::{Arc, OnceLock};

// The executor delivers each step to the testkit's fake Sessions, then uses
// the deterministic lab answer. It runs no real terminal or model.
#[derive(Default)]
struct Lab {
    log: OnceLock<Arc<ahjo_node_kit::events::Log>>,
    sessions: OnceLock<Arc<FakeSessions>>,
}
struct FakeSeatLab {
    runtime: tokio::runtime::Handle,
    lab: Arc<Lab>,
}
impl Executor for FakeSeatLab {
    fn execute_step(
        &self,
        execution: StepExecution,
        sink: ExecutionSink,
    ) -> Result<StepResult, ahjo_core::Error> {
        if execution.step.title == "Break" {
            return Err(ahjo_core::Error::new("test_failure", "test block"));
        }
        let sessions = (self.lab.sessions.get().cloned())
            .ok_or_else(|| ahjo_core::Error::new("test", "fake Sessions unavailable"))?;
        let id = sessions.add(&format!("seat-{}", execution.step.id));
        self.runtime
            .block_on(async {
                let pane = sessions.active_pane(&id).await?;
                sessions
                    .deliver(pane, execution.input_text.clone(), true)
                    .await?;
                Ok::<_, anyhow::Error>(())
            })
            .map_err(|e| ahjo_core::Error::new("test", e.to_string()))?;
        let judge = execution.step.title == "Judge";
        let mut result = LabExecutor.execute_step(execution, sink)?;
        if judge {
            let verdict =
                "```ahjo-verdict\n{\"verdict\":\"pass\",\"reason\":\"ready\",\"evidence\":[]}\n```";
            result.text = verdict.into();
            for output in result.outputs.values_mut() {
                output["text"] = verdict.into();
            }
        }
        Ok(result)
    }
}
fn relays(lab: &Arc<Lab>) -> Listing {
    let lab = lab.clone();
    Listing {
        build: Box::leak(Box::new(move |setup: &Setup| -> anyhow::Result<Built> {
            assert!(lab.log.set(setup.events.clone()).is_ok());
            ahjo_relays::build_with_executor(
                setup,
                Some(Box::new(FakeSeatLab {
                    runtime: tokio::runtime::Handle::current(),
                    lab: lab.clone(),
                })),
            )
        })),
        ..ahjo_relays::LISTING
    }
}
async fn cli(node: &Node, noun: &str, args: &[&str]) -> Value {
    let mut args: Vec<String> = args.iter().map(|s| (*s).into()).collect();
    args.extend(["--node".into(), format!("{}/", node.url()), "--json".into()]);
    let mut output = Vec::new();
    let exit = ahjo_node_kit::cli::run(noun, &args, &mut output)
        .await
        .unwrap();
    assert_eq!(exit, 0, "{noun} {args:?}");
    serde_json::from_slice(&output).unwrap()
}
async fn edit(node: &Node, change: Value) -> Value {
    let shown = cli(node, "relay", &["show", "relay", "--full", "--json"]).await;
    let rev = shown["relay"]["rev"].to_string();
    cli(
        node,
        "relay",
        &[
            "edit",
            "relay",
            "--rev",
            &rev,
            "--changes",
            &change.to_string(),
        ],
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn cli_authors_two_steps_answers_gate_and_finishes_with_fake_sessions() {
    let scratch = ahjo_testkit::fresh_dir("relay-notify-cli");
    let output = scratch.join("sent.jsonl");
    let command = scratch.join("notify");
    ahjo_testkit::tmux::write_script(
        &command,
        format!(
            "#!/bin/sh\ncat >> '{}'\nprintf '\\n' >> '{}'\n",
            output.display(),
            output.display()
        ),
    );
    let config = format!("[relays]\nnotify_command = '{}'\n", command.display());
    let lab = Arc::new(Lab::default());
    let node = Node::start(
        &[sessions::LISTING, ahjo_issue::LISTING, relays(&lab)],
        &config,
    )
    .await
    .unwrap();
    let fake = node.fake_sessions();
    assert!(lab.sessions.set(fake.clone()).is_ok());
    cli(&node, "relay", &["create", "relay", "--title", "Relay"]).await;
    let started = edit(
        &node,
        json!({"create_input_card": {"title":"Start","goal":"Relay the brief"}}),
    )
    .await;
    let card = started["input_card"]["id"].as_str().unwrap();
    let mut steps = Vec::new();
    for title in ["Draft", "Polish", "Judge"] {
        let result = edit(
            &node,
            json!({"create_step":{"formation":"solo","title":title}}),
        )
        .await;
        let step = &result["step"];
        let id = step["id"].as_str().unwrap().to_owned();
        let seat = step["seat"][0]["id"].as_str().unwrap();
        edit(
            &node,
            json!({"staff_seat":{
                "step_id":id, "seat_id":seat, "harness":"openai-codex", "effort":"medium"
            }}),
        )
        .await;
        edit(&node, json!({"set_brief":{"step_id":id,"goal":title}})).await;
        steps.push((
            format!("{id}:{}", step["input"][0]["id"].as_str().unwrap()),
            format!("{id}:{}", step["output"][0]["id"].as_str().unwrap()),
            id,
        ));
    }
    let judge_gate = edit(
        &node,
        json!({"create_gate":{"title":"Judge review","kinds":["judge"]}}),
    )
    .await["gate"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    edit(
        &node,
        json!({"set_gate_judge":{"gate_id":judge_gate,"chain":[steps[2].2]}}),
    )
    .await;
    let made = edit(
        &node,
        json!({"create_gate":{"title":"Review","criterion":"Is this ready?"}}),
    )
    .await;
    // A gate made without kinds is a judge, and nobody can put the user on
    // one: the command says what to do instead.
    assert_eq!(made["gate"]["kinds"], json!(["judge"]));
    let gate = made["gate"]["id"].as_str().unwrap().to_owned();
    let shown = cli(&node, "relay", &["show", "relay", "--full", "--json"]).await;
    let refused = node
        .call(
            "relay_edit",
            json!({"relay":"relay","rev":shown["relay"]["rev"],
                "changes":[{"update_gate":{"id":gate,"kinds":["user"]}}]}),
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, "invalid_gate_kind", "{refused}");
    assert!(refused.message.contains("Desk ask"), "{refused}");
    let done = edit(&node, json!({"create_end":{"outcome":"done"}})).await["end"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let rejected = edit(&node, json!({"create_end":{"outcome":"rejected"}})).await["end"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    for (from, to) in [
        (format!("{card}:out"), steps[0].0.clone()),
        (steps[0].1.clone(), format!("{judge_gate}:in")),
        (format!("{judge_gate}:pass"), format!("{gate}:in")),
        (format!("{judge_gate}:fail"), format!("{rejected}:in")),
        (format!("{gate}:pass"), steps[1].0.clone()),
        (format!("{gate}:fail"), format!("{rejected}:in")),
        (steps[1].1.clone(), format!("{done}:in")),
    ] {
        edit(&node, json!({"create_wire":{"from":from,"to":to}})).await;
    }
    // The rest drives a run the user answers, as an older board and a node
    // from before could make: the board's Review gate is the user's, and the
    // node starts runs as that node did.
    let file = ahjo_relay_engine::Store::root_in(node.dir()).join("relays/relay.relay.toml");
    let board = std::fs::read_to_string(&file).unwrap();
    let at = board.find(&format!("id = \"{gate}\"")).unwrap();
    let kinds = at + board[at..].find("kinds = [\"judge\"]").unwrap();
    let board = format!(
        "{}kinds = [\"user\"]{}",
        &board[..kinds],
        &board[kinds + "kinds = [\"judge\"]".len()..]
    );
    std::fs::write(&file, board).unwrap();
    std::fs::write(
        ahjo_relay_engine::Store::root_in(node.dir()).join("old-node-runs"),
        "",
    )
    .unwrap();
    let started = cli(
        &node,
        "relay",
        &["run", "relay", "--inputs", r#"{"brief":"hello"}"#],
    )
    .await;
    let run = started["run_id"].as_str().unwrap();
    let waiting = cli(&node, "run", &["wait", run, "--timeout", "60"]).await;
    assert_eq!(waiting["outcome"], "needs-you", "{waiting}");
    assert_eq!(waiting["asks"][0]["gate"], gate);
    let shown = cli(&node, "run", &["show", run]).await;
    let user_gate = shown["gates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["gate"] == gate)
        .unwrap();
    assert_eq!(user_gate["state"], "waiting");
    assert!(
        shown["gates"]
            .as_array()
            .unwrap()
            .iter()
            .any(|g| g["gate"] == judge_gate && g["state"] == "answered")
    );
    let request = &shown["asks"][0]["request"];
    assert_eq!(shown["asks"][0]["seq"], request["requested_seq"]);
    assert_eq!(shown["next"], waiting["next"]);
    assert!(
        shown["why"]
            .as_str()
            .unwrap()
            .contains("waits for approval")
    );
    for section in ["events", "seats", "attempts", "evidence"] {
        assert!(shown.get(section).is_none(), "{shown}");
    }
    assert_eq!(request["criterion"], "Is this ready?");
    assert_eq!(request["inputs"][0]["from_card_id"], steps[0].2);
    assert_eq!(request["routes"][0]["targets"][0]["card_id"], steps[1].2);
    assert_eq!(request["routes"][0]["ends_run"], false);
    assert_eq!(request["routes"][1]["targets"][0]["card_id"], rejected);
    assert_eq!(request["routes"][1]["ends_run"], true);
    assert_eq!(request["ends_run"], true);
    assert_eq!(request["picks_best"], false);
    let message = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if let Ok(text) = std::fs::read_to_string(&output)
                && let Some(line) = text.lines().find(|line| !line.is_empty())
                && let Ok(value) = serde_json::from_str::<Value>(line)
            {
                break value;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("notification delivered");
    assert_eq!(message["run_id"], run);
    assert_eq!(message["relay_slug"], "relay");
    assert_eq!(message["gate_id"], gate);
    assert_eq!(message["ask"], "Is this ready?");
    assert_eq!(std::fs::read_to_string(&output).unwrap().lines().count(), 1);
    assert!(
        lab.log
            .get()
            .unwrap()
            .listen()
            .0
            .iter()
            .any(|event| event.text.starts_with("run waits for you:"))
    );
    let cursor = waiting["cursor"].as_u64().unwrap();
    let seq = request["requested_seq"].as_u64().unwrap();
    // The suggestion reaches the node the command named.
    let expected = format!(
        "ahjo run approve --node {}/ {run} {gate} --seq {seq}",
        node.url()
    );
    assert!(
        waiting["next"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == &expected)
    );
    let mut output = Vec::new();
    let args = vec![
        "wait".into(),
        run.into(),
        "--until".into(),
        "needs-you".into(),
        "--node".into(),
        format!("{}/", node.url()),
    ];
    assert_eq!(
        ahjo_node_kit::cli::run("run", &args, &mut output)
            .await
            .unwrap(),
        0
    );
    assert!(String::from_utf8(output).unwrap().contains(&expected));
    let timed = cli(
        &node,
        "run",
        &[
            "wait",
            run,
            "--since",
            &cursor.to_string(),
            "--timeout",
            "0",
        ],
    )
    .await;
    assert_eq!(timed["outcome"], "timeout");
    assert_eq!(timed["status"], "waiting_user");
    let mut help = Vec::new();
    let address = format!("{}/", node.url());
    let args = ["approve", "--help", "--node", &address].map(str::to_owned);
    assert_eq!(
        ahjo_node_kit::cli::run("run", &args, &mut help)
            .await
            .unwrap(),
        0
    );
    let help = String::from_utf8(help).unwrap();
    assert!(help.contains("--reason") && help.contains("seq"), "{help}");
    assert!(!help.contains("--response"), "{help}");
    let args = [
        "approve",
        run,
        &gate,
        &seq.to_string(),
        "--response",
        "old flag",
        "--node",
        &address,
    ]
    .map(str::to_owned);
    let error = ahjo_node_kit::cli::run("run", &args, &mut Vec::new())
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("unknown flag --response"),
        "{error}"
    );

    cli(
        &node,
        "run",
        &[
            "approve",
            run,
            &gate,
            "--seq",
            &seq.to_string(),
            "--reason",
            "approved",
            "--actor",
            "agent:journey",
        ],
    )
    .await;
    let shown = cli(&node, "run", &["show", run]).await;
    let user_gate = shown["gates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["gate"] == gate)
        .unwrap();
    assert_eq!(user_gate["state"], "answered");
    assert_eq!(user_gate["verdict"], "pass");
    let ledger = ahjo_relay_engine::Store::root_in(node.dir())
        .join("runs")
        .join(format!("{run}.ndjson"));
    let events = ahjo_relay_engine::Ledger::new(ledger, run).read().unwrap();
    let verdict = events
        .iter()
        .find(|event| event.kind == "user_verdict_recorded" && event.gate_id == gate)
        .unwrap();
    assert_eq!(verdict.data["reason"], "approved");
    assert_eq!(user_gate["by"], "agent:journey");
    assert!(
        shown["asks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|ask| ask["gate"] != gate)
    );
    let stale = node
        .call("run_approve", json!({"run":run,"gate":gate,"seq":seq}))
        .await
        .unwrap_err();
    assert_eq!(stale.code, "conflict");
    let finished = cli(
        &node,
        "run",
        &["wait", run, "--until", "final", "--timeout", "60"],
    )
    .await;
    assert_eq!(finished["outcome"], "final");
    assert_eq!(finished["status"], "succeeded", "{finished}");
    let again = cli(
        &node,
        "run",
        &["wait", run, "--until", "final", "--timeout", "0"],
    )
    .await;
    assert_eq!(again["outcome"], "final");
    let status = cli(&node, "run", &["show", run, "--events"]).await;
    for (_, _, id) in &steps {
        assert!(
            status["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["type"] == "card_output" && e["card_id"] == *id),
            "{status}"
        );
    }
    let folder = node.dir().join("relays/relays");
    std::fs::write(
        folder.join("broken.relay.toml"),
        include_str!("../../../../engine/relays/tests/parity/runs/relays/solo-lab.relay.toml")
            .replace("slug = \"hello\"", "slug = \"broken\"")
            .replace("id = \"msn_hello\"", "id = \"msn_broken\"")
            .replace("title = \"Work\"", "title = \"Break\""),
    )
    .unwrap();
    let broken = cli(
        &node,
        "relay",
        &["run", "broken", "--inputs", r#"{"brief":"hi"}"#],
    )
    .await;
    let broken_id = broken["run_id"].as_str().unwrap();
    let block = cli(&node, "run", &["wait", broken_id, "--timeout", "60"]).await;
    assert_eq!(block["status"], "blocked");
    // It reads as blocked a moment before its worker records the event.
    let log = lab.log.get().unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !(log.listen().0.iter()).any(|event| event.text.starts_with("run blocked:")) {
        assert!(std::time::Instant::now() < deadline, "no block recorded");
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let delivered = fake.delivered();
    assert_eq!(delivered.len(), 3);
    assert!(delivered.iter().all(|d| d.enter));
    node.stop().await;
    std::fs::remove_dir_all(scratch).unwrap();
}
