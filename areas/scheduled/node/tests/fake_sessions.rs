//! The scheduled area over the testkit's stand-in sessions: no tmux and no
//! terminals, so these run everywhere. It delivers a send into the right
//! session, follows a rename, says why a session refused, and finds the
//! sessions wherever they are listed.

use ahjo_node_kit::{Listing, NodeClient, cli};
use ahjo_testkit::node::Node;
use ahjo_testkit::sessions;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};
use std::time::Duration;

const AREAS: &[Listing] = &[sessions::LISTING, ahjo_scheduled::LISTING];

#[tokio::test]
async fn mcp_lists_derived_scheduled_schemas_and_returns_the_structured_result() {
    let node = Node::start(AREAS, "").await.unwrap();
    let client = NodeClient::new(Some(&node.url())).unwrap();
    let rpc = |method, params| {
        client.request(
            Method::POST,
            "/mcp/scheduled",
            Some(json!({"jsonrpc":"2.0", "id":1, "method":method, "params":params})),
            None,
        )
    };
    let (answer, _) = rpc("tools/list", json!({"_meta": {"ahjo/outputs": true}}))
        .await
        .unwrap();
    let tools = answer["result"]["tools"].as_array().unwrap();
    let expected = [
        ("list", "scheduled_prompts"),
        ("show", "scheduled_prompt"),
        ("create", "scheduled_prompt"),
        ("edit", "scheduled_prompt"),
        ("copy", "scheduled_prompt"),
        ("pause", "scheduled_prompt"),
        ("resume", "scheduled_prompt"),
        ("send", "send"),
        ("delete", "deleted"),
        ("list_capabilities", "moves"),
        ("move_send", "scheduled_prompt"),
        ("show_session", "session"),
    ];
    assert_eq!(tools.len(), expected.len());
    for (verb, output_field) in expected {
        let name = format!("scheduled_{verb}");
        let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
        assert!(!tool["description"].as_str().unwrap().is_empty());
        let input = &tool["inputSchema"];
        assert_eq!(input["type"], "object");
        assert_eq!(input["additionalProperties"], false);
        assert!(!input["description"].as_str().unwrap().is_empty());
        for property in input["properties"]
            .as_object()
            .into_iter()
            .flat_map(|p| p.values())
        {
            assert!(!property["description"].as_str().unwrap().is_empty());
        }
        let output = &tool["outputSchema"];
        assert_eq!(output["type"], "object");
        assert!(output["properties"].get(output_field).is_some(), "{output}");
        for schema in [input, output] {
            let schema = schema.to_string();
            assert!(!schema.contains(r#""$ref""#), "{schema}");
            assert!(!schema.contains(r#""$defs""#), "{schema}");
        }
    }

    let (answer, _) = rpc("tools/call", json!({"name":"scheduled_list"}))
        .await
        .unwrap();
    let result = &answer["result"];
    assert_eq!(result["isError"], false);
    assert_eq!(result["structuredContent"]["scheduled_prompts"], json!([]));
    let text: Value = serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(result["structuredContent"], text);
    node.stop().await;
}

#[tokio::test]
async fn scheduled_create_help_and_argument_validation_come_from_the_request_type() {
    let node = Node::start(AREAS, "").await.unwrap();
    let url = node.url();
    let line = |words: &[&str]| {
        words
            .iter()
            .copied()
            .chain(["--node", &url])
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };

    let mut out = vec![];
    let error = cli::run(
        "scheduled",
        &line(&["create", "--session", "x", "--bogus", "1"]),
        &mut out,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(error.contains("unknown flag --bogus"), "{error}");
    let (_, accepted) = error.split_once("accepted fields: ").unwrap();
    let accepted = accepted.lines().next().unwrap();
    for field in [
        "name", "prompt", "sessions", "every", "cron", "timezone", "paused",
    ] {
        assert!(
            accepted
                .split(", ")
                .any(|flag| flag == format!("--{field}")),
            "{error}"
        );
    }
    node.fake_sessions().add("ops");
    let error = node
        .call(
            "scheduled_create",
            json!({
                "name": "nudge", "prompt": "wake up", "sessions": ["ops"], "every": 60, "bogus": 1
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, "invalid_argument");
    assert!(
        error.message.contains("unknown arguments: bogus"),
        "{error}"
    );
    assert!(error.message.contains("accepted fields:"), "{error}");
    assert_eq!(
        node.call("scheduled_list", json!({})).await.unwrap()["scheduled_prompts"],
        json!([])
    );

    assert_eq!(
        cli::run("scheduled", &line(&["create", "--help"]), &mut out)
            .await
            .unwrap(),
        0
    );
    let help = String::from_utf8(out).unwrap();
    for (field, description) in [
        ("<name>", "The name of the scheduled prompt."),
        ("<prompt>", "Pasted into each session"),
        ("<sessions>", "Session names"),
        ("--every", "Fire every this many minutes."),
        ("--cron", "Five cron fields"),
        ("--timezone", "IANA zone for cron and at."),
        ("--at", "Send once, at this time"),
        ("--paused", "Start paused."),
    ] {
        assert!(
            help.lines()
                .any(|line| line.trim_start().starts_with(field) && line.contains(description)),
            "{help}"
        );
    }
    assert!(help.contains("Example: ahjo scheduled create"), "{help}");

    let fake = node.fake_sessions();
    fake.add("alpha");
    fake.add("beta");
    let mut out = vec![];
    assert_eq!(
        cli::run(
            "scheduled",
            &line(&[
                "create", "nudge", "wake up", "alpha", "beta", "--every", "60", "--paused",
                "--json",
            ]),
            &mut out
        )
        .await
        .unwrap(),
        0
    );
    let made: Value = serde_json::from_slice(&out).unwrap();
    let prompt = &made["scheduled_prompt"];
    assert_eq!(prompt["targets"][0]["session_name"], "alpha");
    assert_eq!(prompt["targets"][1]["session_name"], "beta");
    assert_eq!(prompt["schedule"]["every_minutes"], 60);
    assert_eq!(prompt["paused"], true);
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_is_delivered_to_the_session_a_prompt_names() {
    let node = Node::start(AREAS, "").await.unwrap();
    let fake = node.fake_sessions();
    fake.add("alpha");
    fake.add_of("bob", "alpha");
    let made = node
        .call(
            "scheduled_create",
            json!({ "name": "nudge", "prompt": "wake up", "sessions": ["bob/alpha"], "every": 60 }),
        )
        .await
        .unwrap();
    let id = made["scheduled_prompt"]["id"].as_str().unwrap();
    node.call("scheduled_send", json!({ "id": id }))
        .await
        .unwrap();
    assert_eq!(
        fake.delivered(),
        [sessions::Delivered {
            session: "alpha".into(),
            text: "wake up".into(),
            enter: true
        }]
    );
    assert_eq!(fake.delivered().len(), 1, "only bob's alpha got it");

    let unknown = node
        .call(
            "scheduled_create",
            json!({ "name": "x", "prompt": "y", "sessions": ["nobody/alpha"], "every": 5 }),
        )
        .await;
    assert!(unknown.unwrap_err().message.contains("nobody"));
    let client = NodeClient::new(Some(&node.url())).unwrap();
    let error = client
        .request(
            Method::POST,
            "/api/call/scheduled_create",
            Some(json!({ "name": "x", "prompt": "y", "sessions": ["nobody/alpha"], "every": 5 })),
            None,
        )
        .await
        .unwrap_err();
    let error = error.downcast_ref::<ahjo_node_kit::NodeError>().unwrap();
    assert_eq!(error.status, StatusCode::BAD_REQUEST);
    assert_eq!(error.code, ahjo_scheduled_contract::TARGET_NOT_FOUND);
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_renamed_session_keeps_its_prompts_and_a_refusal_is_reported() {
    let node = Node::start(AREAS, "").await.unwrap();
    let fake = node.fake_sessions();
    fake.add("alpha");
    let made = node
        .call(
            "scheduled_create",
            json!({ "name": "nudge", "prompt": "hi", "sessions": ["alpha"], "every": 60 }),
        )
        .await
        .unwrap();
    let id = made["scheduled_prompt"]["id"].as_str().unwrap().to_owned();

    fake.rename("alpha", "beta");
    let mut shown = json!(null);
    for _ in 0..100 {
        shown = node.call("scheduled_list", json!({})).await.unwrap();
        if shown["scheduled_prompts"][0]["sessions"] == json!(["beta"]) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(
        shown["scheduled_prompts"][0]["sessions"],
        json!(["beta"]),
        "{shown}"
    );

    fake.refuse("beta");
    // The new name is listed just before the rename gives the prompt back;
    // until then a send is refused as a conflict, with nothing sent.
    let deadline = tokio::time::Instant::now() + ahjo_testkit::timeout(Duration::from_secs(10));
    while let Err(error) = node.call("scheduled_send", json!({ "id": id })).await {
        assert_eq!(error.code, ahjo_scheduled_contract::CONFLICT, "{error}");
        assert!(error.message.contains("already being modified"), "{error}");
        assert!(tokio::time::Instant::now() < deadline, "{error}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(fake.delivered().is_empty());
    let prompt = node
        .call("scheduled_show", json!({ "id": id }))
        .await
        .unwrap();
    assert!(
        prompt["scheduled_prompt"]["recent_sends"]
            .to_string()
            .contains("refused"),
        "{prompt}"
    );
    node.stop().await;
}

/// A prompt is aimed at a session, not at its name: when that session is
/// closed and another takes its name, nothing is typed into the newcomer.
/// The prompt is held, says why, and is aimed again by saving it.
#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_never_types_into_another_session_that_took_its_name() {
    let node = Node::start(AREAS, "").await.unwrap();
    let fake = node.fake_sessions();
    fake.add("ops");
    let made = node
        .call(
            "scheduled_create",
            json!({ "name": "nudge", "prompt": "deploy now", "sessions": ["ops"], "every": 60 }),
        )
        .await
        .unwrap();
    let id = made["scheduled_prompt"]["id"].as_str().unwrap().to_owned();

    fake.close("ops");
    fake.add("ops");
    let refused = node.call("scheduled_send", json!({ "id": id })).await;
    assert!(fake.delivered().is_empty(), "typed into another session");
    let why = refused.unwrap_err().message;
    assert!(why.contains("ops is another session"), "{why}");
    let listed = node.call("scheduled_list", json!({})).await.unwrap();
    let held = listed["scheduled_prompts"][0]["held"].as_str().unwrap();
    assert!(held.contains("Edit the prompt"), "{listed}");

    node.call("scheduled_edit", json!({ "id": id, "sessions": ["ops"] }))
        .await
        .unwrap();
    let shown = node
        .call("scheduled_show", json!({ "id": id }))
        .await
        .unwrap();
    assert!(shown["scheduled_prompt"].get("held").is_none(), "{shown}");
    node.call("scheduled_send", json!({ "id": id }))
        .await
        .unwrap();
    assert_eq!(
        fake.delivered().len(),
        1,
        "saved again, it is the new ops's"
    );
    node.stop().await;
}

/// After the tmux server restarts (a reboot) every session is new and ids
/// begin again: a prompt follows its sessions' names onto the new server
/// without being held, and is tied to the new session there.
#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_follows_its_session_onto_a_restarted_server() {
    let node = Node::start(AREAS, "").await.unwrap();
    let fake = node.fake_sessions();
    fake.add("alpha");
    let before = fake.add("ops");
    let made = node
        .call(
            "scheduled_create",
            json!({ "name": "nudge", "prompt": "morning", "sessions": ["ops"], "every": 60 }),
        )
        .await
        .unwrap();
    let id = made["scheduled_prompt"]["id"].as_str().unwrap().to_owned();

    fake.restart();
    let after = fake.add("ops");
    assert_ne!(before, after, "the new server gave ops another id");
    node.call("scheduled_send", json!({ "id": id }))
        .await
        .unwrap();
    assert_eq!(fake.delivered().len(), 1, "sent to ops on the new server");
    let shown = node
        .call("scheduled_show", json!({ "id": id }))
        .await
        .unwrap();
    assert!(shown["scheduled_prompt"].get("held").is_none(), "{shown}");

    // Tied to the new ops now: another session taking its name on this
    // same server is still not typed into.
    fake.close("ops");
    fake.add("ops");
    let refused = node.call("scheduled_send", json!({ "id": id })).await;
    assert!(
        refused
            .unwrap_err()
            .message
            .contains("ops is another session")
    );
    assert_eq!(fake.delivered().len(), 1);
    node.stop().await;
}

/// The session a send went to is found by its pane: renamed it is still
/// it, one of several is told from the others, and another session that
/// took the name, or a restarted server's, is never answered with
/// (ahjo-t7lk).
#[tokio::test(flavor = "multi_thread")]
async fn a_sends_session_is_the_one_it_went_to_or_none() {
    let node = Node::start(AREAS, "").await.unwrap();
    let fake = node.fake_sessions();
    let (ops, logs) = (fake.add("ops"), fake.add("logs"));
    let made = node
        .call(
            "scheduled_create",
            json!({ "name": "nudge", "prompt": "morning", "sessions": ["ops", "logs"], "every": 60 }),
        )
        .await
        .unwrap();
    let id = made["scheduled_prompt"]["id"].as_str().unwrap().to_owned();
    let sent = node
        .call("scheduled_send", json!({ "id": id }))
        .await
        .unwrap();
    let send = sent["send"]["id"].as_str().unwrap().to_owned();
    let shown = |session: &'static str| {
        let args = json!({ "id": id, "send": send, "session": session });
        let node = &node;
        async move {
            node.call("scheduled_show_session", args)
                .await
                .map(|found| found["session"].as_str().unwrap().to_owned())
                .map_err(|e| (e.code, e.message))
        }
    };
    assert_eq!(shown("ops").await.unwrap(), ops);
    assert_eq!(shown("logs").await.unwrap(), logs);
    assert_eq!(
        shown("beta").await.unwrap_err().0,
        ahjo_scheduled_contract::TARGET_NOT_FOUND
    );

    // Renamed, with another session under the old name.
    fake.rename("ops", "ops-old");
    let other = fake.add("ops");
    assert_ne!(other, ops);
    assert_eq!(shown("ops").await.unwrap(), ops);

    // Closed, while the other still has its name.
    fake.close("ops-old");
    let (code, why) = shown("ops").await.unwrap_err();
    assert_eq!(code, ahjo_scheduled_contract::TARGET_NOT_FOUND);
    assert!(why.contains("has closed"), "{why}");

    // The server restarts: its panes are numbered from the start again.
    fake.restart();
    fake.add("ops");
    fake.add("logs");
    let (_, why) = shown("logs").await.unwrap_err();
    assert!(why.contains("restarted"), "{why}");
    node.stop().await;
}

/// The node says which targets' names another session has now, so the
/// Scheduled page marks only those (ahjo-yde): after tmux restarts, the
/// session that has the name on the new server is the one the next send
/// sends to and is not marked; on the same server a newcomer is.
#[tokio::test(flavor = "multi_thread")]
async fn the_node_says_which_targets_another_session_has_taken() {
    let node = Node::start(AREAS, "").await.unwrap();
    let fake = node.fake_sessions();
    fake.add("ops");
    fake.add("logs");
    let made = node
        .call(
            "scheduled_create",
            json!({ "name": "nudge", "prompt": "morning", "sessions": ["ops", "logs"], "every": 60 }),
        )
        .await
        .unwrap();
    let id = made["scheduled_prompt"]["id"].as_str().unwrap().to_owned();
    let ops = made["scheduled_prompt"]["targets"][0].clone();
    let ops = serde_json::from_value::<ahjo_scheduled_contract::Target>(ops)
        .unwrap()
        .label();
    // As the page lists them: every prompt in full.
    let listed = || async {
        let body = node
            .call("scheduled_list", json!({ "full": true }))
            .await
            .unwrap();
        body["scheduled_prompts"][0]["replaced"].clone()
    };
    assert_eq!(listed().await, Value::Null, "nothing replaced yet");

    fake.restart();
    fake.add("ops");
    fake.add("logs");
    assert_eq!(
        listed().await,
        Value::Null,
        "a restarted server's ops is ours"
    );
    let shown = node
        .call("scheduled_show", json!({ "id": id }))
        .await
        .unwrap();
    assert!(
        shown["scheduled_prompt"].get("replaced").is_none(),
        "{shown}"
    );

    // Tied to the new server at the send; then another ops takes the name.
    node.call("scheduled_send", json!({ "id": id }))
        .await
        .unwrap();
    fake.close("ops");
    fake.add("ops");
    assert_eq!(listed().await, json!([ops]));
    let shown = node
        .call("scheduled_show", json!({ "id": id }))
        .await
        .unwrap();
    assert_eq!(
        shown["scheduled_prompt"]["replaced"],
        json!([ops]),
        "{shown}"
    );
    node.stop().await;
}

/// The list's order does not matter: scheduled listed first still reaches
/// the sessions; with no area providing them it is refused, saying so.
#[tokio::test(flavor = "multi_thread")]
async fn scheduled_finds_the_sessions_wherever_they_are_listed_and_says_when_none_are() {
    let first: &[Listing] = &[ahjo_scheduled::LISTING, sessions::LISTING];
    let node = Node::start(first, "").await.unwrap();
    node.fake_sessions().add("alpha");
    let made = node
        .call(
            "scheduled_create",
            json!({ "name": "nudge", "prompt": "wake up", "sessions": ["alpha"], "every": 60 }),
        )
        .await
        .unwrap();
    let id = made["scheduled_prompt"]["id"].as_str().unwrap();
    node.call("scheduled_send", json!({ "id": id }))
        .await
        .unwrap();
    assert_eq!(node.fake_sessions().delivered().len(), 1);
    node.stop().await;

    let alone: &[Listing] = &[ahjo_scheduled::LISTING];
    let error = match Node::start(alone, "").await {
        Ok(_) => panic!("scheduled started without sessions"),
        Err(error) => format!("{error:#}"),
    };
    assert!(error.contains("starting scheduled"), "{error}");
    assert!(error.contains("no area on this node provides"), "{error}");
}

/// With `[scheduled] moves = true`, a send moved through the app's path
/// is read in full over MCP, as the command line and a connector call,
/// without saying so; the app's path, not saying it reads changed sends,
/// is given the prompt held with words to update.
#[tokio::test(flavor = "multi_thread")]
async fn the_command_line_reads_a_moved_send_and_an_app_that_does_not_is_told_to_update() {
    let node = Node::start(AREAS, "[scheduled]\nmoves = true\n")
        .await
        .unwrap();
    node.fake_sessions().add("alpha");
    let client = NodeClient::new(Some(&node.url())).unwrap();
    let app = |name: &str, args: Value| {
        let path = format!("/api/call/{name}");
        let client = &client;
        async move { client.request(Method::POST, &path, Some(args), None).await }
    };
    let (caps, _) = app("scheduled_list_capabilities", json!({})).await.unwrap();
    assert_eq!(caps["moves"], json!(true));
    let made = node
        .call(
            "scheduled_create",
            json!({ "name": "daily", "prompt": "morning", "sessions": ["alpha"],
                "cron": "0 10 * * *", "timezone": "UTC" }),
        )
        .await
        .unwrap();
    let p = &made["scheduled_prompt"];
    let id = p["id"].as_str().unwrap().to_string();
    // The send after the next, so none comes due while the test runs.
    let next: jiff::Timestamp = p["next_send"].as_str().unwrap().parse().unwrap();
    let nominal = next + jiff::SignedDuration::from_hours(24);
    let to = nominal + jiff::SignedDuration::from_hours(1);
    let (moved, _) = app(
        "scheduled_move_send",
        json!({ "id": id, "nominal": nominal, "effective": nominal,
            "updated_at": p["updated_at"], "to": to, "by": "user" }),
    )
    .await
    .unwrap();
    assert_eq!(
        moved["scheduled_prompt"]["changed_sends"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let shown = node
        .call("scheduled_show", json!({ "id": id }))
        .await
        .unwrap();
    assert_eq!(
        shown["scheduled_prompt"]["changed_sends"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let (old, _) = app("scheduled_show", json!({ "id": id })).await.unwrap();
    assert!(old["scheduled_prompt"].get("changed_sends").is_none());
    assert_eq!(
        old["scheduled_prompt"]["held"],
        json!(ahjo_scheduled_contract::UPDATE_AHJO)
    );
    let refused = app("scheduled_pause", json!({ "id": id }))
        .await
        .unwrap_err();
    let refused = refused.downcast_ref::<ahjo_node_kit::NodeError>().unwrap();
    assert_eq!(refused.status, StatusCode::CONFLICT);
    assert_eq!(refused.code, ahjo_scheduled_contract::UPDATE_REQUIRED);
    node.call("scheduled_pause", json!({ "id": id }))
        .await
        .unwrap();
    node.stop().await;
}
