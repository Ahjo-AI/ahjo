//! A made-up product, Ahjo Lamps, with one area and no Swarm node: its
//! server starts through the kit, its command answers the same over HTTP,
//! MCP and the command line, two of its instances keep apart, and a closed
//! one is not reached through a forward.

use std::path::Path;
use std::time::Duration;

use ahjo_core::{Error, typed_commands};
use ahjo_node_kit::product::{Instance, Product, Server, serve};
use ahjo_node_kit::{Area, Built, Command, Effect, Listing, Setup};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const LAMPS: Product = Product {
    name: "lamps",
    title: "Ahjo Lamps",
    port: 7399,
};

/// Light one lamp.
#[derive(Serialize, Deserialize, JsonSchema)]
struct LightLamp {
    lamp: String,
}

/// Wait longer than any command does.
#[derive(Serialize, Deserialize, JsonSchema)]
struct WaitLamp {}

#[derive(Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
struct LampLit {
    lamp: String,
    room: String,
}

typed_commands! {
    names NAMES;
    LightLamp => "lamp_light", LampLit;
    WaitLamp => "lamp_wait", LampLit, timeout Duration::from_millis(50);
}

struct Lamps {
    room: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LampsSection {
    room: String,
}

impl Area for Lamps {
    fn commands(&self) -> Vec<Command> {
        let room = self.room.clone();
        vec![
            Command::for_request(Effect::Sets, move |asked: LightLamp| {
                let room = room.clone();
                async move {
                    match asked.lamp.as_str() {
                        "broken" => Err(Error::new("not_found", "no lamp is called broken")),
                        _ => Ok(LampLit {
                            lamp: asked.lamp,
                            room,
                        }),
                    }
                }
            }),
            Command::for_request(Effect::Reads, |_: WaitLamp| {
                std::future::pending::<Result<LampLit, Error>>()
            }),
        ]
    }
}

fn lamps(setup: &Setup) -> anyhow::Result<Built> {
    let section: LampsSection = setup.config.section("lamps")?;
    Built::now(Lamps { room: section.room })
}

const AREAS: &[Listing] = &[Listing {
    name: "lamps",
    kinds: &[],
    commands: NAMES,
    build: &lamps,
}];

fn instance(dir: &Path, name: &str, server: &str) -> Instance {
    let path = dir.join(format!("{name}.toml"));
    let text = format!(
        "[server]\ndata = \"{name}\"\nlisten = \"127.0.0.1:0\"\n{server}\n[lamps]\nroom = \"{name}\"\n"
    );
    std::fs::write(&path, text).unwrap();
    Instance::load(LAMPS, &path).unwrap()
}

/// The product's own command line, as thin as a real one: what it prints,
/// and its exit code.
async fn lamps_light(instance: &Instance, lamp: &str) -> (String, i32) {
    match instance.call(&LightLamp { lamp: lamp.into() }).await {
        Ok(lit) => (format!("{} lit in {}\n", lit.lamp, lit.room), 0),
        Err(error) => (format!("lamps: {error}\n"), 1),
    }
}

/// One HTTP request as written, to `at`: the status, and the JSON body.
async fn send(at: std::net::SocketAddr, path: &str, headers: &str, body: Value) -> (u16, Value) {
    let mut stream = TcpStream::connect(at).await.unwrap();
    let body = body.to_string();
    let request = format!(
        "POST {path} HTTP/1.1\r\nConnection: close\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\n{headers}\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.unwrap();
    let status = answer.split(' ').nth(1).unwrap().parse().unwrap();
    let (_, body) = answer.split_once("\r\n\r\n").unwrap();
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

async fn local(server: &Server, path: &str, body: Value) -> (u16, Value) {
    send(server.address, path, "Host: localhost\r\n", body).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_and_its_refusal_are_the_same_every_way() {
    let dir = tempfile::tempdir().unwrap();
    let hall = instance(dir.path(), "hall", "");
    let server = serve(&hall, AREAS).await.unwrap();
    let tool = |lamp: &str| {
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "lamp_light", "arguments": {"lamp": lamp}}})
    };

    let lit = json!({"lamp": "desk", "room": "hall"});
    let http = local(&server, "/api/call/lamp_light", json!({"lamp": "desk"})).await;
    assert_eq!(http, (200, lit.clone()));
    let (_, mcp) = local(&server, "/mcp", tool("desk")).await;
    assert_eq!(mcp["result"]["structuredContent"], lit);
    let line = lamps_light(&hall, "desk").await;
    assert_eq!(line, ("desk lit in hall\n".into(), 0));

    let refused = json!({"code": "not_found", "message": "no lamp is called broken"});
    let http = local(&server, "/api/call/lamp_light", json!({"lamp": "broken"})).await;
    assert_eq!(http, (404, json!({ "error": refused })));
    let (_, mcp) = local(&server, "/mcp", tool("broken")).await;
    assert_eq!(mcp["result"]["isError"], true);
    let said = mcp["result"]["content"][0]["text"].as_str().unwrap();
    assert_eq!(serde_json::from_str::<Value>(said).unwrap(), refused);
    let line = lamps_light(&hall, "broken").await;
    let said = "lamps: no lamp is called broken (not_found)\n";
    assert_eq!(line, (said.into(), 1));

    let late = hall.call(&WaitLamp {}).await.unwrap_err();
    assert_eq!(late.code, "timeout");
    server.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn it_names_itself_and_has_nothing_of_swarms() {
    let dir = tempfile::tempdir().unwrap();
    let server = serve(&instance(dir.path(), "hall", ""), AREAS)
        .await
        .unwrap();
    let ask = |method: &str| {
        json!({"jsonrpc": "2.0", "id": 1, "method": method,
            "params": {"protocolVersion": "2025-06-18"}})
    };
    let (_, hello) = local(&server, "/mcp", ask("initialize")).await;
    assert_eq!(hello["result"]["serverInfo"]["name"], "lamps");
    let instructions = hello["result"]["instructions"].as_str().unwrap();
    assert_eq!(instructions, "Ahjo Lamps, the user's hall: lamps tools.");
    let (_, listed) = local(&server, "/mcp", ask("tools/list")).await;
    let tools: Vec<_> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(tools, NAMES);
    for swarms in [
        "/apps/linux",
        "/install.ps1",
        "/api/versions",
        "/api/call/config_show",
        "/api/call/version_list",
        "/mcp/node",
    ] {
        assert_eq!(local(&server, swarms, json!({})).await.0, 404, "{swarms}");
    }
    server.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_run_at_once_and_neither_answers_for_the_other() {
    let dir = tempfile::tempdir().unwrap();
    let (hall, attic) = (
        instance(dir.path(), "hall", ""),
        instance(dir.path(), "attic", ""),
    );
    let in_hall = serve(&hall, AREAS).await.unwrap();
    let in_attic = serve(&attic, AREAS).await.unwrap();
    assert_eq!(lamps_light(&hall, "desk").await.0, "desk lit in hall\n");
    assert_eq!(lamps_light(&attic, "desk").await.0, "desk lit in attic\n");

    // The attic's file says the port the hall's server has.
    let mut mistaken = attic.clone();
    mistaken.listen = in_hall.address;
    let refused = mistaken
        .call(&LightLamp {
            lamp: "desk".into(),
        })
        .await;
    assert_eq!(refused.unwrap_err().code, "wrong_server");

    // A second server on one folder names the first, and takes it after.
    let second = serve(&hall, AREAS).await.err().unwrap();
    assert_eq!(second.downcast_ref::<Error>().unwrap().code, "data_in_use");
    let at = in_hall.address.to_string();
    assert!(second.to_string().contains(&at), "{second}");

    in_hall.stop().await.unwrap();
    let gone = lamps_light(&hall, "desk").await;
    assert_eq!(
        gone,
        (
            "lamps: Ahjo Lamps \"hall\" is not running (no_server)\n".into(),
            1
        )
    );
    let mut fixed = hall.clone();
    fixed.listen = at.parse().unwrap();
    let unanswered = fixed
        .call(&LightLamp {
            lamp: "desk".into(),
        })
        .await;
    let unanswered = unanswered.unwrap_err();
    assert_eq!(unanswered.code, "no_server");
    assert!(unanswered.message.contains(&at), "{unanswered}");
    serve(&hall, AREAS).await.unwrap().stop().await.unwrap();
    in_attic.stop().await.unwrap();
}

/// A forward to `to` that passes bytes on as they are, as `tailscale serve
/// --tcp` does: where it listens.
async fn forward(to: std::net::SocketAddr) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut came, _)) = listener.accept().await {
            let mut on = TcpStream::connect(to).await.unwrap();
            tokio::spawn(async move { tokio::io::copy_bidirectional(&mut came, &mut on).await });
        }
    });
    at
}

#[tokio::test(flavor = "multi_thread")]
async fn a_forward_reaches_only_a_server_that_names_the_host() {
    let dir = tempfile::tempdir().unwrap();
    let closed = serve(&instance(dir.path(), "hall", ""), AREAS)
        .await
        .unwrap();
    let open = instance(dir.path(), "attic", "hosts = [\"rig.tail1.ts.net\"]");
    let open = serve(&open, AREAS).await.unwrap();
    let (to_closed, to_open) = (forward(closed.address).await, forward(open.address).await);
    let light = async |at, headers: &str| {
        let body = json!({"lamp": "desk"});
        send(at, "/api/call/lamp_light", headers, body).await.0
    };
    let by_name = "Host: rig.tail1.ts.net\r\n";
    assert_eq!(light(to_closed, by_name).await, 403);
    assert_eq!(light(to_open, by_name).await, 200);
    for refused in [
        "Host: 100.64.0.1:7399\r\n",
        "Host: rig\r\n",
        "Host: rig.tail1.ts.net\r\nOrigin: https://evil.example\r\n",
    ] {
        assert_eq!(light(to_closed, refused).await, 403, "{refused}");
        assert_eq!(light(to_open, refused).await, 403, "{refused}");
    }
    let proxied = "Host: localhost\r\nX-Forwarded-For: 100.64.0.9\r\n";
    assert_eq!(light(to_closed, proxied).await, 403);
    closed.stop().await.unwrap();
    open.stop().await.unwrap();
}
