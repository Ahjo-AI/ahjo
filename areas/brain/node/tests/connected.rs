//! A node connected to an Ahjo Brain: its commands, unchanged, over that
//! brain's own server.

use ahjo_brain_contract::NO_SERVER;
use ahjo_node_kit::product::{self, BRAIN, Instance};
use ahjo_node_kit::{NodeClient, NodeError};
use ahjo_testkit::brain::{git, pages};
use ahjo_testkit::node::Node;
use axum::http::Method;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const PATIENCE: Duration = Duration::from_secs(30);

const POLICY: &str = "inbox = \"tea/inbox\"\n";

/// The folder of a node connected to a brain, and that brain's pages.
fn connected() -> (PathBuf, PathBuf) {
    let pages = pages(
        "brain-connected-pages",
        &[
            ("brain.toml", POLICY),
            (
                "tea/oolong.md",
                "---\nkind: note\n---\n# Oolong\n\nSteeped in [[water]], never [[sand]].\n",
            ),
            ("tea/water.md", "# Water\n\nSoft.\n"),
            (
                "logs/monday.md",
                "# Monday\n\nTried [the oolong](../tea/oolong.md).\n",
            ),
        ],
    );
    (ahjo_testkit::brain::connected("ahjo-node", &pages), pages)
}

struct Asked(NodeClient);

impl Asked {
    async fn call(&self, name: &str, body: Value) -> Result<Value, (u16, String)> {
        let path = format!("/api/call/{name}");
        match self.0.request(Method::POST, &path, Some(body), None).await {
            Ok((answer, _)) => Ok(answer),
            Err(error) => {
                let refused = error.downcast_ref::<NodeError>().expect("an answer");
                Err((refused.status.as_u16(), refused.message.clone()))
            }
        }
    }

    async fn ok(&self, name: &str, body: Value) -> Value {
        (self.call(name, body.clone()).await)
            .unwrap_or_else(|refused| panic!("{name} {body}: {refused:?}"))
    }
}

fn paths(pages: &Value) -> Vec<&str> {
    let pages = pages.as_array().unwrap().iter();
    pages.map(|page| page["path"].as_str().unwrap()).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connected_node_reads_searches_and_writes_through_the_brains_server() {
    let (dir, pages) = connected();
    let brain = Instance::find(BRAIN, Some("main")).unwrap();
    let areas = [ahjo_brain_server::LISTING];
    let server = product::serve(&brain, &areas).await.unwrap();
    let node = Node::start_in(dir, &[ahjo_brain::LISTING], "")
        .await
        .unwrap();
    let node = Asked(NodeClient::new(Some(&node.url())).unwrap());

    // The brain has just started: until it has read its words, each answer
    // says that it is not all.
    let started = Instant::now();
    let found = loop {
        let found = node.ok("brain_search", json!({"query": "steeped"})).await;
        if found["partial"].is_null() {
            break found;
        }
        assert!(started.elapsed() < PATIENCE, "{found}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(paths(&found["results"]), ["tea/oolong.md"]);
    let page = node
        .ok("brain_read", json!({"path": "tea/oolong.md"}))
        .await;
    assert_eq!(page["front"], "---\nkind: note\n---\n");
    assert_eq!(page["title"], "Oolong");
    assert_eq!(page["author"], "Test");
    assert_eq!(paths(&page["backlinks"]), ["logs/monday.md"]);
    let links: Vec<(&str, Option<&str>)> = (page["links"].as_array().unwrap().iter())
        .map(|link| {
            (
                link["target"].as_str().unwrap(),
                link["page"]["path"].as_str(),
            )
        })
        .collect();
    assert_eq!(links, [("water", Some("tea/water.md")), ("sand", None)]);

    // A write goes from the commit the page was read at, and from no other.
    let first = page["history"][0]["hash"].as_str().unwrap();
    let text = "---\nkind: note\n---\n# Oolong\n\nSteeped twice in [[water]].\n";
    let write = |base: &str| json!({"path": "tea/oolong.md", "text": text, "summary": "Steep it twice", "base": base});
    let saved = node.ok("brain_write", write(first)).await;
    assert_eq!(saved["committed"], true, "{saved}");
    assert_eq!(saved["commit"]["message"], "Steep it twice");
    assert_eq!(
        git(&pages, &["log", "-1", "--format=%H %s"]),
        format!(
            "{} Steep it twice",
            saved["commit"]["hash"].as_str().unwrap()
        )
    );
    let (status, why) = node.call("brain_write", write(first)).await.unwrap_err();
    assert_eq!(status, 409, "{why}");
    let mut blind = write(first);
    blind["text"] = "# Oolong\n\nNever steeped.\n".into();
    blind.as_object_mut().unwrap().remove("base");
    let (status, ..) = node.call("brain_write", blind).await.unwrap_err();
    assert_eq!(status, 428);

    let asked = json!({"path": "logs/monday.md"});
    let page = node.ok("brain_read", asked.clone()).await;
    let mut gone = asked.clone();
    gone["summary"] = "Abandoned".into();
    gone["base"] = page["history"][0]["hash"].clone();
    node.ok("brain_delete", gone).await;
    assert!(!pages.join("logs/monday.md").exists());
    let (status, ..) = node.call("brain_read", asked).await.unwrap_err();
    assert_eq!(status, 404);

    let listed = node.ok("brain_list_changes", json!({})).await;
    let messages: Vec<&str> = (listed["changes"].as_array().unwrap().iter())
        .map(|change| change["message"].as_str().unwrap())
        .collect();
    assert_eq!(messages, ["Abandoned", "Steep it twice", "First pages"]);
    let listed = node.ok("brain_list_collections", json!({})).await;
    assert_eq!(listed["collections"], json!([{"name": "tea", "pages": 2}]));
    let listed = node
        .ok("brain_list_collection", json!({"name": "tea"}))
        .await;
    assert_eq!(paths(&listed["pages"]), ["tea/oolong.md", "tea/water.md"]);
    let synced = node.ok("brain_sync", json!({})).await;
    assert_eq!(synced["pages"].as_array().unwrap().len(), 2);
    assert_eq!(synced["inbox"], "tea/inbox");

    // Stopped, the brain is away: the node reads nothing else in its place.
    server.stop().await.unwrap();
    let asked = json!({"path": "tea/oolong.md"});
    let away = node
        .0
        .request(Method::POST, "/api/call/brain_read", Some(asked), None);
    let away = away.await.unwrap_err();
    let refused = away.downcast_ref::<NodeError>().expect("an answer");
    // An app knows by the code that it is away.
    assert_eq!(
        (refused.status.as_u16(), refused.code.as_str()),
        (503, NO_SERVER)
    );

    // Turned off, nothing passes, and the node says why.
    let off = json!({"product": "brain", "instance": "main", "on": false});
    node.ok("connection_edit", off).await;
    let words = "The connection to Ahjo Brain \"main\" is turned off".to_owned();
    for (name, body) in [
        ("brain_search", json!({"query": "steeped"})),
        ("brain_read", json!({"path": "tea/oolong.md"})),
    ] {
        let refused = node.call(name, body).await.unwrap_err();
        assert_eq!(refused, (503, words.clone()), "{name}");
    }
    let areas = node.ok("area_list", json!({})).await;
    assert_eq!(areas["areas"][0]["state"], "unconfigured", "{areas}");
    let lacks = &areas["areas"][0]["unset"][0];
    assert_eq!(lacks["setting"], "the connection to Ahjo Brain \"main\"");
    // On again, with no restart.
    let on = json!({"product": "brain", "instance": "main", "on": true});
    node.ok("connection_edit", on).await;
    let areas = node.ok("area_list", json!({})).await;
    assert_eq!(areas["areas"][0]["state"], "ready", "{areas}");
}
