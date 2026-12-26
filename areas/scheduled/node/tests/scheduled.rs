//! The scheduled area on a node with terminals over a real tmux on a
//! scratch socket: its commands over MCP and the CLI, and its HTTP route.
//! Linux and macOS only; skips without tmux unless `AHJO_REQUIRE_TMUX=1`.
#![cfg(unix)]

use std::time::Duration;

use ahjo_node_kit::{Listing, NodeClient, cli};
use ahjo_testkit::node::Node;
use ahjo_testkit::tmux::{Server, capture, eventually, session_text};
use axum::http::Method;
use serde_json::{Value, json};

const AREAS: &[Listing] = &[ahjo_terminals::LISTING, ahjo_scheduled::LISTING];

/// A node with terminals and scheduled over a scratch tmux holding `alpha`.
async fn start(name: &str, extra: &str) -> Option<(Node, Server)> {
    let tmux = Server::start_in(name)?;
    tmux.new_session("alpha", 100, 30);
    let config = format!("[terminals]\nsocket = {:?}\n{extra}", tmux.socket_path());
    let node = Node::start(AREAS, &config).await.unwrap();
    let sessions = node.sessions();
    eventually("alpha's pane read", || {
        session_text(sessions.as_ref(), "alpha")?
            .contains('$')
            .then_some(())
    })
    .await;
    Some((node, tmux))
}

/// ahjo-ui5v: a send waits to see the screen, for less time than a scheduled
/// prompt has: one whose screen is never read goes in all the same.
#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_goes_into_a_session_whose_screen_cannot_be_read() {
    let Some(tmux) = Server::start_in("scheduled-unread") else {
        return;
    };
    let file = tmux.dir().join("read");
    let program = format!("exec cat > '{}'", file.display());
    tmux.run(&["new-session", "-d", "-s", "alpha", &program]);
    // What the node reads a screen with fails on this server.
    let broken = "capture-pane=no-such-command";
    tmux.run(&["set-option", "-s", "command-alias[100]", broken]);
    let config = format!("[terminals]\nsocket = {:?}\n", tmux.socket_path());
    let node = Node::start(AREAS, &config).await.unwrap();
    let sessions = node.sessions();
    eventually("alpha listed", || {
        (sessions.list().iter().any(|s| s.name == "alpha")).then_some(())
    })
    .await;
    let made = node
        .call(
            "scheduled_create",
            json!({ "name": "nudge", "prompt": "carry on",
                    "sessions": ["alpha"], "every": 60 }),
        )
        .await
        .unwrap();
    let id = &made["scheduled_prompt"]["id"];
    node.call("scheduled_send", json!({ "id": id }))
        .await
        .unwrap();
    let sent = eventually_sent(&node).await;
    assert!(session_text(sessions.as_ref(), "alpha").is_none(), "read");
    assert_eq!(sent["last_status"], "success", "{sent}");
    // The program has the words before it has written them.
    eventually("the words in the file", || {
        (std::fs::read_to_string(&file).ok()? == "carry on\n").then_some(())
    })
    .await;
}

/// The node's only prompt, once a send of it has ended.
async fn eventually_sent(node: &Node) -> Value {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let listed = node.call("scheduled_list", json!({})).await.unwrap();
            let prompt = &listed["scheduled_prompts"][0];
            if prompt["last_status"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
            {
                return prompt.clone();
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the send ends")
}

#[tokio::test(flavor = "multi_thread")]
async fn schedules_a_prompt_sends_it_now_and_manages_it() {
    let Some((node, tmux)) = start("scheduled", "").await else {
        return;
    };
    let made = node
        .call(
            "scheduled_create",
            json!({ "name": "nudge", "prompt": "echo nudged-$((6*7))",
                    "sessions": ["alpha"], "every": 60 }),
        )
        .await
        .unwrap();
    let id = made["scheduled_prompt"]["id"].as_str().unwrap().to_owned();
    let listed = node.call("scheduled_list", json!({})).await.unwrap();
    assert_eq!(
        listed["local_zone"],
        json!(ahjo_scheduled_contract::schedule::local_zone()),
        "the app reads `Local` in it"
    );
    assert_eq!(
        listed["scheduled_prompts"][0]["sessions"],
        json!(["alpha"]),
        "{listed}"
    );

    node.call("scheduled_send", json!({ "id": id }))
        .await
        .unwrap();
    eventually("the prompt was sent", || {
        capture(&tmux, "alpha")
            .lines()
            .any(|line| line.trim() == "nudged-42")
            .then_some(())
    })
    .await;

    let edited = node
        .call(
            "scheduled_edit",
            json!({ "id": id, "cron": "0 9 * * 1", "timezone": "UTC" }),
        )
        .await
        .unwrap();
    assert_eq!(edited["scheduled_prompt"]["schedule"]["type"], "cron");
    let paused = node
        .call("scheduled_pause", json!({ "id": id }))
        .await
        .unwrap();
    assert_eq!(paused["scheduled_prompt"]["paused"], true);
    let copy = node
        .call("scheduled_copy", json!({ "id": id }))
        .await
        .unwrap();
    assert_eq!(copy["scheduled_prompt"]["name"], "nudge (copy)");
    assert_eq!(copy["scheduled_prompt"]["paused"], true);
    // A prompt is found by a name no other prompt has, as list shows it.
    let by_name = node
        .call("scheduled_show", json!({ "id": "nudge (copy)" }))
        .await
        .unwrap();
    assert_eq!(
        by_name["scheduled_prompt"]["id"],
        copy["scheduled_prompt"]["id"]
    );
    node.call("scheduled_delete", json!({ "id": id }))
        .await
        .unwrap();
    let gone = node.call("scheduled_show", json!({ "id": id })).await;
    assert!(gone.unwrap_err().message.contains("not found"));
    let both = node
        .call(
            "scheduled_create",
            json!({ "name": "x", "prompt": "y", "sessions": ["alpha"], "every": 5, "cron": "* * * * *" }),
        )
        .await;
    assert!(
        both.unwrap_err()
            .message
            .contains("one of every, cron or at")
    );
    node.stop().await;
}

/// Sessions of one group share their panes: a send opens the one it went
/// to, not another that shows the same pane (ahjo-t7lk).
#[tokio::test(flavor = "multi_thread")]
async fn a_send_to_a_grouped_session_opens_that_one() {
    let Some((node, tmux)) = start("grouped", "").await else {
        return;
    };
    let made = node
        .call(
            "scheduled_create",
            json!({ "name": "nudge", "prompt": "true", "sessions": ["alpha"], "every": 60 }),
        )
        .await
        .unwrap();
    let id = made["scheduled_prompt"]["id"].as_str().unwrap();
    // The server is older than the send by more than its second.
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let sent = node
        .call("scheduled_send", json!({ "id": id }))
        .await
        .unwrap();
    let args = json!({ "id": id, "send": sent["send"]["id"], "session": "alpha" });
    let alone = node
        .call("scheduled_show_session", args.clone())
        .await
        .unwrap();
    for name in ["aaa", "zzz"] {
        tmux.run(&["new-session", "-d", "-t", "alpha", "-s", name]);
    }
    let grouped = node.call("scheduled_show_session", args).await.unwrap();
    assert_eq!(grouped["session"], alone["session"]);
    node.stop().await;
}

/// A prompt made through the CLI is the one the app's call lists, CHROTE's
/// route is gone, and the CLI offers the verbs the old binary had.
#[tokio::test(flavor = "multi_thread")]
async fn the_cli_and_the_apps_call_see_the_same_prompts() {
    let Some((node, tmux)) = start("scheduled-cli", "").await else {
        return;
    };
    let url = format!("{}/", node.url());
    let call = |args: &[&str]| {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        let url = url.clone();
        async move {
            let mut out = Vec::new();
            let mut full = args;
            full.extend(["--node".into(), url]);
            let code = cli::run("scheduled", &full, &mut out).await.unwrap();
            (code, String::from_utf8(out).unwrap())
        }
    };
    let (_, verbs) = call(&[]).await;
    for verb in [
        "list", "show", "create", "edit", "copy", "pause", "resume", "send", "delete",
    ] {
        assert!(
            verbs.contains(&format!("ahjo scheduled {verb}")),
            "{verb}: {verbs}"
        );
    }
    let (code, made) = call(&[
        "create",
        "--name",
        "cli",
        "--prompt",
        "echo cli-journey-42",
        "--sessions",
        "alpha",
        "--every",
        "30",
        "--json",
    ])
    .await;
    assert_eq!(code, 0, "{made}");
    let made: Value = serde_json::from_str(&made).unwrap();
    let id = made["scheduled_prompt"]["id"].as_str().unwrap();

    let client = NodeClient::new(Some(&url)).unwrap();
    let (prompts, _) = client
        .request(
            Method::POST,
            "/api/call/scheduled_list",
            Some(json!({ "full": true })),
            None,
        )
        .await
        .unwrap();
    assert_eq!(prompts["scheduled_prompts"][0]["id"], id);
    assert_eq!(
        prompts["scheduled_prompts"][0]["prompt"],
        "echo cli-journey-42"
    );
    let gone = client
        .request(Method::GET, "/api/scheduled-prompts", None, None)
        .await
        .unwrap_err();
    assert!(format!("{gone:#}").contains("404"), "{gone:#}");
    let (code, send_result) = call(&["send", id, "--json"]).await;
    assert_eq!(code, 0, "{send_result}");
    let result: Value = serde_json::from_str(&send_result).unwrap();
    assert_eq!(result["send"]["targets"][0]["status"], "success");
    eventually("the CLI prompt was sent", || {
        capture(&tmux, "alpha")
            .lines()
            .any(|line| line.trim() == "cli-journey-42")
            .then_some(())
    })
    .await;
    for verb in ["pause", "resume"] {
        let (code, answer) = call(&[verb, id, "--json"]).await;
        assert_eq!(code, 0, "{answer}");
        let answer: Value = serde_json::from_str(&answer).unwrap();
        assert_eq!(answer["scheduled_prompt"]["paused"], verb == "pause");
    }
    let (code, edited) = call(&["edit", id, "--name", "changed", "--json"]).await;
    assert_eq!(code, 0, "{edited}");
    assert_eq!(
        serde_json::from_str::<Value>(&edited).unwrap()["scheduled_prompt"]["name"],
        "changed"
    );
    let (code, copy) = call(&["copy", id, "--json"]).await;
    assert_eq!(code, 0, "{copy}");
    let copy: Value = serde_json::from_str(&copy).unwrap();
    assert!(copy["scheduled_prompt"]["id"].as_str().unwrap() != id);
    let (code, cron) = call(&[
        "create",
        "--name",
        "cron",
        "--prompt",
        "echo cron",
        "--sessions",
        "alpha",
        "--cron",
        "0 9 * * 1",
        "--json",
    ])
    .await;
    assert_eq!(code, 0, "{cron}");
    let cron: Value = serde_json::from_str(&cron).unwrap();
    assert_eq!(cron["scheduled_prompt"]["schedule"]["type"], "cron");
    for prompt_id in [
        id,
        copy["scheduled_prompt"]["id"].as_str().unwrap(),
        cron["scheduled_prompt"]["id"].as_str().unwrap(),
    ] {
        let (code, answer) = call(&["delete", prompt_id, "--json"]).await;
        assert_eq!(code, 0, "{answer}");
    }
    let (code, listed) = call(&["list", "--json"]).await;
    assert_eq!(code, 0);
    assert!(
        serde_json::from_str::<Value>(&listed).unwrap()["scheduled_prompts"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    node.stop().await;
}

/// The id the node lists for the session named `name`, once it lists one
/// other than `not`. Listed afresh each time, as a command lists them:
/// with nobody looking, the node does not watch a new server.
async fn listed_id(node: &Node, name: &str, not: &str) -> String {
    let sessions = node.sessions();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let listed = sessions.listed().await.unwrap_or_default();
        if let Some(session) = listed.into_iter().find(|s| s.name == name && s.id != not) {
            return session.id;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{name} never listed but as {not:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// A prompt is tied to a session on one tmux server. When the server
/// restarts, as at a reboot, and the session is made again under its name,
/// the prompt follows the name and sends; on that same server, a session
/// that merely took the name later is not typed into.
#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_follows_its_session_across_a_tmux_restart_but_not_to_a_newcomer() {
    let Some((node, tmux)) = start("sched-restart", "").await else {
        return;
    };
    tmux.new_session("ops", 100, 30);
    let first = listed_id(&node, "ops", "").await;
    let made = node
        .call(
            "scheduled_create",
            json!({ "name": "nudge", "prompt": "echo nudged-$((6*7))",
                    "sessions": ["ops"], "every": 60 }),
        )
        .await
        .unwrap();
    let id = made["scheduled_prompt"]["id"].as_str().unwrap().to_owned();

    tmux.kill();
    for name in ["spare", "alpha", "ops"] {
        tmux.new_session(name, 100, 30);
    }
    let second = listed_id(&node, "ops", &first).await;
    node.call("scheduled_send", json!({ "id": id }))
        .await
        .unwrap();
    eventually("the prompt was sent into the new ops", || {
        capture(&tmux, "ops")
            .lines()
            .any(|line| line.trim() == "nudged-42")
            .then_some(())
    })
    .await;

    tmux.run(&["kill-session", "-t", "=ops"]);
    tmux.new_session("ops", 100, 30);
    listed_id(&node, "ops", &second).await;
    let refused = node.call("scheduled_send", json!({ "id": id })).await;
    let why = refused.unwrap_err().message;
    assert!(why.contains("ops is another session"), "{why}");
    assert!(
        !capture(&tmux, "ops").contains("nudged-42"),
        "typed into the newcomer"
    );
    node.stop().await;
}

/// A scheduled prompt as a node kept it before its sends were called
/// that: in `scheduled-tasks`, with `next_run`, `last_run`, `recent_runs`
/// and audit actions `run-now` and `scheduled-run`.
const OLDER_PROMPT: &str = r#"{
  "id": "tsk_kept",
  "name": "kept",
  "prompt": "echo kept",
  "targets": [{"session_name": "alpha"}],
  "schedule": {"type": "interval", "timezone": "UTC", "every_minutes": 30},
  "enabled": true,
  "paused": true,
  "next_run": "2026-11-30T10:30:00Z",
  "last_run": "2026-11-30T10:00:01Z",
  "last_status": "success",
  "created_at": "2026-11-29T09:00:00Z",
  "updated_at": "2026-11-30T10:00:01Z",
  "recent_runs": [{
    "id": "run_old", "trigger": "manual", "status": "success",
    "started_at": "2026-11-30T10:00:00Z", "finished_at": "2026-11-30T10:00:01Z",
    "targets": [{"session_name": "alpha", "status": "success"}]
  }],
  "audit": [
    {"at": "2026-11-30T09:30:00Z", "action": "scheduled-run", "message": "success"},
    {"at": "2026-11-30T10:00:01Z", "actor": "cli", "action": "run-now", "message": "success"}
  ]
}
"#;

/// A node folder from before scheduled prompts had their name keeps every
/// prompt: the folder moves to `scheduled-prompts` as the node starts, and
/// each prompt reads and is saved in today's words with its schedule,
/// sessions and history.
#[tokio::test(flavor = "multi_thread")]
async fn an_older_nodes_scheduled_prompts_survive_the_upgrade() {
    let Some(tmux) = Server::start_in("sched-upgrade") else {
        return;
    };
    let dir = ahjo_testkit::fresh_dir("sched-upgrade-node");
    let old = dir.join("scheduled-tasks");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join("tsk_kept.json"), OLDER_PROMPT).unwrap();
    let config = format!("[terminals]\nsocket = {:?}\n", tmux.socket_path());
    let node = Node::start_in(dir.clone(), AREAS, &config).await.unwrap();
    assert!(!old.exists(), "the old folder stayed");

    let shown = node
        .call("scheduled_show", json!({ "id": "kept" }))
        .await
        .unwrap();
    let kept = &shown["scheduled_prompt"];
    assert_eq!(kept["prompt"], "echo kept", "{shown}");
    assert_eq!(kept["targets"][0]["session_name"], "alpha");
    assert_eq!(kept["schedule"]["every_minutes"], 30);
    assert_eq!(kept["paused"], true);
    assert_eq!(kept["next_send"], "2026-11-30T10:30:00Z");
    assert_eq!(kept["last_send"], "2026-11-30T10:00:01Z");
    assert_eq!(kept["recent_sends"][0]["id"], "run_old");
    assert_eq!(kept["recent_sends"][0]["targets"][0]["status"], "success");
    assert_eq!(kept["audit"][0]["action"], "scheduled-send");
    assert_eq!(kept["audit"][1]["action"], "send-now");

    let saved = std::fs::read_to_string(dir.join("scheduled-prompts/tsk_kept.json")).unwrap();
    for older in [
        "next_run",
        "last_run",
        "recent_runs",
        "run-now",
        "scheduled-run",
    ] {
        assert!(!saved.contains(older), "{older} in {saved}");
    }
    let listed = node.call("scheduled_list", json!({})).await.unwrap();
    assert_eq!(listed["scheduled_prompts"][0]["id"], "tsk_kept", "{listed}");
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_with_scheduled_turned_off_has_no_commands() {
    let Some((node, _tmux)) = start("scheduled-off", "[scheduled]\nenabled = false\n").await else {
        return;
    };
    let url = format!("{}/", node.url());
    let client = NodeClient::new(Some(&url)).unwrap();
    let (health, _) = client
        .request(Method::GET, "/api/health", None, None)
        .await
        .unwrap();
    assert_eq!(health["off"], json!(["scheduled"]));
    let refused = client
        .request(
            Method::POST,
            "/api/call/scheduled_list",
            Some(json!({})),
            None,
        )
        .await
        .unwrap_err();
    assert!(format!("{refused:#}").contains("404"), "{refused:#}");
    let args: Vec<String> = ["list", "--node", &url].map(String::from).to_vec();
    assert!(cli::run("scheduled", &args, &mut Vec::new()).await.is_err());
    node.stop().await;
}

/// A prompt an agent schedules keeps the line naming it, so each send
/// shows who scheduled it; one the user schedules from the app or a shell
/// is stored as written.
#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_an_agent_schedules_names_the_agent() {
    let Some((node, _tmux)) = start("scheduled-from", "").await else {
        return;
    };
    use ahjo_node_kit::from::META;
    let lead_again = || json!({ META: { "name": "lead", "id": "$4", "harness": "openai-codex" } });
    let lead = lead_again();
    let create = |name: &str| {
        json!({ "name": name, "prompt": "Check the build.", "sessions": ["alpha"],
                "every": 60, "issue": "ahjo-c6l9" })
    };
    let made = node
        .call_with_meta("scheduled_create", create("by-agent"), lead.clone())
        .await
        .unwrap();
    assert_eq!(
        made["scheduled_prompt"]["prompt"],
        "[from lead ($4) · openai-codex · ahjo-c6l9]\nCheck the build.",
        "{made}"
    );
    let id = made["scheduled_prompt"]["id"].as_str().unwrap().to_owned();
    let edited = node
        .call_with_meta(
            "scheduled_edit",
            json!({ "id": id, "prompt": "Check it again." }),
            lead,
        )
        .await
        .unwrap();
    assert_eq!(
        edited["scheduled_prompt"]["prompt"],
        "[from lead ($4) · openai-codex · ahjo-c6l9]\nCheck it again.",
        "an edit keeps the issue: {edited}"
    );
    let mut empty = create("empty");
    empty["prompt"] = json!("  ");
    let refused = node
        .call_with_meta("scheduled_create", empty, lead_again())
        .await
        .unwrap_err();
    assert!(
        format!("{refused:?}").contains("prompt is required"),
        "{refused:?}"
    );
    let own = node
        .call("scheduled_create", create("by-user"))
        .await
        .unwrap();
    assert_eq!(
        own["scheduled_prompt"]["prompt"], "Check the build.",
        "{own}"
    );
    node.stop().await;
}
