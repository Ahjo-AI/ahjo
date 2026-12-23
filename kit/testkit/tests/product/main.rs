//! A made-up product, Ahjo Lamps (`src/bin/lamps`), with one area and no
//! Swarm node: its server starts through the kit, its command answers the
//! same over HTTP, MCP and its own command line, two of its instances keep
//! apart, and a closed one is not reached through a forward.

#[path = "../../src/bin/lamps/product.rs"]
mod product;

mod home;
mod lamps;

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Stdio};

use ahjo_core::Error;
use ahjo_node_kit::product::{Instance, Place, Server, serve};
use ahjo_testkit::node::Node;
use lamps::{instance, lamps, ran};
use product::{AREAS, LightLamp, NAMES, WaitLamp};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// Where a file that names the wrong address sends a command.
fn at(address: std::net::SocketAddr) -> Place {
    Place::Home(address.to_string().parse().unwrap())
}

/// `lamps light <lamp>` as a process, for `instance`.
async fn lamps_light(instance: &Instance, lamp: &str) -> (String, String, i32) {
    let file = instance.config.file().to_owned();
    let mut command = lamps(file.parent().unwrap(), &["light", lamp]);
    command.env("AHJO_LAMPS", file);
    tokio::task::spawn_blocking(move || ran(command))
        .await
        .unwrap()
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
    assert_eq!(line, ("desk lit in hall\n".into(), String::new(), 0));

    let refused = json!({"code": "not_found", "message": "no lamp is called broken"});
    let http = local(&server, "/api/call/lamp_light", json!({"lamp": "broken"})).await;
    assert_eq!(http, (404, json!({ "error": refused })));
    let (_, mcp) = local(&server, "/mcp", tool("broken")).await;
    assert_eq!(mcp["result"]["isError"], true);
    let said = mcp["result"]["content"][0]["text"].as_str().unwrap();
    assert_eq!(serde_json::from_str::<Value>(said).unwrap(), refused);
    let line = lamps_light(&hall, "broken").await;
    let said = "lamps: no lamp is called broken (not_found)\n";
    assert_eq!(line, (String::new(), said.into(), 1));

    let late = hall.call(&WaitLamp { tells: false }).await.unwrap_err();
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
    assert_eq!(
        instructions,
        "Ahjo Lamps, the user's hall: lamps, connection tools."
    );
    let (_, listed) = local(&server, "/mcp", ask("tools/list")).await;
    let tools: Vec<_> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    // Its areas', then its connections' ([`ahjo_node_kit::connection`]).
    let own = ahjo_core::connection::NAMES;
    assert_eq!(tools, [NAMES, own].concat());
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
    mistaken.place = at(in_hall.address);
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
            String::new(),
            "lamps: Ahjo Lamps \"hall\" is not running (no_server)\n".into(),
            1
        )
    );
    let mut fixed = hall.clone();
    fixed.place = Place::Home(at.parse().unwrap());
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

/// A server process, killed if the test ends first.
struct Serving(Child);

impl Drop for Serving {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `lamps serve`, once it serves.
fn serving(home: &Path) -> Serving {
    let mut command = lamps(home, &["serve"]);
    let mut server = Serving(command.stdout(Stdio::piped()).spawn().unwrap());
    let mut ready = String::new();
    let out = server.0.stdout.take().unwrap();
    BufReader::new(out).read_line(&mut ready).unwrap();
    assert_eq!(ready, "ready\n");
    server
}

#[test]
fn its_program_finds_the_only_instance_and_a_killed_server_starts_again() {
    let home = tempfile::tempdir().unwrap();
    let light = || ran(lamps(home.path(), &["light", "desk"]));
    let (_, said, code) = light();
    assert!(said.contains("no Ahjo Lamps is set up"), "{said}");
    assert_eq!(code, 1);

    let folder = match cfg!(windows) {
        true => home.path().join(".config/Ahjo/lamps"),
        false => home.path().join(".config/ahjo/lamps"),
    };
    std::fs::create_dir_all(&folder).unwrap();
    instance(&folder, "hall", "");
    for _ in 0..2 {
        let mut server = serving(home.path());
        assert_eq!(light(), ("desk lit in hall\n".into(), String::new(), 0));
        let (_, said, _) = ran(lamps(home.path(), &["serve"]));
        assert!(said.contains("data_in_use"), "{said}");
        server.0.kill().unwrap();
        server.0.wait().unwrap();
        let (_, said, code) = light();
        assert!(said.contains("no_server"), "{said}");
        assert_eq!(code, 1);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn swarms_node_refuses_a_products_command() {
    let dir = tempfile::tempdir().unwrap();
    let node = Node::start(AREAS, "[lamps]\nroom = \"swarm\"\n")
        .await
        .unwrap();
    let mut hall = instance(dir.path(), "hall", "");
    hall.place = at(node.address());
    let refused = hall
        .call(&LightLamp {
            lamp: "desk".into(),
        })
        .await;
    assert_eq!(refused.unwrap_err().code, "wrong_server");
    node.stop().await;
}

/// A program that the killed server was starting has its lock for a moment,
/// and the socket it listened on, which takes connections and answers none.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_waits_for_what_a_killed_one_was_starting() {
    let dir = tempfile::tempdir().unwrap();
    let hall = instance(dir.path(), "hall", "");
    let data = hall.here().unwrap().data.clone();
    std::fs::create_dir_all(&data).unwrap();
    let lock = std::fs::File::create(data.join("lock")).unwrap();
    lock.lock().unwrap();
    let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    std::fs::write(
        data.join("listen"),
        socket.local_addr().unwrap().to_string(),
    )
    .unwrap();
    let left = std::thread::spawn(move || {
        // Longer than an answer is waited for.
        std::thread::sleep(std::time::Duration::from_millis(700));
        drop((socket, lock));
    });
    serve(&hall, AREAS).await.unwrap().stop().await.unwrap();
    left.join().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_still_running_keeps_its_area_and_data() {
    let dir = tempfile::tempdir().unwrap();
    let hall = instance(dir.path(), "hall", "");
    let server = serve(&hall, AREAS).await.unwrap();
    let mut waiting = TcpStream::connect(server.address).await.unwrap();
    let request = "POST /api/call/lamp_wait HTTP/1.1\r\nHost: localhost\r\n\
                   Content-Length: 14\r\n\r\n{\"tells\":true}";
    waiting.write_all(request.as_bytes()).await.unwrap();
    product::WAITING.notified().await;
    server.stop().await.unwrap();
    let stopped = hall.here().unwrap().data.join(product::STOPPED);
    assert!(!stopped.exists(), "the area stopped under a request");
    let refused = serve(&hall, AREAS).await.err().unwrap();
    assert_eq!(refused.downcast_ref::<Error>().unwrap().code, "data_in_use");

    drop(waiting);
    let next = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            match serve(&hall, AREAS).await {
                Ok(server) => break server,
                Err(_) => tokio::time::sleep(std::time::Duration::from_millis(10)).await,
            }
        }
    });
    let next = next.await.unwrap();
    assert!(stopped.exists());
    next.stop().await.unwrap();
}

/// An app stays connected for as long as it is open.
#[tokio::test(flavor = "multi_thread")]
async fn an_open_socket_does_not_keep_a_server_from_stopping() {
    let dir = tempfile::tempdir().unwrap();
    let hall = instance(dir.path(), "hall", "");
    let server = serve(&hall, AREAS).await.unwrap();
    let mut socket = TcpStream::connect(server.address).await.unwrap();
    let upgrade = "GET /ws HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\n\
                   Upgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
                   Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n";
    socket.write_all(upgrade.as_bytes()).await.unwrap();
    let mut said = [0; 12];
    socket.read_exact(&mut said).await.unwrap();
    assert_eq!(&said, b"HTTP/1.1 101");
    server.stop().await.unwrap();
    assert!(hall.here().unwrap().data.join(product::STOPPED).exists());
    serve(&hall, AREAS).await.unwrap().stop().await.unwrap();
}
