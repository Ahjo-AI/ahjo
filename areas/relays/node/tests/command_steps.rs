//! A relay whose steps run commands, with no seat: the user's
//! review-before-desk rebuilt that way (ahjo-biq.38.8), applied, run down
//! both paths and read back as a user does, through `relay apply`,
//! `relay run` and `run show`. The node's executor refuses every seat, so
//! no agent can have done the work.
use ahjo_node_kit::{Built, Listing, Setup};
use ahjo_relay_engine::UnavailableExecutor;
use ahjo_testkit::{node::Node, sessions};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

fn build(setup: &Setup) -> anyhow::Result<Built> {
    ahjo_relays::build_with_executor(setup, Some(Box::new(UnavailableExecutor)))
}
const NO_SEATS: Listing = Listing {
    build: &build,
    ..ahjo_relays::LISTING
};
const AREAS: &[Listing] = &[sessions::LISTING, ahjo_issue::LISTING, NO_SEATS];

const RELAY: &str = include_str!("fixtures/review-before-desk.relay.toml");

/// Stand-ins for ui-check and desk: a check flags when the ask names it as
/// `<check>-flagged`, and desk says what it was given.
const UI_CHECK: &str = r#"#!/bin/sh
check=$2 ask=$4
if grep -q "$check-flagged" "$ask"; then
    echo "$check  shot.png  \"Lorem ipsum\"  top left: placeholder text"
    echo "UI-CHECK: FLAGGED 1"
    exit 1
fi
echo "UI-CHECK: CLEAN"
"#;
const DESK: &str = r#"#!/bin/sh
for ask; do :; done
if grep -q "desk-refuses" "$ask"; then
    echo "desk: nothing was posted"
    exit 1
fi
echo post >> posts
echo "AH7 http://rig.example:18782/#AH7"
echo "Tied to tmux session $DESK_SESSION of $DESK_ROOT: $*"
"#;

fn executable(path: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A run folder with the stand-ins, and an ask that flags `flagged`.
fn folder(node: &Node, name: &str, flagged: &str) -> (PathBuf, PathBuf) {
    let folder = node.dir().join(name);
    std::fs::create_dir_all(&folder).unwrap();
    executable(&folder.join("ui-check"), UI_CHECK);
    executable(&folder.join("desk"), DESK);
    let ask = node.dir().join(format!("{name}-ask.json"));
    std::fs::write(&ask, format!("{{\"title\":\"{flagged}\"}}\n")).unwrap();
    (folder, ask)
}

async fn run(node: &Node, name: &str, flagged: &str) -> (String, Value) {
    let (folder, ask) = folder(node, name, flagged);
    let started = node
        .call(
            "relay_run",
            json!({"relay":"review-before-desk","cwd":folder,"inputs":{
                "ask":ask,
                "desk_env":"DESK_SESSION=lead DESK_ROOT=/scratch/desk",
                "project":"ahjo",
            }}),
        )
        .await
        .unwrap();
    let run = started["run_id"].as_str().unwrap().to_owned();
    let waited = node
        .call("run_wait", json!({"run":run,"until":"final","timeout":30}))
        .await
        .unwrap();
    assert_eq!(waited["outcome"], "final", "{waited}");
    let shown = node
        .call("run_show", json!({"run":run,"attempts":true}))
        .await
        .unwrap();
    (run, shown)
}

/// The step's one attempt as `run show --attempts` gives it.
fn attempt<'a>(shown: &'a Value, step: &str) -> &'a Value {
    let steps = shown["attempts"]["steps"].as_array().unwrap();
    let step = steps
        .iter()
        .find(|s| s["step_id"] == step)
        .unwrap_or_else(|| panic!("no attempts of {step}: {shown}"));
    let attempts = step["attempts"].as_array().unwrap();
    assert_eq!(attempts.len(), 1, "{step}");
    assert!(
        attempts[0].get("seats").is_none(),
        "a command step has no seat: {step}"
    );
    &attempts[0]
}

fn output(attempt: &Value) -> &str {
    attempt["outputs"][0]["text"]["text"].as_str().unwrap()
}

async fn cli(node: &Node, noun: &str, args: &[&str]) -> String {
    let mut args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    args.extend(["--node".into(), node.url()]);
    let mut output = Vec::new();
    let exit = ahjo_node_kit::cli::run_with_files(
        noun,
        &args,
        &mut output,
        ahjo_relays::DOCUMENT_FILE_ARGUMENTS,
    )
    .await
    .unwrap();
    let output = String::from_utf8(output).unwrap();
    assert_eq!(exit, 0, "{args:?}: {output}");
    output
}

#[tokio::test(flavor = "multi_thread")]
async fn review_before_desk_runs_both_paths_with_commands_and_no_seat() {
    let node = Node::start(AREAS, "").await.unwrap();
    let file = node.dir().join("review-before-desk.relay.toml");
    std::fs::write(&file, RELAY).unwrap();
    let applied = cli(&node, "relay", &["apply", file.to_str().unwrap(), "--json"]).await;
    let applied: Value = serde_json::from_str(&applied).unwrap();
    assert_eq!(applied["validation"]["errors"], json!([]), "{applied}");

    // Both checks clean: posted, with the desk's answer as the output.
    let (posted_run, posted) = run(&node, "clean", "a clean ask").await;
    assert_eq!(posted["state"]["status"], "succeeded", "{posted}");
    let noise = attempt(&posted, "stp_noise");
    assert_eq!(
        noise["command"]["command"],
        "./ui-check --check noise --ask \"$ask\""
    );
    assert_eq!(noise["command"]["exit_code"], 0);
    assert_eq!(output(noise), "UI-CHECK: CLEAN\nexit code: 0");
    let post = attempt(&posted, "stp_post");
    let ask = node.dir().join("clean-ask.json");
    assert_eq!(
        output(post),
        format!(
            "AH7 http://rig.example:18782/#AH7\nTied to tmux session lead of /scratch/desk: ask --project ahjo --file {}\nexit code: 0",
            ask.display()
        )
    );

    // The run links to the ask, posted once.
    assert_eq!(
        posted["state"]["desk_asks"],
        json!([{"id":"AH7","url":"http://rig.example:18782/#AH7","card_id":"end_posted"}]),
        "{posted}"
    );
    let posts = std::fs::read_to_string(node.dir().join("clean/posts")).unwrap();
    assert_eq!(posts, "post\n");
    let shown = cli(&node, "run", &["show", &posted_run]).await;
    assert!(shown.contains("http://rig.example:18782/#AH7"), "{shown}");

    // A desk that refuses the ask: the run fails and says what desk said,
    // rather than ending as if it were posted, and it cannot be resumed
    // into posting twice.
    let (refused_run, refused) = run(&node, "refused", "desk-refuses").await;
    assert_eq!(refused["state"]["status"], "failed", "{refused}");
    assert!(refused["state"].get("desk_asks").is_none(), "{refused}");
    assert_eq!(refused["state"]["resume_allowed"], false);
    let failed = cli(&node, "run", &["show", &refused_run]).await;
    assert!(failed.contains("desk: nothing was posted"), "{failed}");
    assert!(!node.dir().join("refused/posts").exists());

    // A flagged check sends the ask back with its findings, by the exit
    // code gate on the noise check and the text gate on the clip check.
    for (check, gate, after) in [
        ("noise", "Noise clean?", "stp_clip"),
        ("clip", "Clip clean?", "stp_post"),
    ] {
        let (run_id, sent) = run(&node, check, &format!("{check}-flagged")).await;
        assert_eq!(sent["state"]["status"], "sent_back", "{sent}");
        assert_eq!(sent["sent_back"]["gate_title"], gate, "{sent}");
        let checked = attempt(&sent, &format!("stp_{check}"));
        assert_eq!(checked["command"]["exit_code"], 1);
        assert!(
            output(checked).ends_with("UI-CHECK: FLAGGED 1\nexit code: 1"),
            "{checked}"
        );
        assert!(
            sent["sent_back"]["findings"]
                .as_str()
                .unwrap()
                .contains("placeholder text"),
            "{sent}"
        );
        let steps = sent["attempts"]["steps"].as_array().unwrap();
        assert!(!steps.iter().any(|s| s["step_id"] == after), "{sent}");

        // What the user reads: the command, how it exited and what it
        // printed.
        let shown = cli(&node, "run", &["show", &run_id, "--attempts"]).await;
        for said in [
            "command: ./ui-check --check",
            "exit_code: 1",
            "UI-CHECK: FLAGGED 1",
        ] {
            assert!(shown.contains(said), "{said:?} in:\n{shown}");
        }
    }
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn relay_apply_says_what_is_wrong_with_a_command_step() {
    let node = Node::start(AREAS, "").await.unwrap();
    let broken = RELAY
        .replace(
            "command = './ui-check --check noise --ask \"$ask\"'",
            "command = './ui-check --check noise --ask {ask}'\nformation = \"solo\"",
        )
        .replace("timeout_seconds = 300\ninput = [{ id = \"port_in\", label = \"Input\" }]\noutput = [{ id = \"port_out\", label = \"Output\" }]\n\n[[step]]\nid = \"stp_post\"", "timeout_seconds = 0\ninput = [{ id = \"port_in\", label = \"Input\" }]\noutput = [{ id = \"port_out\", label = \"Output\" }]\n\n[[step]]\nid = \"stp_post\"")
        .replace("check_value = \"0\"", "check_value = \"zero\"");
    let applied = node
        .call("relay_apply", json!({"document":broken,"dry_run":true}))
        .await
        .unwrap();
    let errors: Vec<(String, String, String)> = applied["validation"]["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["code"].as_str().unwrap().to_owned(),
                f["card_id"].as_str().unwrap().to_owned(),
                f["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let has = |code: &str, card: &str, said: &str| {
        errors
            .iter()
            .any(|(c, id, message)| c == code && id == card && message.contains(said))
    };
    assert!(
        has("invalid_command", "stp_noise", "write \"$ask\""),
        "{errors:#?}"
    );
    assert!(
        has("invalid_command", "stp_noise", "remove its formation"),
        "{errors:#?}"
    );
    assert!(
        has("invalid_command", "stp_clip", "timeout_seconds is 0"),
        "{errors:#?}"
    );
    assert!(
        has("gate_not_routable", "gate_noise", "whole number"),
        "{errors:#?}"
    );
    node.stop().await;
}
