#![cfg(unix)]
use ahjo_node_kit::{Built, Config, Listing, Options, Running, Setup};
use ahjo_testkit::sessions;
use serde_json::Value;
use std::{
    path::Path,
    sync::{Arc, OnceLock},
    time::Duration,
};

type Log = Arc<OnceLock<Arc<ahjo_node_kit::events::Log>>>;
/// A node on `root`, and the event log its relays area writes to.
async fn start(root: &Path, config: &str) -> (Running, Log) {
    let log = Log::default();
    let lab = Listing {
        build: Box::leak(Box::new({
            let log = log.clone();
            move |setup: &Setup| -> anyhow::Result<Built> {
                assert!(log.set(setup.events.clone()).is_ok());
                ahjo_relays::build_with_executor(
                    setup,
                    Some(Box::new(ahjo_relay_engine::LabExecutor)),
                )
            }
        })),
        ..ahjo_relays::LISTING
    };
    let running = ahjo_node_kit::start(
        Options {
            dir: root.into(),
            config: Config::parse(config, root.into()).unwrap(),
            listen: Some("127.0.0.1:0".into()),
            home: Some(root.join("home")),
            liveness: Default::default(),
        },
        &[sessions::LISTING, ahjo_issue::LISTING, lab],
    )
    .await
    .unwrap();
    (running, log)
}
async fn cli(node: &Running, noun: &str, args: &[&str]) -> Value {
    let mut args: Vec<String> = args.iter().map(|arg| (*arg).into()).collect();
    args.extend([
        "--node".into(),
        format!("http://{}/", node.address),
        "--json".into(),
    ]);
    let mut out = Vec::new();
    assert_eq!(
        ahjo_node_kit::cli::run(noun, &args, &mut out)
            .await
            .unwrap(),
        0
    );
    serde_json::from_slice(&out).unwrap()
}
async fn until(mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}
#[tokio::test(flavor = "multi_thread")]
async fn node_restart_does_not_resend_and_old_final_runs_are_ignored() {
    let root = ahjo_testkit::fresh_dir("notify-restart-node");
    let folder = root.join("relays/relays");
    std::fs::create_dir_all(&folder).unwrap();
    let base =
        include_str!("../../../../engine/relays/tests/parity/runs/relays/solo-lab.relay.toml");
    std::fs::write(folder.join("hello.relay.toml"), base).unwrap();
    let review = base.replace("msn_hello", "msn_review").replace("slug = \"hello\"", "slug = \"review\"")
        .replace("[[end]]", "[[gate]]\nid = \"gate_review\"\ntitle = \"Review\"\nkinds = [\"user\"]\ncriterion = \"Ready?\"\n\n[[end]]")
        .replace("to = \"end_done:in\"", "to = \"gate_review:in\"\n\n[[wire]]\nid = \"edge_pass\"\nfrom = \"gate_review:pass\"\nto = \"end_done:in\"\n\n[[end]]\nid = \"end_rejected\"\ntitle = \"Rejected\"\noutcome = \"rejected\"\n\n[[wire]]\nid = \"edge_fail\"\nfrom = \"gate_review:fail\"\nto = \"end_rejected:in\"");
    std::fs::write(folder.join("review.relay.toml"), review).unwrap();
    // Only a node from before nobody could put the user on a gate starts a
    // run that waits for them; this one stands in for it.
    std::fs::write(root.join("relays/old-node-runs"), "").unwrap();
    let (first, _) = start(&root, "").await;
    let old = cli(
        &first,
        "relay",
        &["run", "hello", "--inputs", r#"{"brief":"hi"}"#],
    )
    .await;
    let old_id = old["run_id"].as_str().unwrap();
    assert_eq!(
        cli(
            &first,
            "run",
            &["wait", old_id, "--until", "final", "--timeout", "10"]
        )
        .await["outcome"],
        "final"
    );
    first.stop().await.unwrap();
    let command = root.join("notify");
    let output = root.join("sent.jsonl");
    ahjo_testkit::tmux::write_script(
        &command,
        format!(
            "#!/bin/sh\ncat >> '{}'\nprintf '\\n' >> '{}'\n",
            output.display(),
            output.display()
        ),
    );
    let config = format!("[relays]\nnotify_command = '{}'\n", command.display());
    let (second, _) = start(&root, &config).await;
    let started = cli(
        &second,
        "relay",
        &["run", "review", "--inputs", r#"{"brief":"hi"}"#],
    )
    .await;
    let id = started["run_id"].as_str().unwrap();
    assert_eq!(
        cli(&second, "run", &["wait", id, "--timeout", "10"]).await["outcome"],
        "needs-you"
    );
    until(|| std::fs::read_to_string(&output).is_ok_and(|text| text.ends_with('\n'))).await;
    let before = std::fs::read_to_string(&output).unwrap();
    let messages: Vec<Value> = before
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["run_id"], id);
    assert_eq!(messages[0]["relay_slug"], "review");
    assert_eq!(messages[0]["gate_id"], "gate_review");
    assert_eq!(messages[0]["ask"], "Ready?");
    // Wait for the durable receipt, not merely the child writing its output.
    until(|| {
        root.join("relays/runs")
            .join(format!("{id}.needs-you.json"))
            .exists()
    })
    .await;
    second.stop().await.unwrap();
    let (third, log) = start(&root, &config).await;
    until(|| {
        log.get()
            .unwrap()
            .listen()
            .0
            .iter()
            .any(|event| event.text.starts_with("run waits for you:"))
    })
    .await;
    third.stop().await.unwrap();
    assert_eq!(std::fs::read_to_string(&output).unwrap(), before);
    std::fs::remove_dir_all(root).unwrap();
}

/// Relays mail no one by default: a node whose config names no
/// `[relays] notify_command` logs a run that waits for the user and runs
/// nothing for it (ahjo-jdvz; Perttu, 2026-12-17: email is his to add).
#[tokio::test(flavor = "multi_thread")]
async fn a_node_without_a_notify_command_sends_nothing() {
    let root = ahjo_testkit::fresh_dir("notify-none-node");
    let folder = root.join("relays/relays");
    std::fs::create_dir_all(&folder).unwrap();
    let base =
        include_str!("../../../../engine/relays/tests/parity/runs/relays/solo-lab.relay.toml");
    let review = base.replace("msn_hello", "msn_review").replace("slug = \"hello\"", "slug = \"review\"")
        .replace("[[end]]", "[[gate]]\nid = \"gate_review\"\ntitle = \"Review\"\nkinds = [\"user\"]\ncriterion = \"Ready?\"\n\n[[end]]")
        .replace("to = \"end_done:in\"", "to = \"gate_review:in\"\n\n[[wire]]\nid = \"edge_pass\"\nfrom = \"gate_review:pass\"\nto = \"end_done:in\"\n\n[[end]]\nid = \"end_rejected\"\ntitle = \"Rejected\"\noutcome = \"rejected\"\n\n[[wire]]\nid = \"edge_fail\"\nfrom = \"gate_review:fail\"\nto = \"end_rejected:in\"");
    std::fs::write(folder.join("review.relay.toml"), review).unwrap();
    std::fs::write(root.join("relays/old-node-runs"), "").unwrap();
    let (node, log) = start(&root, "[relays]\n").await;
    let started = cli(
        &node,
        "relay",
        &["run", "review", "--inputs", r#"{"brief":"hi"}"#],
    )
    .await;
    let id = started["run_id"].as_str().unwrap();
    assert_eq!(
        cli(&node, "run", &["wait", id, "--timeout", "10"]).await["outcome"],
        "needs-you"
    );
    until(|| {
        log.get()
            .unwrap()
            .listen()
            .0
            .iter()
            .any(|event| event.text.starts_with("run waits for you:"))
    })
    .await;
    node.stop().await.unwrap();
    // A receipt is written only for an ask a notifier took.
    assert!(
        !root
            .join("relays/runs")
            .join(format!("{id}.needs-you.json"))
            .exists()
    );
    std::fs::remove_dir_all(root).unwrap();
}
