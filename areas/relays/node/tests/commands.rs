use ahjo_node_kit::{Built, Listing, NodeClient, Setup};
use ahjo_testkit::{node::Node, sessions};
use serde_json::{Value, json};

fn lab(setup: &Setup) -> anyhow::Result<Built> {
    ahjo_relays::build_with_executor(setup, Some(Box::new(ahjo_relay_engine::LabExecutor)))
}
const LAB: Listing = Listing {
    build: &lab,
    ..ahjo_relays::LISTING
};
const EXPECTED: &[&str] = &[
    "relay_list",
    "relay_list_repositories",
    "relay_list_archives",
    "relay_delete_archive",
    "relay_show",
    "relay_validate",
    "relay_create",
    "relay_list_examples",
    "relay_export",
    "relay_apply",
    "relay_edit",
    "relay_list_comments",
    "relay_list_history",
    "relay_comment",
    "relay_annotate",
    "relay_reply",
    "relay_resolve",
    "layout_show",
    "layout_edit",
    "relay_arrange",
    "relay_delete",
    "relay_run",
    "run_list",
    "run_show",
    "run_wait",
    "run_approve",
    "run_reject",
    "run_pick",
    "run_resume",
    "run_abort",
    "run_land",
    "run_delete",
    "run_read",
];

/// The relay's revision as it is now, for an edit.
async fn rev(node: &Node, relay: &str) -> i64 {
    node.call("relay_show", json!({"relay":relay,"full":true}))
        .await
        .unwrap()["relay"]["rev"]
        .as_i64()
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn cli_updates_step_environment_and_home_clears_it() {
    let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, LAB], "")
        .await
        .unwrap();
    let folder = node.dir().join("relays/relays");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("hello.relay.toml"),
        include_str!("fixtures/solo-lab.relay.toml"),
    )
    .unwrap();

    for (environment, expected) in [("remote/linux", "remote/linux"), ("home", "")] {
        let change = json!({"update_step":{"id":"fmn_work","node":environment}});
        let args = vec![
            "edit".into(),
            "hello".into(),
            "--rev".into(),
            rev(&node, "hello").await.to_string(),
            "--changes".into(),
            change.to_string(),
            "--node".into(),
            format!("{}/", node.url()),
            "--json".into(),
        ];
        let mut output = Vec::new();
        assert_eq!(
            ahjo_node_kit::cli::run("relay", &args, &mut output)
                .await
                .unwrap(),
            0
        );
        let response: serde_json::Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(
            response["relay"]["step"][0]["node"].as_str().unwrap_or(""),
            expected
        );
    }
    let error = node
        .call(
            "relay_edit",
            json!({"relay":"hello","rev":rev(&node, "hello").await,"changes":[{"update_step":{"id":"fmn_work","device":"remote/linux"}}]}),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, "invalid_argument");
    let place = "unknown arguments: changes.0.update_step.device;";
    assert!(error.message.starts_with(place), "{error}");
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn run_wait_and_show_explain_a_code_gate_send_back() {
    let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, LAB], "")
        .await
        .unwrap();
    let relay = include_str!("fixtures/solo-lab.relay.toml")
        .replace("to = \"end_done:in\"", "to = \"gate_review:in\"")
        + r#"
[[gate]]
id = "gate_review"
title = "Noise check"
kinds = ["code"]
check = "output_contains"
check_version = "1"
check_value = "UI-CHECK: CLEAN"

[[end]]
id = "end_rejected"
title = "Sent back"
outcome = "rejected"

[[wire]]
id = "edge_pass"
from = "gate_review:pass"
to = "end_done:in"

[[wire]]
id = "edge_fail"
from = "gate_review:fail"
to = "end_rejected:in"
"#;
    let folder = node.dir().join("relays/relays");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("hello.relay.toml"), relay).unwrap();
    let finding = "Remove the duplicate heading.\nKeep the Save action.";
    let started = node
        .call(
            "relay_run",
            json!({"relay":"hello","inputs":{"brief":finding}}),
        )
        .await
        .unwrap();
    let run = started["run_id"].as_str().unwrap();
    let waited = node
        .call("run_wait", json!({"run":run,"until":"final","timeout":60}))
        .await
        .unwrap();
    let shown = node.call("run_show", json!({"run":run})).await.unwrap();
    assert_eq!(waited["outcome"], "final");
    assert_eq!(waited["status"], "sent_back");
    assert_eq!(shown["state"]["status"], "sent_back");
    assert_eq!(shown["state"]["final"], true);
    assert_eq!(shown["sent_back"], waited["sent_back"]);
    assert_eq!(shown["why"], waited["why"]);
    let sent_back = &shown["sent_back"];
    assert_eq!(sent_back["gate_id"], "gate_review");
    assert_eq!(sent_back["gate_title"], "Noise check");
    assert_eq!(sent_back["end_id"], "end_rejected");
    assert!(
        sent_back["reason"]
            .as_str()
            .unwrap()
            .contains("does not contain")
    );
    assert!(
        sent_back["findings"].as_str().unwrap().contains(finding),
        "{sent_back}"
    );
    for verb in ["wait", "show"] {
        let args = [verb.to_owned(), run.to_owned(), "--node".into(), node.url()];
        let mut output = Vec::new();
        let exit = ahjo_node_kit::cli::run("run", &args, &mut output)
            .await
            .unwrap();
        assert_eq!(exit, 0);
        let output = String::from_utf8(output).unwrap();
        assert!(
            output.contains("Sent back by Noise check (gate_review)"),
            "{output}"
        );
        for line in finding.lines() {
            assert!(output.contains(line), "{output}");
        }
    }
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn command_list_and_coded_failures() {
    assert_eq!(ahjo_relays::LISTING.commands, EXPECTED);
    let agent_commands: Vec<_> = ahjo_harness::LISTING
        .commands
        .iter()
        .copied()
        .filter(|name| name.starts_with("agent_"))
        .collect();
    assert_eq!(
        agent_commands,
        [
            "agent_list",
            "agent_show",
            "agent_create",
            "agent_edit",
            "agent_record",
            "agent_delete"
        ]
    );
    let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, LAB], "")
        .await
        .unwrap();
    for &command in EXPECTED {
        let args = match command {
            "relay_list"
            | "relay_list_repositories"
            | "relay_list_archives"
            | "relay_list_examples" => {
                json!({"unexpected":true})
            }
            "run_list" => json!({"relay":9}),
            _ => json!({}),
        };
        let error = node.call(command, args).await.unwrap_err();
        let code = if command == "relay_export" {
            "bad_request"
        } else {
            "invalid_argument"
        };
        assert_eq!(error.code, code, "{command}: {error}");
    }
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn relay_command_schemas_and_cli_help_match_the_document_surface() {
    let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, LAB], "")
        .await
        .unwrap();
    let client = NodeClient::new(Some(&node.url())).unwrap();
    let (answer, _) = client
        .request(
            axum::http::Method::POST,
            "/mcp/relays",
            Some(json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{"_meta":{"ahjo/outputs":true}}})),
            None,
        )
        .await
        .unwrap();
    let tools = answer["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), EXPECTED.len());
    for name in EXPECTED {
        let tool = tools.iter().find(|tool| tool["name"] == *name).unwrap();
        assert_eq!(tool["inputSchema"]["additionalProperties"], false, "{name}");
        assert!(tool["outputSchema"].is_object(), "{tool}");
        let error = node
            .call(name, json!({"unexpected": true}))
            .await
            .unwrap_err();
        assert_eq!(error.code, "invalid_argument", "{name}: {error}");
        assert!(
            error.message.contains("unknown arguments: unexpected"),
            "{error}"
        );
    }

    fn has_field_enum(schema: &serde_json::Value, field: &str, values: &[&str]) -> bool {
        if let Some(property) = schema["properties"].get(field) {
            let values = json!(values);
            if property["enum"] == values || property["items"]["enum"] == values {
                return true;
            }
        }
        match schema {
            serde_json::Value::Object(fields) => fields
                .values()
                .any(|child| has_field_enum(child, field, values)),
            serde_json::Value::Array(items) => items
                .iter()
                .any(|child| has_field_enum(child, field, values)),
            _ => false,
        }
    }

    let command_schema =
        |name| &tools.iter().find(|tool| tool["name"] == name).unwrap()["inputSchema"];
    let comment = &command_schema("relay_comment")["properties"];
    assert!(comment.get("on").is_some());
    assert!(comment.get("target").is_none());
    let apply = &command_schema("relay_apply")["properties"]["document"];
    assert_eq!(apply["type"], "string");
    assert_eq!(apply["contentMediaType"], "application/toml");
    assert_eq!(apply["x-ahjo-cli-file"], true);
    let document = &apply["contentSchema"];
    let change = &command_schema("relay_edit")["properties"]["changes"];
    let vocabulary: &[(&str, &[&str])] = &[
        ("formation", &["", "solo", "peer", "orchestrated"]),
        ("kinds", &["code", "judge", "user"]),
        ("outcome", &["", "done", "desk", "rejected"]),
        ("kind", &["", "text", "file", "folder"]),
        ("user_channel", &["", "notify", "session"]),
        ("when_spent", &["", "stop", "best", "fail"]),
        (
            "harness",
            &[
                "",
                "claude-code",
                "openai-codex",
                "pi",
                "grok-build",
                "antigravity",
                "freehand",
            ],
        ),
        (
            "effort",
            &["", "low", "medium", "high", "xhigh", "max", "ultra"],
        ),
    ];
    for (field, values) in vocabulary {
        assert!(
            has_field_enum(document, field, values),
            "relay_apply {field}"
        );
        assert!(has_field_enum(change, field, values), "relay_edit {field}");
    }

    let address = format!("{}/", node.url());
    let mut output = Vec::new();
    let help = ["--node".into(), address.clone()];
    assert_eq!(
        ahjo_node_kit::cli::run("relay", &help, &mut output)
            .await
            .unwrap(),
        0
    );
    let help = String::from_utf8(output).unwrap();
    for verb in [
        "create",
        "show",
        "edit",
        "export",
        "apply",
        "delete-archive",
    ] {
        assert!(
            help.lines()
                .any(|line| line.split_whitespace().take(3).eq(["ahjo", "relay", verb])),
            "{help}"
        );
    }
    let index = ahjo_node_kit::cli::index(Some(&address)).await.unwrap();
    assert!(
        !index
            .lines()
            .any(|line| line.split_whitespace().next() == Some("gate")),
        "{index}"
    );
    let run_verbs: Vec<_> = index
        .lines()
        .find_map(|line| {
            let mut words = line.split_whitespace();
            (words.next() == Some("run")).then(|| words.collect())
        })
        .unwrap();
    assert_eq!(
        run_verbs,
        [
            "list", "show", "wait", "approve", "reject", "pick", "resume", "abort", "land",
            "delete", "read"
        ]
    );
    for (noun, verb) in [
        ("relay", "new"),
        ("relay", "inspect"),
        ("relay", "wire"),
        ("step", "run"),
        ("end", "create"),
        ("limit", "create"),
        ("gate", "create"),
        ("gate", "approve"),
        ("gate", "request"),
        ("run", "status"),
    ] {
        let args = [
            verb.into(),
            "--node".into(),
            address.clone(),
            "--help".into(),
        ];
        let error = ahjo_node_kit::cli::run(noun, &args, &mut Vec::new())
            .await
            .unwrap_err();
        assert!(
            error.downcast_ref::<ahjo_node_kit::cli::Usage>().is_some(),
            "{error}"
        );
    }
    node.stop().await;
}

/// Every example relay_list_examples offers is one relay_create starts from.
#[tokio::test(flavor = "multi_thread")]
async fn each_listed_example_starts_a_relay() {
    let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, LAB], "")
        .await
        .unwrap();
    let listed = node.call("relay_list_examples", json!({})).await.unwrap();
    let examples = listed["examples"].as_array().unwrap();
    assert!(!examples.is_empty(), "{listed}");
    for (at, example) in examples.iter().enumerate() {
        let name = example["name"].as_str().unwrap();
        let slug = format!("from-example-{at}");
        node.call("relay_create", json!({"slug": slug, "example": name}))
            .await
            .unwrap_or_else(|error| panic!("{name}: {error:?}"));
        node.call("relay_show", json!({"relay": slug}))
            .await
            .unwrap_or_else(|error| panic!("{name}: {error:?}"));
    }
    node.stop().await;
}

/// A copy is the whole relay as it stands, its cards where they were
/// placed, and is nobody else's: its own id and name, its own edits.
#[tokio::test(flavor = "multi_thread")]
async fn a_copied_relay_keeps_its_board_and_leaves_the_original() {
    let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, LAB], "")
        .await
        .unwrap();
    let call = |name: &'static str, args: serde_json::Value| {
        let node = &node;
        async move { node.call(name, args).await.unwrap() }
    };
    call(
        "relay_create",
        json!({"slug":"pair","title":"Pair","example":"write-and-review"}),
    )
    .await;
    let original = call("relay_show", json!({"relay":"pair","full":true})).await;
    let step = original["relay"]["step"][0]["id"].clone();
    call(
        "layout_edit",
        json!({"relay":"pair","change":{"cards":[{"id":step,"x":1234,"y":567}]}}),
    )
    .await;
    let original = call("relay_show", json!({"relay":"pair","full":true})).await;
    let placed = call("layout_show", json!({"relay":"pair"})).await;

    for name in ["Pair copy", "Pair copy 2"] {
        let made = call("relay_create", json!({"slug":"", "copy_of":"pair"})).await;
        let slug = made["created"].clone();
        let copy = call("relay_show", json!({"relay":slug,"full":true})).await;
        assert_eq!(copy["relay"]["title"], name);
        assert_ne!(copy["relay"]["id"], original["relay"]["id"]);
        for part in ["input_card", "step", "gate", "end", "wire"] {
            assert_eq!(copy["relay"][part], original["relay"][part], "{part}");
        }
        let layout = call("layout_show", json!({"relay":slug})).await;
        assert_eq!(layout["layout"]["card"], placed["layout"]["card"]);
        assert_eq!(layout["layout"]["by_hand"], placed["layout"]["by_hand"]);
        assert_eq!(layout["layout"]["relay_id"], copy["relay"]["id"]);
    }
    assert_eq!(
        call("relay_show", json!({"relay":"pair","full":true})).await["relay"],
        original["relay"]
    );
    for args in [
        json!({"slug":"", "copy_of":"pair","steps":"Write"}),
        json!({"slug":"", "copy_of":"nowhere"}),
    ] {
        assert!(node.call("relay_create", args).await.is_err());
    }
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn relay_edit_rejects_an_unknown_agent_and_uses_work_in_both_brief_operations() {
    let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, LAB], "")
        .await
        .unwrap();
    node.call(
        "relay_create",
        json!({"slug":"pair","example":"write-and-review"}),
    )
    .await
    .unwrap();
    let inspect = || node.call("relay_show", json!({"relay":"pair","full":true}));
    let before = inspect().await.unwrap();
    let step = &before["relay"]["step"][0];
    let id = &step["id"];
    let change = json!({"staff_seat":{
        "step_id": id, "seat_id": step["seat"][0]["id"],
        "role": "planner", "harness": "claude-code", "effort": "high"
    }});
    let error = node
        .call(
            "relay_edit",
            json!({"relay":"pair","rev":rev(&node, "pair").await,"changes":[change]}),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, "invalid_argument");
    assert_eq!(
        error.message,
        "unknown arguments: changes.0.staff_seat.role; accepted fields in changes.0.staff_seat: step_id, seat_id, agent, harness, model, effort",
    );
    // A step has a title, and a seat in it has none.
    let change = json!({"restore_card":{"step":{"id":"back","title":"Back",
        "seat":[{"id":"s","label":"Agent","title":"Planner"}]}}});
    let error = node
        .call(
            "relay_edit",
            json!({"relay":"pair","rev":rev(&node, "pair").await,"changes":[change]}),
        )
        .await
        .unwrap_err();
    let place = "unknown arguments: changes.0.restore_card.step.seat.0.title; \
                 accepted fields in changes.0.restore_card.step.seat.0: id, label,";
    assert!(error.message.starts_with(place), "{}", error.message);
    let args = vec![
        "edit".into(),
        "pair".into(),
        "--rev".into(),
        rev(&node, "pair").await.to_string(),
        "--changes".into(),
        change.to_string(),
        "--node".into(),
        format!("{}/", node.url()),
        "--json".into(),
    ];
    let mut output = Vec::new();
    let exit = ahjo_node_kit::cli::run("relay", &args, &mut output)
        .await
        .unwrap();
    assert_eq!(exit, 1);
    assert!(output.is_empty());
    assert_eq!(inspect().await.unwrap(), before);

    for (change, work) in [
        (
            json!({"set_brief":{"step_id":id,"issue":"ahjo-2"}}),
            "ahjo-2",
        ),
        (
            json!({"edit_step":{"id":id,"title":step["title"],"brief":{"issue":"ahjo-3"}}}),
            "ahjo-3",
        ),
    ] {
        node.call(
            "relay_edit",
            json!({"relay":"pair","rev":rev(&node, "pair").await,"changes":[change]}),
        )
        .await
        .unwrap();
        assert_eq!(
            inspect().await.unwrap()["relay"]["step"][0]["brief"]["issue"],
            work
        );
    }
    for change in [
        json!({"set_brief":{"step_id":id,"bead_id":"ahjo-2"}}),
        json!({"edit_step":{"id":id,"title":step["title"],"brief":{"bead_id":"ahjo-2"}}}),
    ] {
        let error = node
            .call(
                "relay_edit",
                json!({"relay":"pair","rev":rev(&node, "pair").await,"changes":[change]}),
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, "invalid_argument");
        assert!(
            error.message.contains("bead_id") && error.message.contains("issue"),
            "{error}"
        );
    }
    let mut help = Vec::new();
    let args = vec![
        "edit".into(),
        "--help".into(),
        "--node".into(),
        format!("{}/", node.url()),
    ];
    assert_eq!(
        ahjo_node_kit::cli::run("relay", &args, &mut help)
            .await
            .unwrap(),
        0,
    );
    let help = String::from_utf8(help).unwrap();
    assert!(
        help.contains("edit_step {id, title, brief{goal, repository, issue, files[], links[]}}")
    );
    assert!(help.contains("set_brief {step_id, goal, repository, issue, files[], links[]}"));
    assert!(!help.contains("bead_id"));

    node.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn author_and_run_with_tools() {
    let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, LAB], "")
        .await
        .unwrap();
    assert!(node.call("relay_list", json!({})).await.unwrap()["relays"].is_array());
    node.call("relay_create", json!({"slug":"demo","title":"Demo"}))
        .await
        .unwrap();
    let copied = node
        .call(
            "relay_create",
            json!({"slug":"pair","example":"write-and-review"}),
        )
        .await
        .unwrap();
    assert_eq!(
        copied["steps"],
        json!([{"id":"step_write","title":"Write"},{"id":"step_review","title":"Review"}])
    );
    assert_eq!(
        node.call("relay_show", json!({"relay":"demo"}))
            .await
            .unwrap()["title"],
        "Demo"
    );
    assert!(
        node.call("relay_validate", json!({"relay":"demo"}))
            .await
            .unwrap()["errors"]
            .is_array()
    );
    let edited = node
        .call(
            "relay_edit",
            json!({"relay":"demo","rev":rev(&node, "demo").await,"changes":[{"create_input_card":{"title":"Start","goal":"Work"}}]}),
        )
        .await
        .unwrap();
    use ahjo_relays_contract::commands::{AddedCard, RelayEdited};
    let receipt: RelayEdited = serde_json::from_value(edited).unwrap();
    let Some(AddedCard::InputCard(card)) = receipt.added else {
        panic!("missing new Input card")
    };
    let id = &card.id;
    assert!(!id.is_empty());
    let annotation = node
        .call("relay_annotate", json!({"relay":"demo","text":"intent"}))
        .await
        .unwrap();
    assert_eq!(
        (
            &annotation["comment"]["on"],
            &annotation["comment"]["replies"][0]["text"]
        ),
        (&json!("relay"), &json!("intent"))
    );
    assert_eq!(
        node.call("relay_list_comments", json!({"relay":"demo"}))
            .await
            .unwrap()["comments"]["comments"][0]["replies"][0]["text"],
        "intent"
    );
    assert!(
        node.call("layout_show", json!({"relay":"demo"}))
            .await
            .unwrap()["layout"]["card"]
            .is_array()
    );
    assert_eq!(
        node.call(
            "layout_edit",
            json!({"relay":"demo","change":{"cards":[{"id":id,"x":10,"y":20}]}})
        )
        .await
        .unwrap()["layout"]["card"][0]["x"],
        10
    );
    // Who chose the places goes with the places, and nothing else.
    for change in [
        json!({"by_hand":false}),
        json!({"wires":[],"by_hand":false}),
        json!({"cards":[{"id":id,"x":1,"y":2}],"wires":[],"by_hand":true}),
        json!({"arrange":true,"cards":[{"id":id,"x":1,"y":2}],"by_hand":false}),
    ] {
        let refused = node
            .call("layout_edit", json!({"relay":"demo","change":change}))
            .await
            .unwrap_err();
        assert!(
            refused.message.contains("by_hand goes with cards"),
            "{refused}"
        );
    }
    let folder = node.dir().join("relays/relays");
    std::fs::write(
        folder.join("hello.relay.toml"),
        include_str!("fixtures/solo-lab.relay.toml"),
    )
    .unwrap();
    let path = folder.join("admission-findings.relay.toml");
    let source = include_str!("fixtures/admission-findings.relay.toml");
    std::fs::write(
        &path,
        source.replacen("harness = \"claude-code\"", "harness = \"wrong\"", 1),
    )
    .unwrap();
    let unknown_harness = node
        .call("relay_run", json!({"relay":"admission-findings"}))
        .await
        .unwrap_err();
    assert_eq!(unknown_harness.code, "invalid_definition_source");
    assert!(
        unknown_harness.message.contains("harness") && unknown_harness.message.contains("wrong")
    );
    std::fs::write(path, source).unwrap();
    let rejected = node
        .call("relay_run", json!({"relay":"admission-findings"}))
        .await
        .unwrap_err();
    assert_eq!(rejected.code, "run_admission_failed");
    assert!(
        rejected.message.contains("missing_input")
            && rejected.message.contains("step_without_seats")
    );
    let started = node
        .call(
            "relay_run",
            json!({"relay":"hello","inputs":{"brief":"hi"}}),
        )
        .await
        .unwrap();
    let run = started["run_id"].as_str().unwrap();
    assert!(node.call("run_list", json!({})).await.unwrap()["runs"].is_array());
    let waited = node
        .call("run_wait", json!({"run":run,"until":"final","timeout":60}))
        .await
        .unwrap();
    assert_eq!(waited["outcome"], "final");
    assert!(waited["outputs"].is_array());
    assert_eq!(
        node.call("run_show", json!({"run":run})).await.unwrap()["state"]["run_id"],
        run
    );
    let logs = node
        .call("run_show", json!({"run":run,"events":true}))
        .await
        .unwrap();
    let step_event = logs["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["card_id"] == "fmn_work")
        .expect("a step's event");
    assert!(
        !step_event["step"].as_str().unwrap_or("").is_empty(),
        "a log line names its step: {step_event}"
    );
    let valid = node
        .call("relay_validate", json!({"relay":"hello"}))
        .await
        .unwrap();
    assert_eq!(
        (&valid["valid"], &valid["summary"]),
        (&json!(true), &json!("valid"))
    );
    assert!(
        node.call("run_show", json!({"run":run,"seats":true}))
            .await
            .unwrap()["seats"]
            .is_array()
    );
    // A durable, resumable run: copy the engine's actual snapshots from the
    // completed run, then record a shutdown block for a fresh run id.
    let runs = node.dir().join("relays/runs");
    let original = ahjo_relay_engine::Ledger::new(runs.join(format!("{run}.ndjson")), run);
    let mut first = original.read().unwrap().remove(0);
    first.run_id.clear();
    let resumed = "run_resume_test";
    for suffix in ["snapshot.toml", "bindings.toml"] {
        std::fs::copy(
            runs.join(format!("{run}.{suffix}")),
            runs.join(format!("{resumed}.{suffix}")),
        )
        .unwrap();
    }
    let ledger = ahjo_relay_engine::Ledger::new(runs.join(format!("{resumed}.ndjson")), resumed);
    ledger.create(first).unwrap();
    let blocked = ahjo_relay_engine::RunEvent {
        kind: "run_blocked".into(),
        timestamp: "2026-01-01T00:00:00Z".into(),
        data: json!({"code":"coordinator_shutdown","resume_allowed":true})
            .as_object()
            .unwrap()
            .clone(),
        ..Default::default()
    };
    ledger.append(blocked).unwrap();
    let response = node
        .call("run_resume", json!({"run":resumed}))
        .await
        .unwrap();
    assert_eq!(response["run"]["run_id"], resumed);
    assert!(
        ledger
            .read()
            .unwrap()
            .iter()
            .any(|event| event.kind == "run_resumed")
    );
    let step = node
        .call(
            "relay_run",
            json!({"relay":"hello","from":"fmn_work","inputs":{"brief":"hi"}}),
        )
        .await
        .unwrap();
    assert!(step["run_id"].is_string());
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn gate_and_abort_commands_act_on_pending_runs() {
    use ahjo_relay_engine::{Ledger, RunEvent};
    let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, LAB], "")
        .await
        .unwrap();
    let event = |kind: &str| RunEvent {
        kind: kind.into(),
        actor: "agent:test".into(),
        timestamp: "2026-01-01T00:00:00Z".into(),
        ..Default::default()
    };
    for (run, verb, pick, actor_arg, expected) in [
        (
            "run_approve",
            "approve",
            false,
            Some("agent:alice"),
            "agent:alice",
        ),
        (
            "run_reject",
            "reject",
            false,
            Some("agent:bob"),
            "agent:bob",
        ),
        ("run_pick", "pick", true, Some("agent:carol"), "agent:carol"),
        ("run_approve_default", "approve", false, None, "agent:ahjo"),
        ("run_reject_default", "reject", false, None, "agent:ahjo"),
        ("run_pick_default", "pick", true, None, "agent:ahjo"),
        (
            "run_approve_empty",
            "approve",
            false,
            Some(""),
            "agent:ahjo",
        ),
    ] {
        let ledger = Ledger::new(
            node.dir().join("relays/runs").join(format!("{run}.ndjson")),
            run,
        );
        ledger.create(event("run_started")).unwrap();
        let mut evaluating = event("gate_evaluating");
        evaluating.gate_id = "review".into();
        ledger.append(evaluating).unwrap();
        let mut request = event("user_input_requested");
        request.gate_id = "review".into();
        if pick {
            request.data = json!({"pick":{"candidates":[1,2]}})
                .as_object()
                .unwrap()
                .clone();
        }
        ledger.append(request).unwrap();
        let mut args: Vec<String> = [verb, run, "review", "--seq", "3"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        if pick {
            args.extend(["--attempt".into(), "1".into()]);
        }
        if let Some(actor) = actor_arg {
            args.extend(["--actor".into(), actor.into()]);
        }
        args.extend(["--node".into(), format!("{}/", node.url()), "--json".into()]);
        let mut output = Vec::new();
        assert_eq!(
            ahjo_node_kit::cli::run("run", &args, &mut output)
                .await
                .unwrap(),
            0,
            "{args:?}"
        );
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&output).unwrap()["run_id"],
            run
        );
        let events = ledger.read().unwrap();
        let decision = events
            .iter()
            .find(|e| e.kind == "user_verdict_recorded")
            .unwrap();
        assert_eq!(decision.actor, expected, "{verb}");
        assert_eq!(decision.data["decided_by"], expected, "{verb}");
        if !pick {
            assert_eq!(
                decision.data["verdict"],
                if verb == "approve" { "pass" } else { "fail" }
            );
        }
    }
    // An abort records whoever aborted, and no reason it was not given.
    for (id, actor, expected) in [
        ("run_abort", None, "agent:ahjo"),
        ("run_abort_agent", Some("writer"), "agent:writer"),
        ("run_abort_user", Some("user"), "user"),
    ] {
        let ledger = Ledger::new(node.dir().join(format!("relays/runs/{id}.ndjson")), id);
        ledger.create(event("run_started")).unwrap();
        assert_eq!(
            node.call("run_abort", json!({"run":id, "actor":actor}))
                .await
                .unwrap()["run"]["status"],
            "canceled"
        );
        let events = ledger.read().unwrap();
        let canceled = events.iter().find(|e| e.kind == "run_canceled").unwrap();
        assert_eq!(canceled.actor, expected);
        assert_eq!(canceled.data["reason"], "");
    }
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repository_run_can_be_landed() {
    let root = ahjo_testkit::fresh_dir("relay-checkout");
    let git = |args: &[&str]| {
        let output = ahjo_testkit::git()
            .arg("-C")
            .arg(&root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "-b", "main"]);
    git(&["config", "user.name", "Test"]);
    git(&["config", "user.email", "test@example.invalid"]);
    std::fs::write(root.join("readme"), "test\n").unwrap();
    git(&["add", "readme"]);
    git(&["commit", "-m", "initial"]);
    let config = format!("[relays]\nrepositories = {{ \"example/project\" = {root:?} }}\n");
    let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, LAB], &config)
        .await
        .unwrap();
    let folder = node.dir().join("relays/relays");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("hello.relay.toml"),
        include_str!("fixtures/solo-lab.relay.toml"),
    )
    .unwrap();
    let start = node
        .call(
            "relay_run",
            json!({"relay":"hello","repository":"example/project","inputs":{"brief":"hi"}}),
        )
        .await
        .unwrap();
    let run = start["run_id"].as_str().unwrap();
    assert_eq!(
        node.call("run_wait", json!({"run":run,"until":"final","timeout":60}))
            .await
            .unwrap()["outcome"],
        "final"
    );
    // Its step starts again from where it started, recording which run.
    let refused = node
        .call("relay_run", json!({"relay":"hello","rerun_of":run}))
        .await
        .unwrap_err();
    assert!(refused.message.contains("--from"), "{}", refused.message);
    let again = node
        .call(
            "relay_run",
            json!({"relay":"hello","from":"Work","rerun_of":run}),
        )
        .await
        .unwrap();
    let again = again["run_id"].as_str().unwrap();
    assert_eq!(
        node.call(
            "run_wait",
            json!({"run":again,"until":"final","timeout":60})
        )
        .await
        .unwrap()["status"],
        "succeeded"
    );
    let state = &node.call("run_show", json!({"run":again})).await.unwrap()["state"];
    assert_eq!(state["rerun_of"], run);
    assert_eq!(state["repository"], "example/project");
    node.call("run_land", json!({"run":again,"force":true}))
        .await
        .unwrap();
    node.call("run_delete", json!({"run":again})).await.unwrap();
    // A repository run keeps its branch until it is landed.
    let kept = node
        .call("run_delete", json!({"run":run}))
        .await
        .unwrap_err();
    assert!(kept.message.contains("land it first"), "{}", kept.message);
    assert_eq!(
        node.call("run_land", json!({"run":run,"force":true}))
            .await
            .unwrap()["landed"],
        true
    );
    node.call("run_delete", json!({"run":run})).await.unwrap();
    assert!(node.call("run_show", json!({"run":run})).await.is_err());
    assert!(
        node.call("run_list", json!({})).await.unwrap()["runs"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    node.stop().await;
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relay_built_through_commands_stays_arranged() {
    let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, LAB], "")
        .await
        .unwrap();
    let call = |name: &'static str, args: serde_json::Value| {
        let node = &node;
        async move { node.call(name, args).await.unwrap() }
    };
    let made = call(
        "relay_create",
        json!({"slug":"line","steps":"Write; Review"}),
    )
    .await;
    let shown = call("relay_show", json!({"relay":"line","full":true})).await;
    let shown = &shown["relay"];
    let places = |layout: &serde_json::Value| {
        let mut v: Vec<(String, i64, i64)> = layout["layout"]["card"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| {
                (
                    n["id"].as_str().unwrap().to_owned(),
                    n["x"].as_i64().unwrap(),
                    n["y"].as_i64().unwrap(),
                )
            })
            .collect();
        v.sort();
        v
    };
    let built = places(&call("layout_show", json!({"relay":"line"})).await);
    assert_eq!(built.len(), 4);
    let arranged = places(&call("relay_arrange", json!({"relay":"line"})).await);
    assert_eq!(
        built, arranged,
        "the commands left it as Arrange lays it out"
    );
    // Read left to right: Start, Write, Review, Done.
    let x = |id: &str| built.iter().find(|p| p.0 == id).unwrap().1;
    let ids = [
        shown["input_card"][0]["id"].as_str().unwrap(),
        made["steps"][0]["id"].as_str().unwrap(),
        made["steps"][1]["id"].as_str().unwrap(),
        shown["end"][0]["id"].as_str().unwrap(),
    ];
    assert!(ids.windows(2).all(|w| x(w[0]) < x(w[1])));
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cli_uses_the_same_relay_commands() {
    let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, LAB], "")
        .await
        .unwrap();
    let mut output = Vec::new();
    let args = vec![
        "create".to_string(),
        "demo".to_string(),
        "--node".to_string(),
        format!("{}/", node.url()),
        "--json".to_string(),
    ];
    assert_eq!(
        ahjo_node_kit::cli::run("relay", &args, &mut output)
            .await
            .unwrap(),
        0
    );
    let result: serde_json::Value = serde_json::from_slice(&output).unwrap();
    // A receipt, not the graph, with the commands that read the rest,
    // aimed at the node named.
    assert_eq!(result["created"], "demo");
    assert!(result.get("relay").is_none());
    assert_eq!(
        result["next"][0],
        format!("ahjo relay show --node {}/ demo", node.url())
    );
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cli_lists_and_removes_deleted_relay_archives() {
    let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, LAB], "")
        .await
        .unwrap();
    node.call(
        "relay_create",
        json!({"slug":"archived","title":"Archived"}),
    )
    .await
    .unwrap();
    node.call(
        "relay_edit",
        json!({"relay":"archived","rev":rev(&node, "archived").await,"changes":[{"create_input_card":{"title":"Start","goal":"Work"}}]}),
    )
    .await
    .unwrap();
    node.call(
        "relay_comment",
        json!({"relay":"archived","text":"Keep this comment"}),
    )
    .await
    .unwrap();
    async fn cli(node: &Node, args: &[&str]) -> serde_json::Value {
        let mut args: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
        args.extend(["--node".into(), format!("{}/", node.url()), "--json".into()]);
        let mut output = Vec::new();
        assert_eq!(
            ahjo_node_kit::cli::run("relay", &args, &mut output)
                .await
                .unwrap(),
            0,
            "{args:?}"
        );
        serde_json::from_slice(&output).unwrap()
    }
    let mut help = Vec::new();
    let args = vec![
        "delete".into(),
        "--help".into(),
        "--node".into(),
        format!("{}/", node.url()),
    ];
    assert_eq!(
        ahjo_node_kit::cli::run("relay", &args, &mut help)
            .await
            .unwrap(),
        0
    );
    let help = String::from_utf8(help).unwrap();
    assert!(
        help.contains("archive") && help.contains("delete-archive"),
        "{help}"
    );
    let deletion = cli(&node, &["delete", "archived"]).await;
    let archive = deletion["deletion"]["archive_id"].as_str().unwrap();
    assert!(
        cli(&node, &["list"]).await["relays"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let listed = cli(&node, &["list-archives"]).await;
    let record = listed["archives"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["archive_id"] == archive)
        .unwrap();
    assert_eq!(record["slug"], "archived");
    assert_eq!(record["relay"], true);
    assert_eq!(record["layout"], true);
    assert_eq!(record["comments"], true);
    // Reusing the slug must not let purging the earlier archive remove the
    // new definition, its comments, or any run history.
    node.call(
        "relay_create",
        json!({"slug":"archived","title":"Replacement"}),
    )
    .await
    .unwrap();
    let comments = node.dir().join("relays/comments/archived.comments.toml");
    assert!(!comments.exists());
    node.call(
        "relay_comment",
        json!({"relay":"archived","text":"Replacement comment"}),
    )
    .await
    .unwrap();
    assert!(comments.exists());
    let run_dir = node.dir().join("relays/runs");
    std::fs::create_dir_all(&run_dir).unwrap();
    std::fs::write(run_dir.join("keep-history"), "unrelated run").unwrap();
    let removed = cli(&node, &["delete-archive", "archived", archive]).await;
    assert_eq!(removed["removed"]["archive_id"], archive);
    assert!(
        cli(&node, &["list-archives"]).await["archives"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        node.call("relay_show", json!({"relay":"archived"}))
            .await
            .unwrap()["title"],
        "Replacement"
    );
    assert!(
        std::fs::read_to_string(&comments)
            .unwrap()
            .contains("Replacement comment")
    );
    assert_eq!(
        std::fs::read_to_string(run_dir.join("keep-history")).unwrap(),
        "unrelated run"
    );
    node.stop().await;
}

/// An agent told to finish a relay reads it in one answer, with every
/// comment beside what it is on, then answers and resolves the comments it
/// took up.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_picks_up_a_relay_from_its_comments() {
    let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, LAB], "")
        .await
        .unwrap();
    node.call(
        "relay_create",
        json!({"slug":"ship","example":"plan-build-check"}),
    )
    .await
    .unwrap();
    let on =
        |target: &str, text: &str| json!({"relay":"ship","on":target,"text":text,"author":"user"});
    node.call("relay_annotate", on("", "Ship it\nby Friday"))
        .await
        .unwrap();
    let mut ids = Vec::new();
    for (target, text) in [
        ("", "Name the owner"),
        ("Build", "Small commits"),
        ("Build", "Run the tests"),
        ("lim_hour", "An hour is plenty"),
        ("Plan->Build", "The plan, as a file"),
    ] {
        let written = node.call("relay_comment", on(target, text)).await.unwrap();
        ids.push(written["comment"]["id"].as_str().unwrap().to_owned());
    }
    let read = node
        .call("relay_show", json!({"relay":"ship"}))
        .await
        .unwrap();
    // The annotation is never open.
    assert_eq!(read["open_comments"], 5, "{read}");
    assert_eq!(read["about"][0]["kind"], "annotation");
    assert_eq!(read["about"][0]["replies"][0]["text"], "Ship it\nby Friday");
    assert_eq!(read["about"][1]["open"], true);
    let steps: Vec<_> = read["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["n"].clone(), s["id"].as_str().unwrap()))
        .collect();
    assert_eq!(
        steps,
        [
            (json!(1), "step_plan"),
            (json!(2), "step_build"),
            (json!(3), "gate_checks")
        ]
    );
    let build = &read["steps"][1]["comments"];
    assert_eq!(build[0]["replies"][0]["text"], "Small commits");
    assert_eq!(build[1]["replies"][0]["text"], "Run the tests");
    assert_eq!(read["steps"][2]["fail"], "back to 2 Build");
    assert_eq!(
        read["limits"][0]["comments"][0]["replies"][0]["text"],
        "An hour is plenty"
    );
    assert_eq!(read["wires"][0]["wire"], "Plan -> Build");
    assert_eq!(
        read["wires"][0]["comments"][0]["replies"][0]["author"],
        "user"
    );

    // Two comments on one step: a reply keeps the first open, resolving
    // the second leaves the first as it was.
    let (small, tests) = (&ids[1], &ids[2]);
    let asked = node
        .call(
            "relay_reply",
            json!({"relay":"ship","comment_id":small,"text":"One per step?","author":"claude-7"}),
        )
        .await
        .unwrap();
    assert_eq!(
        (
            &asked["comment"]["on"],
            &asked["comment"]["open"],
            &asked["comment"]["replies"][1]["author"]
        ),
        (&json!("step_build"), &json!(true), &json!("agent:claude-7"))
    );
    let resolved = node
        .call(
            "relay_resolve",
            json!({"relay":"ship","comment_id":tests,"text":"Added a check step","author":"claude-7"}),
        )
        .await
        .unwrap();
    assert_eq!(resolved["comment"]["open"], false);
    let read = node
        .call("relay_show", json!({"relay":"ship"}))
        .await
        .unwrap();
    assert_eq!(read["open_comments"], 4);
    let build = &read["steps"][1]["comments"];
    assert_eq!(
        (&build[0]["open"], &build[1].get("open")),
        (&json!(true), &None)
    );
    assert_eq!(build[1]["replies"][1]["resolves"], true);
    // A later reply opens it again.
    node.call(
        "relay_reply",
        json!({"relay":"ship","comment_id":tests,"text":"One more thing","author":"user"}),
    )
    .await
    .unwrap();
    let read = node
        .call("relay_show", json!({"relay":"ship"}))
        .await
        .unwrap();
    assert_eq!(read["open_comments"], 5);
    // An annotation is never open, so it is never resolved.
    let annotation = read["about"][0]["id"].as_str().unwrap();
    let refused = node
        .call(
            "relay_resolve",
            json!({"relay":"ship","comment_id":annotation,"text":"Done","author":"claude-7"}),
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, "bad_request");

    // Only the author changes a reply; anyone may answer it.
    let mine = asked["reply_id"].as_str().unwrap();
    let theirs = read["steps"][1]["comments"][0]["replies"][0]["id"]
        .as_str()
        .unwrap();
    let changed = |text: &str| {
        node.call(
            "relay_reply",
            json!({"relay":"ship","comment_id":small,"reply_id":mine,"text":text,"author":"claude-7"}),
        )
    };
    let edited = changed("One commit per step?").await.unwrap();
    // Unchanged, the receipt still names the reply.
    let again = changed("One commit per step?").await.unwrap();
    assert_eq!(
        (&edited["reply_id"], &again["reply_id"]),
        (&json!(mine), &json!(mine))
    );
    assert_eq!(again["document"]["etag"], edited["document"]["etag"]);
    // Changing a reply takes the name it was written under.
    let nameless = node
        .call(
            "relay_reply",
            json!({"relay":"ship","comment_id":small,"reply_id":mine,"delete":true}),
        )
        .await
        .unwrap_err();
    assert_eq!(nameless.code, "bad_request");
    assert!(nameless.message.contains("--author"), "{nameless:?}");
    let refused = node
        .call(
            "relay_reply",
            json!({"relay":"ship","comment_id":small,"reply_id":theirs,"text":"Mine now","author":"claude-7"}),
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, "comment_author_mismatch");
    node.call(
        "relay_reply",
        json!({"relay":"ship","comment_id":small,"reply_id":mine,"delete":true,"author":"claude-7"}),
    )
    .await
    .unwrap();
    let missing = node
        .call("relay_comment", on("Nowhere", "lost"))
        .await
        .unwrap_err();
    assert_eq!(missing.code, "not_found");
    node.stop().await;
}

/// A relay sketched from rough steps reads in their order, from the
/// Input to Done, with what it is for as an annotation.
#[tokio::test(flavor = "multi_thread")]
async fn a_relay_is_sketched_from_rough_steps() {
    let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, LAB], "")
        .await
        .unwrap();
    node.call(
        "relay_create",
        json!({"slug":"digest","steps":"Collect\nGroup; Write\n\n","about":"A Monday digest"}),
    )
    .await
    .unwrap();
    let read = node
        .call("relay_show", json!({"relay":"digest"}))
        .await
        .unwrap();
    let order: Vec<_> = (read["steps"].as_array().unwrap().iter())
        .map(|s| (s["step"].as_str().unwrap(), s["next"].as_str().unwrap()))
        .collect();
    assert_eq!(
        order,
        [
            ("Collect", "2 Group"),
            ("Group", "3 Write"),
            ("Write", "end (done)")
        ],
        "{read}"
    );
    assert_eq!(read["input"][0]["next"], "1 Collect");
    assert_eq!(read["about"][0]["kind"], "annotation");
    assert_eq!(read["about"][0]["replies"][0]["text"], "A Monday digest");
    assert_eq!(read["open_comments"], 0);
    let mixed = node
        .call(
            "relay_create",
            json!({"slug":"both","steps":"One","example":"write-and-review"}),
        )
        .await
        .unwrap_err();
    assert_eq!(mixed.code, "bad_request");
    assert!(
        node.call("relay_show", json!({"relay":"both"}))
            .await
            .is_err()
    );
    node.stop().await;
}

/// A sketch as long as a person might type is made whole and laid out as
/// Arrange lays it out, every card in a place of its own.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_sketch_is_made_whole_and_arranged() {
    let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, LAB], "")
        .await
        .unwrap();
    for count in [15, 60] {
        let slug = format!("long{count}");
        let steps: Vec<_> = (1..=count).map(|i| format!("Step {i}")).collect();
        let made = node
            .call(
                "relay_create",
                json!({"slug":slug,"steps":steps.join("\n")}),
            )
            .await
            .unwrap();
        assert_eq!(made["steps"].as_array().unwrap().len(), count, "{made}");
        let read = node
            .call("relay_show", json!({"relay":slug}))
            .await
            .unwrap();
        let last = read["steps"].as_array().unwrap().last().unwrap().clone();
        assert_eq!(last["next"], "end (done)", "{read}");
        let nodes = |layout: serde_json::Value| {
            let mut v: Vec<(String, i64, i64)> = (layout["layout"]["card"].as_array())
                .unwrap()
                .iter()
                .map(|n| {
                    let id = n["id"].as_str().unwrap().to_owned();
                    (id, n["x"].as_i64().unwrap(), n["y"].as_i64().unwrap())
                })
                .collect();
            v.sort();
            v
        };
        let built = nodes(
            node.call("layout_show", json!({"relay":slug}))
                .await
                .unwrap(),
        );
        // The Input, every step and Done.
        assert_eq!(built.len(), count + 2);
        let arranged = nodes(
            node.call("relay_arrange", json!({"relay":slug}))
                .await
                .unwrap(),
        );
        assert_eq!(built, arranged, "a sketch is left as Arrange lays it out");
        let mut places: Vec<_> = built.iter().map(|(_, x, y)| (x, y)).collect();
        places.sort();
        places.dedup();
        assert_eq!(places.len(), built.len(), "two cards share a place");
    }
    node.stop().await;
}

/// A sketch that cannot be finished leaves nothing behind, and the error
/// says the relay was not created.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_sketch_leaves_no_relay() {
    let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, LAB], "")
        .await
        .unwrap();
    // The steps are made first; the annotation, too large to keep, fails
    // last.
    let failed = node
        .call(
            "relay_create",
            json!({"slug":"half","steps":"Collect\nWrite","about":"x".repeat(70 * 1024)}),
        )
        .await
        .unwrap_err();
    assert_eq!(failed.code, "comment_too_large", "{failed:?}");
    assert!(
        failed.message.contains("the relay was not created"),
        "{failed:?}"
    );
    let missing = node
        .call("relay_show", json!({"relay":"half"}))
        .await
        .unwrap_err();
    assert_eq!(missing.code, "not_found");
    let archives = node.call("relay_list_archives", json!({})).await.unwrap();
    assert_eq!(archives["archives"], json!([]), "{archives}");
    // The name is free again.
    node.call("relay_create", json!({"slug":"half","steps":"Collect"}))
        .await
        .unwrap();
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn relay_edit_batches_commit_once_or_leave_the_relay_and_layout_untouched() {
    let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, LAB], "")
        .await
        .unwrap();
    node.call("relay_create", json!({"slug":"batch","title":"Original"}))
        .await
        .unwrap();

    let inspect = || node.call("relay_show", json!({"relay":"batch","full":true}));
    let layout = || node.call("layout_show", json!({"relay":"batch"}));
    let before = inspect().await.unwrap();
    let before_layout = layout().await.unwrap();
    let rev = before["relay"]["rev"].as_i64().unwrap();

    for (second, code, message) in [
        (
            json!({"create_end":{"outcome":"invalid"}}),
            "invalid_argument",
            "change at index 1: unknown variant `invalid`, expected one of ``, `done`, `desk`, `rejected`; accepted fields: relay, rev, changes, updated_by, etag",
        ),
        (
            json!({"create_end":{"unexpected":null}}),
            "invalid_argument",
            "unknown arguments: changes.1.create_end.unexpected; accepted fields in changes.1.create_end: title, outcome, x, y",
        ),
    ] {
        let error = node
            .call("relay_edit", json!({"relay":"batch","rev":rev,"changes":[{"create_step":{"title":"Work","x":10,"y":20}}, second, {"title":"New"}]}))
            .await
            .unwrap_err();
        assert_eq!(error.code, code);
        assert_eq!(error.message, message);
        assert_eq!(inspect().await.unwrap(), before);
        assert_eq!(layout().await.unwrap(), before_layout);
    }

    let changes = json!([
        {"create_step":{"title":"Work","x":10,"y":20}},
        {"create_end":{"title":"Done","x":100,"y":200}},
        {"title":"New"}
    ]);
    let args = [
        "edit".into(),
        "batch".into(),
        "--rev".into(),
        rev.to_string(),
        "--changes".into(),
        changes.to_string(),
        "--node".into(),
        format!("{}/", node.url()),
        "--json".into(),
    ];
    let mut output = Vec::new();
    assert_eq!(
        ahjo_node_kit::cli::run("relay", &args, &mut output)
            .await
            .unwrap(),
        0
    );
    let after: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(after["relay"]["rev"], rev + 1);
    assert_eq!(after["relay"]["title"], "New");
    assert_eq!(after["relay"]["step"][0]["title"], "Work");
    assert_eq!(after["relay"]["end"][0]["title"], "Done");
    assert_eq!(inspect().await.unwrap()["relay"], after["relay"]);

    let after_layout = layout().await.unwrap();
    assert_eq!(after_layout["layout"]["relay_rev"], rev + 1);
    let nodes = after_layout["layout"]["card"].as_array().unwrap();
    for (id, x, y) in [
        (&after["relay"]["step"][0]["id"], 10, 20),
        (&after["relay"]["end"][0]["id"], 100, 200),
    ] {
        assert!(
            nodes
                .iter()
                .any(|node| node["id"] == *id && node["x"] == x && node["y"] == y)
        );
    }
    let stale = node
        .call(
            "relay_edit",
            json!({"relay":"batch","rev":rev,"changes":changes}),
        )
        .await
        .unwrap_err();
    assert_eq!(stale.code, "conflict");
    assert_eq!(
        stale.message,
        format!(
            "batch changed since: it is at rev {} and the edit at rev {rev}; read it again with ahjo relay show batch --full",
            rev + 1
        )
    );
    assert_eq!(layout().await.unwrap(), after_layout);
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn relay_show_resolves_seat_settings_and_names_the_session() {
    let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, LAB], "")
        .await
        .unwrap();
    node.call(
        "relay_create",
        json!({"slug":"seat-demo","example":"write-and-review"}),
    )
    .await
    .unwrap();

    node.call(
        "relay_edit",
        json!({"relay":"seat-demo","rev":rev(&node, "seat-demo").await,"changes":[{"staff_seat":{
            "step_id":"step_write", "seat_id":"seat_write", "agent":"builder"
        }}]}),
    )
    .await
    .unwrap();

    let before = node
        .call("relay_show", json!({"relay":"seat-demo","full":true}))
        .await
        .unwrap();
    for change in [
        json!({"name_agent":{"step_id":"step_write","seat_id":"seat_write","agent":"legacy"}}),
        json!({"staff_seat":{"step_id":"step_write","seat_id":"seat_write","agent_id":"builder"}}),
    ] {
        let error = node
            .call(
                "relay_edit",
                json!({"relay":"seat-demo","rev":rev(&node, "seat-demo").await,"changes":[change]}),
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, "invalid_argument");
        assert_eq!(
            node.call("relay_show", json!({"relay":"seat-demo","full":true}))
                .await
                .unwrap(),
            before
        );
    }

    let summary = node
        .call("relay_show", json!({"relay":"seat-demo"}))
        .await
        .unwrap();
    let step = summary["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["id"] == "step_write")
        .unwrap();
    let seat = &step["seats"][0];
    assert_eq!(seat["id"], "seat_write");
    assert_eq!(seat["agent"], "builder");
    assert_eq!(seat["harness"], "claude-code");
    assert_eq!(seat["model"], "");
    assert_eq!(seat["effort"], "medium");
    assert_eq!(seat["session"], "seatdemo-write-<run>");

    let mut stdout = Vec::new();
    let args = vec![
        "show".into(),
        "seat-demo".into(),
        "--json".into(),
        "--node".into(),
        format!("{}/", node.url()),
    ];
    assert_eq!(
        ahjo_node_kit::cli::run("relay", &args, &mut stdout)
            .await
            .unwrap(),
        0
    );
    let cli: serde_json::Value = serde_json::from_slice(&stdout).unwrap();
    assert_eq!(cli["steps"], summary["steps"]);

    node.call(
        "relay_edit",
        json!({"relay":"seat-demo","rev":rev(&node, "seat-demo").await,"changes":[{"staff_seat":{
            "step_id":"step_write", "seat_id":"seat_write", "agent":"builder",
            "harness":"openai-codex", "effort":"ultra"
        }}]}),
    )
    .await
    .unwrap();
    let error = node
        .call(
            "relay_edit",
            json!({"relay":"seat-demo","rev":rev(&node, "seat-demo").await,"changes":[{"update_step":{"id":"step_write","fresh":true}}]}),
        )
        .await
        .unwrap_err();
    assert!(error.to_string().contains("fresh"));
    let summary = node
        .call("relay_show", json!({"relay":"seat-demo"}))
        .await
        .unwrap();
    let step = summary["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["id"] == "step_write")
        .unwrap();
    assert!(step.get("fresh").is_none());
    assert_eq!(step["seats"][0]["agent"], "builder");
    assert_eq!(step["seats"][0]["harness"], "openai-codex");
    assert_eq!(step["seats"][0]["effort"], "ultra");
    assert_eq!(step["seats"][0]["session"], "seatdemo-write-<run>");
    node.stop().await;
}

/// A run that cannot be read is named beside the others, whatever part of
/// them was asked for; a chat gets the first few.
#[tokio::test(flavor = "multi_thread")]
async fn runs_that_cannot_be_read_are_named_in_the_list() {
    let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, LAB], "")
        .await
        .unwrap();
    let folder = node.dir().join("relays/runs");
    std::fs::create_dir_all(&folder).unwrap();
    let started = json!({
        "ts": "2026-12-01T00:00:00Z", "run_id": "run_a", "seq": 1, "type": "run_started",
        "actor": "user", "relay_id": "rly_a", "data": {"relay_slug": "a"},
    });
    std::fs::write(folder.join("run_a.ndjson"), format!("{started}\n")).unwrap();
    let list = async |args: Value| node.call("run_list", args).await.unwrap();
    assert!(list(json!({})).await.get("unread").is_none());
    for n in 0..7 {
        std::fs::write(folder.join(format!("run_torn{n}.ndjson")), "torn").unwrap();
    }
    let every = [
        json!({}),
        json!({"relay": "another"}),
        json!({"from": 4_000_000_000_000_u64}),
        json!({"limit": 1}),
        json!({"full": true}),
    ];
    for args in every {
        let listed = list(args.clone()).await;
        let unread = listed["unread"].as_array().unwrap();
        assert_eq!(unread.len(), 7, "{args}: {listed}");
        assert_eq!(unread[0]["run_id"], "run_torn0");
        assert_eq!(
            unread[0]["why"],
            "run_torn0.ndjson, line 1, column 5: cut off before its end. Repair it, or move the \
             run's files (run_torn0.*) out of the relays' runs folder"
        );
        let folder = node.dir().display().to_string();
        assert!(!listed.to_string().contains(&folder), "{listed}");
    }
    let listed = list(json!({})).await;
    assert_eq!(
        (&listed["total"], listed["runs"].as_array().unwrap().len()),
        (&json!(1), 1)
    );
    let short = list(json!({"full": false})).await;
    assert_eq!(short["unread"].as_array().unwrap().len(), 5, "{short}");
    let said = short["shortened"].as_str().unwrap();
    assert!(
        said.contains("2 more runs that could not be read: full"),
        "{said}"
    );
    // Why never quotes the file, which holds what the agents were told.
    let typed = started.to_string().replace("\"user\"", "[\"sk-secret\"]");
    let typed = typed
        .replace("run_a", "run_0")
        .replace("\"seq\":1", "\"seq\":\"sk-secret\"");
    std::fs::write(folder.join("run_0.ndjson"), format!("{typed}\n")).unwrap();
    for args in [json!({}), json!({"full": false})] {
        let listed = list(args).await;
        let why = listed["unread"][0]["why"].as_str().unwrap();
        assert!(why.starts_with("run_0.ndjson, line 1, column "), "{why}");
        assert!(
            why.contains(": a field is missing or has the wrong type. Repair it"),
            "{why}"
        );
        assert!(!listed.to_string().contains("sk-secret"), "{listed}");
    }
    node.stop().await;
}

/// Pages of the newest first, when asked for them; without a limit all, the
/// oldest first, as before there were pages (ahjo-90yz).
#[tokio::test(flavor = "multi_thread")]
async fn runs_are_listed_in_pages_when_asked() {
    let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, LAB], "")
        .await
        .unwrap();
    let folder = node.dir().join("relays/runs");
    std::fs::create_dir_all(&folder).unwrap();
    for n in 0..5 {
        let started = json!({
            "ts": format!("2026-12-0{}T00:00:00Z", n + 1), "run_id": format!("run_{n}"), "seq": 1,
            "type": "run_started", "actor": "user", "relay_id": "rly_a", "data": {"relay_slug": "a"},
        });
        std::fs::write(
            folder.join(format!("run_{n}.ndjson")),
            format!("{started}\n"),
        )
        .unwrap();
    }
    let list = async |args: Value| {
        let listed = node.call("run_list", args).await.unwrap();
        let runs = listed["runs"].as_array().unwrap().iter();
        let ids: Vec<String> = runs
            .map(|run| run["run_id"].as_str().unwrap().replace("run_", ""))
            .collect();
        assert_eq!(listed["total"], 5, "{listed}");
        (ids.concat(), listed["next_cursor"].clone())
    };
    assert_eq!(list(json!({})).await, ("01234".into(), Value::Null));
    let (page, next) = list(json!({"limit": 2})).await;
    assert_eq!(page, "43");
    let (page, next) = list(json!({"limit": 2, "cursor": next})).await;
    assert_eq!(page, "21");
    let last = list(json!({"limit": 2, "cursor": next})).await;
    assert_eq!(last, ("0".into(), Value::Null));
    for wrong in [json!({"limit": 0}), json!({"cursor": "run_9"})] {
        let error = node.call("run_list", wrong).await.unwrap_err();
        assert_eq!(error.code, "bad_request", "{error}");
    }
    node.stop().await;
}
