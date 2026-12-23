use ahjo_node_kit::{NodeClient, cli};
use ahjo_testkit::{fresh_dir, node::Node};
use axum::http::Method;
use serde_json::json;
use std::path::Path;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = ahjo_testkit::git()
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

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
            "brain_list_files",
            "brain_read_texts",
            "brain_list_collection",
            "brain_send",
            "brain_sync",
            "brain_list_days",
            "brain_list_filed",
        ]
    );
    let root = fresh_dir("brain-commands-corpus");
    std::fs::create_dir(root.join("notes")).unwrap();
    std::fs::create_dir(root.join("other")).unwrap();
    std::fs::write(root.join("notes/page.md"), "# First\n").unwrap();
    std::fs::write(root.join("other/older.md"), "# Older\n").unwrap();
    git(&root, &["init", "-q"]);
    git(&root, &["config", "user.name", "Fixture"]);
    git(&root, &["config", "user.email", "fixture@example.org"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "Initial"]);
    let base = git(&root, &["rev-parse", "HEAD"]);
    // Citadel writes the page and commits it, its message followed by the
    // caller's origin.
    let corpus = root.clone();
    let router = axum::Router::new()
        .route("/v1/library/search", axum::routing::post(|| async {
            axum::Json(json!({"results":[{"path":"notes/page.md", "title":"First", "collection":"notes"}]}))
        }))
        .route(
            "/v1/library/write",
            axum::routing::post(move |axum::Json(body): axum::Json<serde_json::Value>| {
                let root = corpus.clone();
                async move {
                    let path = body["path"].as_str().unwrap();
                    // Citadel refuses a page moved since the base.
                    if let Some(base) = body["base"].as_str()
                        && git(&root, &["log", "-1", "--format=%H", "--", path]) != base
                    {
                        let error = json!({"error": format!("{path} changed since the base revision")});
                        return (axum::http::StatusCode::CONFLICT, axum::Json(error));
                    }
                    std::fs::write(root.join(path), body["content"].as_str().unwrap()).unwrap();
                    let message = format!("{} (local)", body["message"].as_str().unwrap());
                    git(&root, &["add", path]);
                    git(&root, &["commit", "-qm", &message, "--", path]);
                    (axum::http::StatusCode::OK, axum::Json(json!({"path": path, "committed": true})))
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let config = format!(
        "[brain]\ncorpus = {:?}\ncitadel = {:?}\n",
        root.to_str().unwrap(),
        format!("http://{addr}")
    );
    let node = Node::start(
        &[ahjo_brain::LISTING, ahjo_testkit::sessions::LISTING],
        &config,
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
    assert_eq!(tools.len(), 13);
    for (name, output_field) in [
        ("brain_search", "results"),
        ("brain_read", "body"),
        ("brain_write", "commit"),
        ("brain_delete", "commit"),
        ("brain_list_collections", "collections"),
        ("brain_list_changes", "changes"),
        ("brain_send", "sent"),
        ("brain_list_files", "files"),
        ("brain_read_texts", "texts"),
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
    assert_eq!(
        git(&root, &["log", "-1", "--format=%s"]),
        "Shelve update (local)"
    );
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
    server.abort();
    std::fs::remove_dir_all(root).unwrap();
}
