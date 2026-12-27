#![cfg(unix)]
use ahjo_node_kit::{Built, Config, Listing, Options, Running, Setup};
use ahjo_relay_engine::{ExecutionSink, Executor, LabExecutor, StepExecution, StepResult};
use ahjo_testkit::sessions;
use serde_json::Value;
use std::{
    path::Path,
    sync::{Arc, OnceLock},
    time::Duration,
};

/// The lab, whose step titled "Ask" stops the run with a question, and one
/// titled "Spent" at its agent's quota.
struct Asking;
impl Executor for Asking {
    fn execute_step(
        &self,
        execution: StepExecution,
        sink: ExecutionSink,
    ) -> Result<StepResult, ahjo_core::Error> {
        if execution.step.title == "Spent" {
            let back = "2999-01-01T00:00:00Z";
            return Err(ahjo_core::Error::new(
                "executor_error",
                format!("seat_quota_spent[{back}]: the agent's quota is spent"),
            ));
        }
        let asks = (execution.step.title == "Ask").then(|| {
            format!(
                "<<<AHJO-ESCALATE run-id={} severity=stop reason=\"Which way?\">>>",
                execution.run_id
            )
        });
        let mut result = LabExecutor.execute_step(execution, sink)?;
        if let Some(asks) = asks {
            result.text = asks;
        }
        Ok(result)
    }
}

/// The relay `base` as "review", with its step asking.
fn asking(base: &str) -> String {
    base.replace("msn_hello", "msn_review")
        .replace("slug = \"hello\"", "slug = \"review\"")
        .replace("title = \"Work\"", "title = \"Ask\"")
}

type Log = Arc<OnceLock<Arc<ahjo_node_kit::events::Log>>>;
/// A node on `root`, and the event log its relays area writes to.
async fn start(root: &Path, config: &str) -> (Running, Log) {
    let log = Log::default();
    let lab = Listing {
        build: Box::leak(Box::new({
            let log = log.clone();
            move |setup: &Setup| -> anyhow::Result<Built> {
                assert!(log.set(setup.events.clone()).is_ok());
                ahjo_relays::build_with_executor(setup, Some(Box::new(Asking)))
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
    std::fs::write(folder.join("review.relay.toml"), asking(base)).unwrap();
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
            &["wait", old_id, "--until", "final", "--timeout", "60"]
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
        cli(&second, "run", &["wait", id, "--timeout", "60"]).await["outcome"],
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
    assert_eq!(messages[0]["kind"], "escalation");
    assert_eq!(messages[0]["ask"], "Which way?");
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
            .any(|event| event.text.contains("Ahjo run blocked:"))
    })
    .await;
    third.stop().await.unwrap();
    assert_eq!(std::fs::read_to_string(&output).unwrap(), before);
    std::fs::remove_dir_all(root).unwrap();
}

/// Relays mail no one by default: a node whose config names no
/// `[relays] notify_command` logs a run that asks and runs
/// nothing for it (ahjo-jdvz; Perttu, 2026-12-17: email is his to add).
#[tokio::test(flavor = "multi_thread")]
async fn a_node_without_a_notify_command_sends_nothing() {
    let root = ahjo_testkit::fresh_dir("notify-none-node");
    let folder = root.join("relays/relays");
    std::fs::create_dir_all(&folder).unwrap();
    let base =
        include_str!("../../../../engine/relays/tests/parity/runs/relays/solo-lab.relay.toml");
    std::fs::write(folder.join("review.relay.toml"), asking(base)).unwrap();
    let (node, log) = start(&root, "[relays]\n").await;
    let started = cli(
        &node,
        "relay",
        &["run", "review", "--inputs", r#"{"brief":"hi"}"#],
    )
    .await;
    let id = started["run_id"].as_str().unwrap();
    assert_eq!(
        cli(&node, "run", &["wait", id, "--timeout", "60"]).await["outcome"],
        "needs-you"
    );
    until(|| {
        log.get()
            .unwrap()
            .listen()
            .0
            .iter()
            .any(|event| event.text.contains("Ahjo run blocked:"))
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

/// A run that waits for its agent's quota needs nobody: nothing is told, a
/// wait for a run that needs its driver waits on, and the run says why it
/// waits and until when (ahjo-88tt.19).
#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_goes_on_by_itself_tells_nobody() {
    let root = ahjo_testkit::fresh_dir("notify-quota-node");
    let folder = root.join("relays/relays");
    std::fs::create_dir_all(&folder).unwrap();
    let base =
        include_str!("../../../../engine/relays/tests/parity/runs/relays/solo-lab.relay.toml");
    let spent = base.replace("title = \"Work\"", "title = \"Spent\"");
    std::fs::write(folder.join("hello.relay.toml"), spent).unwrap();
    let (node, log) = start(&root, "").await;
    let inputs = r#"{"brief":"hi"}"#;
    let started = cli(&node, "relay", &["run", "hello", "--inputs", inputs]).await;
    let id = started["run_id"].as_str().unwrap();
    let wait = ["wait", id, "--timeout", "2"];
    let waited = cli(&node, "run", &wait).await;
    assert_ne!(waited["outcome"], "needs-you", "{waited}");
    assert_eq!(waited["status"], "blocked", "{waited}");
    assert!(
        waited["asks"].as_array().is_none_or(Vec::is_empty),
        "{waited}"
    );
    let shown = cli(&node, "run", &["show", id]).await;
    let why = shown["why"].as_str().unwrap();
    assert!(
        why.starts_with("The agent's quota is spent. The run goes on by itself at "),
        "{shown}"
    );
    assert_eq!(shown["state"]["resume_at"], "2999-01-01T00:00:00Z");
    let told: Vec<_> = (log.get().unwrap().listen().0.iter())
        .map(|event| event.text.clone())
        .filter(|text| text.contains("blocked"))
        .collect();
    assert!(told.is_empty(), "{told:?}");
    node.stop().await.unwrap();
    std::fs::remove_dir_all(root).unwrap();
}
