//! The brain's commands as a person and an agent call them: on the command
//! line, over MCP and by name.
use ahjo_node_kit::product::{self, BRAIN, Instance};
use ahjo_node_kit::{NodeClient, cli};
use ahjo_testkit::brain::{connected, git, pages};
use ahjo_testkit::node::Node;
use axum::http::Method;
use serde_json::json;

async fn run(node: &Node, args: &[&str]) -> (i32, String) {
    let mut full = vec!["--node".to_string(), format!("{}/", node.url())];
    full.extend(args.iter().map(|s| s.to_string()));
    let mut out = Vec::new();
    let status = cli::run("brain", &full, &mut out).await.unwrap();
    (status, String::from_utf8(out).unwrap())
}

#[tokio::test]
async fn brain_commands_save_and_read_changes() {
    assert_eq!(
        ahjo_brain::LISTING.commands,
        &[
            "brain_search",
            "brain_read",
            "brain_write",
            "brain_delete",
            "brain_list_collections",
            "brain_list_changes",
            "brain_list_collection",
            "brain_send",
            "brain_sync",
            "brain_list_days",
            "brain_list_filed",
        ]
    );
    let root = pages(
        "brain-commands-pages",
        &[
            ("notes/page.md", "# First\n"),
            ("other/older.md", "# Older\n"),
        ],
    );
    let base = git(&root, &["rev-parse", "HEAD"]);
    let dir = connected("brain-commands", &root);
    let brain = Instance::find(BRAIN, Some("main")).unwrap();
    let server = product::serve(&brain, &[ahjo_brain_server::LISTING]);
    let server = server.await.unwrap();
    let node = Node::start_in(
        dir,
        &[ahjo_brain::LISTING, ahjo_testkit::sessions::LISTING],
        "",
    )
    .await
    .unwrap();
    let client = NodeClient::new(Some(&node.url())).unwrap();
    let (answer, _) = client
        .request(
            Method::POST,
            "/mcp/brain",
            Some(json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{"_meta":{"ahjo/outputs":true}}})),
            None,
        )
        .await
        .unwrap();
    let tools = answer["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 11);
    for (name, output_field) in [
        ("brain_search", "results"),
        ("brain_read", "body"),
        ("brain_write", "commit"),
        ("brain_delete", "commit"),
        ("brain_list_collections", "collections"),
        ("brain_list_changes", "changes"),
        ("brain_send", "sent"),
        ("brain_list_collection", "pages"),
        ("brain_sync", "pages"),
        ("brain_list_days", "days"),
        ("brain_list_filed", "filed"),
    ] {
        let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
        assert_eq!(tool["inputSchema"]["additionalProperties"], false, "{name}");
        assert_eq!(tool["outputSchema"]["type"], "object", "{name}");
        assert!(
            tool["outputSchema"]["properties"]
                .get(output_field)
                .is_some(),
            "{tool}"
        );
        let error = node
            .call(name, json!({"unknown_input":"unused"}))
            .await
            .unwrap_err();
        assert_eq!(error.code, "invalid_argument", "{name}");
        assert!(error.message.contains("unknown_input"), "{name}: {error}");
    }
    let (_, help) = run(&node, &[]).await;
    for verb in [
        "search",
        "read",
        "write",
        "list-collections",
        "list-changes",
        "send",
    ] {
        assert!(help.contains(&format!("ahjo brain {verb}")), "{help}");
    }
    let (status, search) = run(&node, &["search", "First"]).await;
    assert_eq!(status, 0);
    assert!(
        search.contains("notes/page.md") && search.contains("First"),
        "{search}"
    );
    let (status, read) = run(&node, &["read", "notes/page.md"]).await;
    assert_eq!(status, 0);
    assert!(read.contains("# First"), "{read}");
    let sessions = node.fake_sessions();
    sessions.add("alpha");
    let (status, sent) = run(&node, &["send", "notes/page.md", "alpha"]).await;
    assert_eq!(status, 0, "{sent}");
    let file = root.canonicalize().unwrap().join("notes/page.md");
    assert_eq!(
        sessions.delivered(),
        vec![ahjo_testkit::sessions::Delivered {
            session: "alpha".into(),
            text: format!("brain page {}", file.display()),
            enter: true,
        }]
    );
    assert_eq!(
        node.call(
            "brain_send",
            json!({"path":"notes/missing.md", "session":"alpha"})
        )
        .await
        .unwrap_err()
        .code,
        "not_found"
    );
    assert_eq!(
        node.call(
            "brain_send",
            json!({"path":"notes/page.md", "session":"missing"})
        )
        .await
        .unwrap_err()
        .code,
        "not_found"
    );
    let (status, output) = run(
        &node,
        &[
            "write",
            "notes/page.md",
            "--text",
            "# Updated\n",
            "--summary",
            "Shelve update",
            "--base",
            &base,
        ],
    )
    .await;
    assert_eq!(status, 0, "{output}");
    assert!(output.contains("Shelve update"), "{output}");
    assert_eq!(
        std::fs::read_to_string(root.join("notes/page.md")).unwrap(),
        "# Updated\n"
    );
    assert_eq!(git(&root, &["rev-list", "--count", "HEAD"]), "2");
    assert_eq!(git(&root, &["log", "-1", "--format=%s"]), "Shelve update");
    let (status, _) = run(
        &node,
        &[
            "write",
            "notes/page.md",
            "--text",
            "# Stale\n",
            "--base",
            &base,
        ],
    )
    .await;
    assert_eq!(status, 1);
    let conflict = node
        .call(
            "brain_write",
            json!({"path":"notes/page.md", "text":"# Stale\n", "base":base}),
        )
        .await
        .unwrap_err();
    assert_eq!(conflict.code, "conflict");
    assert_eq!(
        std::fs::read_to_string(root.join("notes/page.md")).unwrap(),
        "# Updated\n"
    );
    let (status, collections) = run(&node, &["list-collections"]).await;
    assert_eq!(status, 0);
    assert!(
        collections.contains("name=notes") && collections.contains("pages=1"),
        "{collections}"
    );
    assert!(collections.contains("name=other"), "{collections}");
    let (status, changes) = run(&node, &["list-changes", "--limit", "2"]).await;
    assert_eq!(status, 0);
    assert!(
        changes.find("notes/page.md").unwrap() < changes.find("other/older.md").unwrap(),
        "{changes}"
    );
    assert_eq!(
        node.call("brain_list_changes", json!({"limit": 0}))
            .await
            .unwrap_err()
            .code,
        "bad_request"
    );
    node.stop().await;
    server.stop().await.unwrap();
    std::fs::remove_dir_all(root).unwrap();
}
