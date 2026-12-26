//! An area defined here, in the test, reaches the client every way the node
//! offers: its route over HTTP, its channel on `/ws` (a frame from the
//! client and a push), and its command as an MCP tool and a CLI verb. And
//! areas that would share a name, a frame kind or a command refuse to start.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::{Duration, Instant};

use ahjo_core::Error;
use ahjo_core::Hello;
use ahjo_core::commands::Unset;
use ahjo_core::frame::Kinds;
use ahjo_node_kit::mcp::{Renamed, ToolSet};
use ahjo_node_kit::{
    Area, BoxFuture, Build, Built, Channel, Client, Command, Config, Effect, Listing, NodeClient,
    NodeError, Options, Running, Setup, Unopened,
};
use axum::Router;
use axum::http::Method;
use axum::routing::get;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

/// A lamp: `/api/lights` says how bright, `lights_switch` sets it, and a
/// client's frame 0x60 asks for a push 0x61 of the brightness it carries.
struct Lights {
    command: &'static str,
}

const LIGHTS: Kinds = &[0x60..=0x61];

/// The lights as a binary lists them.
const LIGHTS_LISTED: Listing = listed("lights", LIGHTS, &["lights_switch"], &lights);

const fn listed(
    name: &'static str,
    kinds: Kinds,
    commands: &'static [&'static str],
    build: Build,
) -> Listing {
    Listing {
        name,
        kinds,
        commands,
        build,
    }
}

/// Switch the lights. Answers with how bright they are.
#[derive(serde::Deserialize, schemars::JsonSchema)]
struct SwitchLights {
    level: Option<u64>,
}

#[derive(serde::Serialize, schemars::JsonSchema)]
struct LightLevel {
    level: u64,
}

impl Area for Lights {
    fn routes(&self) -> Router {
        Router::new().route(
            "/api/lights",
            get(|| async { axum::Json(json!({ "brightness": "dim" })) }),
        )
    }

    fn commands(&self) -> Vec<Command> {
        vec![Command::named(
            self.command,
            Effect::Sets,
            |args: SwitchLights| async move {
                match args.level {
                    Some(level) => Ok(LightLevel { level }),
                    None => Err(Error::new("no_level", "level is required")),
                }
            },
        )]
    }

    fn channel(&self, _client: Client) -> Option<Box<dyn Channel>> {
        let (pushes, pushed) = mpsc::channel(4);
        Some(Box::new(Lamp { pushes, pushed }))
    }
}

struct Lamp {
    pushes: mpsc::Sender<Vec<u8>>,
    pushed: mpsc::Receiver<Vec<u8>>,
}

impl Channel for Lamp {
    fn receive(&mut self, frame: Vec<u8>) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            assert_eq!(frame[0], 0x60);
            let _ = self.pushes.send(vec![0x61, frame[1]]).await;
        })
    }

    fn next(&mut self) -> BoxFuture<'_, Option<Vec<u8>>> {
        Box::pin(self.pushed.recv())
    }
}

fn lights(_: &Setup) -> anyhow::Result<Built> {
    Built::now(Lights {
        command: "lights_switch",
    })
}

async fn start(areas: &[Listing], config: &str) -> anyhow::Result<Running> {
    start_with(areas, &[], config).await
}

async fn start_with(areas: &[Listing], sets: &[ToolSet], config: &str) -> anyhow::Result<Running> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "ahjo-areas-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    start_in(dir, areas, sets, config).await
}

/// A node whose dir is `dir`, which may be another's that has stopped.
async fn start_in(
    dir: std::path::PathBuf,
    areas: &[Listing],
    sets: &[ToolSet],
    config: &str,
) -> anyhow::Result<Running> {
    std::fs::create_dir_all(&dir)?;
    let config = Config::parse(config, dir.clone())?;
    ahjo_node_kit::start_with(
        Options {
            home: Some(dir.join("home")),
            liveness: Default::default(),
            dir,
            config,
            listen: Some("127.0.0.1:0".into()),
        },
        areas,
        sets,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn an_area_defined_in_a_test_answers_every_way() {
    let node = start(&[LIGHTS_LISTED], "").await.unwrap();
    let url = format!("http://{}/", node.address);
    let client = NodeClient::new(Some(&url)).unwrap();

    // Its route, over HTTP.
    let (dim, _) = client
        .request(Method::GET, "/api/lights", None, None)
        .await
        .unwrap();
    assert_eq!(dim, json!({ "brightness": "dim" }));

    // Its channel, on /ws: after the hello, a frame and its push.
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{}/ws", node.address))
        .await
        .unwrap();
    let hello = ws.next().await.unwrap().unwrap().into_data();
    let hello = Hello::decode(&hello).unwrap();
    assert_eq!(hello.node, node.node.id.to_string());
    assert!(hello.off.is_empty());
    ws.send(Message::Binary(vec![0x60, 7].into()))
        .await
        .unwrap();
    let pushed = ws.next().await.unwrap().unwrap().into_data();
    assert_eq!(&pushed[..], &[0x61, 7]);

    // Its command, as an MCP tool.
    let call = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "lights_switch", "arguments": { "level": 3 } },
    });
    let (answer, _) = client
        .request(Method::POST, "/mcp", Some(call), None)
        .await
        .unwrap();
    assert_eq!(answer["result"]["isError"], false);
    assert_eq!(answer["result"]["content"][0]["text"], r#"{"level":3}"#);
    let failing = json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": { "name": "lights_switch", "arguments": {} },
    });
    let (answer, _) = client
        .request(Method::POST, "/mcp", Some(failing), None)
        .await
        .unwrap();
    assert_eq!(answer["result"]["isError"], true);
    let error: Error =
        serde_json::from_str(answer["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(error.code, "no_level");
    // `node` names where a tool runs: this node, and no other yet.
    for (node, code) in [
        (node.node.id.to_string(), None),
        ("elsewhere".into(), Some("unknown_node")),
    ] {
        let call = json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": { "name": "lights_switch", "arguments": { "level": 1, "node": node } },
        });
        let (answer, _) = client
            .request(Method::POST, "/mcp", Some(call), None)
            .await
            .unwrap();
        let text = answer["result"]["content"][0]["text"].as_str().unwrap();
        match code {
            None => assert_eq!(text, r#"{"level":1}"#),
            Some(code) => {
                let error: Error = serde_json::from_str(text).unwrap();
                assert_eq!(error.code, code);
            }
        }
    }

    // And as a CLI verb.
    let mut out = Vec::new();
    let args: Vec<String> = ["switch", "--level", "5", "--json", "--node", &url]
        .map(String::from)
        .to_vec();
    let code = ahjo_node_kit::cli::run("lights", &args, &mut out)
        .await
        .unwrap();
    assert_eq!(code, 0);
    let printed: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(printed, json!({ "level": 5 }));

    drop(ws);
    node.stop().await.unwrap();
}

/// An area whose config leaves out a setting it needs.
struct Bare;

impl Area for Bare {
    fn unset(&self) -> Vec<Unset> {
        vec![Unset::new("[bare] folder", "keeping things")]
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn area_list_says_which_areas_are_ready_unconfigured_or_off() {
    let bare = listed("bare", &[], &[], &|_: &Setup| Built::now(Bare));
    let shades = listed("shades", &[], &["shades_close"], &shades);
    let node = start(
        &[LIGHTS_LISTED, bare, shades],
        "[shades]\nenabled = false\n",
    )
    .await
    .unwrap();
    let (status, body) = post(&node, "/api/call/area_list", json!({}), "").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap(),
        json!({ "areas": [
            { "name": "lights", "state": "ready" },
            { "name": "bare", "state": "unconfigured",
              "unset": [{ "setting": "[bare] folder", "gives": "keeping things" }] },
            { "name": "shades", "state": "off" },
        ] })
    );
    node.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_area_its_section_turns_off_is_not_built_and_says_so() {
    let node = start(&[LIGHTS_LISTED], "[lights]\nenabled = false\n")
        .await
        .unwrap();
    assert_eq!(node.off(), ["lights"]);
    let url = format!("http://{}/", node.address);
    let client = NodeClient::new(Some(&url)).unwrap();
    let (health, _) = client
        .request(Method::GET, "/api/health", None, None)
        .await
        .unwrap();
    assert_eq!(health["off"], json!(["lights"]));
    let args: Vec<String> = ["switch", "--node", &url].map(String::from).to_vec();
    let refused = ahjo_node_kit::cli::run("lights", &args, &mut Vec::new())
        .await
        .unwrap_err();
    assert!(
        format!("{refused:#}").contains("turned off on this node: lights"),
        "{refused:#}"
    );
    node.stop().await.unwrap();
}

/// An area whose stored data does not open is left out, and every way to its
/// commands says it is closed and why, never that it is turned off, which
/// callers read as nothing being there (ahjo-sbb7).
#[tokio::test(flavor = "multi_thread")]
async fn an_area_that_cannot_open_its_stored_data_is_closed_and_says_why() {
    fn unopened(setup: &Setup) -> anyhow::Result<Built> {
        let file = setup.dir.join("shades.toml");
        Built::then(move |_| {
            Err(Unopened::new("shades", format!("{} is torn", file.display())).into())
        })
    }
    let shades = listed("shades", &[0x70..=0x71], &["shades_close"], &unopened);
    let set = ToolSet {
        tools: &["command_search", "command_read", "command_change"],
        ..HOME
    };
    let node = start_with(&[LIGHTS_LISTED, shades], &[set], "")
        .await
        .unwrap();
    let why = "The node's shades could not be read: the node's folder/shades.toml is torn";
    let said = format!("{why}. Repair it and restart the node.");

    let (_, body) = post(&node, "/api/call/area_list", json!({}), "").await;
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["areas"],
        json!([
            { "name": "lights", "state": "ready" },
            { "name": "shades", "state": "closed", "why": why },
        ])
    );
    let error = json!({ "code": "area_closed", "message": said });
    let (status, body) = post(&node, "/api/call/shades_close", json!({}), "").await;
    let body: Value = serde_json::from_str(&body).unwrap();
    assert_eq!((status, &body["error"]), (503, &error));
    let call = |name: &str, arguments: Value| {
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": name, "arguments": arguments } })
    };
    let relayed = json!({ "command": "shades_close", "arguments": {} });
    for (at, call) in [
        ("/mcp".to_owned(), call("shades_close", json!({}))),
        (
            format!("/mcp/{}", HOME.name),
            call("shades_close", json!({})),
        ),
        (format!("/mcp/{}", HOME.name), call("command_read", relayed)),
    ] {
        let (_, body) = rpc(&node, &at, call).await;
        let answer: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(answer["result"]["isError"], true, "{at}: {body}");
        let text = answer["result"]["content"][0]["text"].as_str().unwrap();
        assert_eq!(serde_json::from_str::<Value>(text).unwrap(), error, "{at}");
    }
    let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    assert_eq!(rpc(&node, "/mcp/shades", list).await, (404, said));

    let url = format!("http://{}/", node.address);
    let client = NodeClient::new(Some(&url)).unwrap();
    let (health, _) = client
        .request(Method::GET, "/api/health", None, None)
        .await
        .unwrap();
    assert_eq!(health["off"], json!([]));
    assert_eq!(health["closed"], json!([{ "area": "shades", "why": why }]));
    let args: Vec<String> = ["close", "--node", &url].map(String::from).to_vec();
    let refused = ahjo_node_kit::cli::run("shades", &args, &mut Vec::new())
        .await
        .unwrap_err();
    assert!(
        format!("{refused:#}").contains(&format!("closed on this node: shades, {why}")),
        "{refused:#}"
    );
    node.stop().await.unwrap();
}

/// Builds the lights, whose command is `command`, but fails its first
/// `failures` tries as `passes` says, in the first step or in the finish.
fn failing(
    command: &'static str,
    failures: u32,
    passes: bool,
    in_finish: bool,
) -> (Build, &'static AtomicU32) {
    let tries: &'static AtomicU32 = Box::leak(Box::default());
    let build = move |_: &Setup| {
        let open = move || {
            if tries.fetch_add(1, Ordering::Relaxed) < failures {
                return Err(Unopened::new(command, "it failed").passing(passes).into());
            }
            Ok(Arc::new(Lights { command }) as Arc<dyn Area>)
        };
        match in_finish {
            true => Built::then(move |_| open()),
            false => open().map(Built::Now),
        }
    };
    (Box::leak(Box::new(build)), tries)
}

/// An area whose stored data fails to open with an error that passes is
/// tried again and opens, whichever step failed. One that keeps failing so is
/// closed after three more tries, and one whose error stays is not tried
/// again; only the first is said to be helped by a restart (ahjo-e5q1).
#[tokio::test(flavor = "multi_thread")]
async fn an_area_whose_failure_passes_is_tried_again() {
    let (built_late, _) = failing("early_dim", 1, true, false);
    let (finished_late, _) = failing("late_dim", 1, true, true);
    let (busy, busy_tries) = failing("busy_dim", u32::MAX, true, true);
    let (torn, torn_tries) = failing("torn_dim", u32::MAX, false, false);
    let areas = [
        listed("early", &[0x70..=0x70], &["early_dim"], built_late),
        listed("late", &[0x71..=0x71], &["late_dim"], finished_late),
        listed("busy", &[0x72..=0x72], &["busy_dim"], busy),
        listed("torn", &[0x73..=0x73], &["torn_dim"], torn),
    ];
    // Each would serve the lights' one route.
    let node = start(&areas[1..], "").await.unwrap();
    let (status, body) = post(&node, "/api/call/late_dim", json!({ "level": 3 }), "").await;
    assert_eq!(status, 200, "{body}");
    let why = |name: &str| format!("The node's {name}_dim could not be read: it failed");
    let (_, body) = post(&node, "/api/call/area_list", json!({}), "").await;
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["areas"],
        json!([
            { "name": "late", "state": "ready" },
            { "name": "busy", "state": "closed", "why": why("busy") },
            { "name": "torn", "state": "closed", "why": why("torn") },
        ])
    );
    for (name, tries, tried, then) in [
        ("busy", busy_tries, 4, "Restarting the node may help."),
        ("torn", torn_tries, 1, "Repair it and restart the node."),
    ] {
        assert_eq!(tries.load(Ordering::Relaxed), tried, "{name}");
        let (_, body) = post(&node, &format!("/api/call/{name}_dim"), json!({}), "").await;
        let body: Value = serde_json::from_str(&body).unwrap();
        let said = format!("{}. {then}", why(name));
        assert_eq!(body["error"]["message"], said, "{name}");
    }
    node.stop().await.unwrap();

    let node = start(&areas[..1], "").await.unwrap();
    let (status, body) = post(&node, "/api/call/early_dim", json!({ "level": 3 }), "").await;
    assert_eq!(status, 200, "{body}");
    node.stop().await.unwrap();
}

/// Only stored data that does not open closes an area: a bad setting, or any
/// other failure, still ends the start.
#[tokio::test(flavor = "multi_thread")]
async fn an_area_that_fails_on_anything_else_ends_the_start() {
    fn bad(_: &Setup) -> anyhow::Result<Built> {
        anyhow::bail!("[shades] depth is a number")
    }
    let said = refusal(listed("shades", &[], &["shades_close"], &bad)).await;
    assert!(said.contains("[shades] depth is a number"), "{said}");
}

/// Starts the lights and `second` together and answers with the refusal.
async fn refusal(second: Listing) -> String {
    match start(&[LIGHTS_LISTED, second], "").await {
        Ok(_) => panic!("conflicting areas started"),
        Err(error) => format!("{error:#}"),
    }
}

/// The node checks its list before building anything (`listing::check`
/// holds each conflict), and refuses an area whose built commands are not
/// the ones it is listed with.
#[tokio::test(flavor = "multi_thread")]
async fn areas_that_would_share_a_kind_a_name_or_a_command_refuse_to_start() {
    let error = refusal(listed("lamps", &[0x61..=0x62], &["lamps_switch"], &lights)).await;
    assert!(
        error.contains("lights") && error.contains("lamps") && error.contains("frame kinds"),
        "{error}"
    );
    let error = refusal(listed("lamps", &[0x70..=0x70], &["lights_switch"], &lights)).await;
    assert!(
        error.contains("lights") && error.contains("lamps") && error.contains("lights_switch"),
        "{error}"
    );
    let error = refusal(LIGHTS_LISTED).await;
    assert!(error.contains("two areas are named lights"), "{error}");
    let error = refusal(listed("lamps", &[0x00..=0x00], &[], &lights)).await;
    assert!(
        error.contains("lamps") && error.contains("hello"),
        "{error}"
    );

    fn lamps(_: &Setup) -> anyhow::Result<Built> {
        Built::now(Lights {
            command: "lamps_dim",
        })
    }
    // Listed with one command, it has another.
    let error = refusal(listed("lamps", &[0x70..=0x70], &["lamps_switch"], &lamps)).await;
    assert!(
        error.contains("lamps") && error.contains("lamps_switch") && error.contains("lamps_dim"),
        "{error}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_section_no_area_reads_refuses_to_start() {
    let error = match start(&[LIGHTS_LISTED], "[lamps]\nlevel = 3\n").await {
        Ok(_) => panic!("an unknown section started"),
        Err(error) => format!("{error:#}"),
    };
    assert!(error.contains("lamps"), "{error}");
}

/// What one area offers others: a word to say.
trait Word: Send + Sync {
    fn word(&self) -> &'static str;
}

impl Word for Lights {
    fn word(&self) -> &'static str {
        "bright"
    }
}

/// Lights that offer their word to other areas.
fn offering(_: &Setup) -> anyhow::Result<Built> {
    Ok(Built::Now(Arc::new(Lights {
        command: "lights_switch",
    })))
}

fn offering_word(setup: &Setup) -> anyhow::Result<Built> {
    setup.provided.provide::<dyn Word>(Arc::new(Lights {
        command: "lights_switch",
    }))?;
    offering(setup)
}

/// Lamps that read the word lights offer, and answer it as their command.
fn reading_word(_: &Setup) -> anyhow::Result<Built> {
    Built::then(|provided| {
        let word = provided.get::<dyn Word>()?.word();
        Ok(Arc::new(Said { word }) as Arc<dyn Area>)
    })
}

const LIGHTS_OFFERING: Listing = listed("lights", LIGHTS, &["lights_switch"], &offering_word);
const LAMPS_READING: Listing = listed("lamps", &[], &["lamps_say"], &reading_word);

struct Said {
    word: &'static str,
}

impl Area for Said {
    fn commands(&self) -> Vec<Command> {
        let word = self.word;
        /// Says the word the lights offer.
        #[derive(serde::Deserialize, schemars::JsonSchema)]
        struct Say {}

        vec![Command::named(
            "lamps_say",
            Effect::Reads,
            move |_: Say| async move { Ok(word) },
        )]
    }
}

/// An area reads what another provides wherever the two are listed; read
/// while areas are still being built it is refused, and with no provider
/// it is `not_provided`.
#[tokio::test(flavor = "multi_thread")]
async fn areas_read_what_others_provide_in_any_order() {
    for areas in [
        [LAMPS_READING, LIGHTS_OFFERING],
        [LIGHTS_OFFERING, LAMPS_READING],
    ] {
        let node = start(&areas, "").await.unwrap();
        let said = node.provided.get::<dyn Word>().unwrap().word();
        assert_eq!(said, "bright");
        let url = format!("http://{}/", node.address);
        let call = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "lamps_say", "arguments": {} },
        });
        let (answer, _) = NodeClient::new(Some(&url))
            .unwrap()
            .request(Method::POST, "/mcp", Some(call), None)
            .await
            .unwrap();
        assert_eq!(answer["result"]["content"][0]["text"], r#""bright""#);
        node.stop().await.unwrap();
    }

    let error = match start(&[LAMPS_READING, LIGHTS_LISTED], "").await {
        Ok(_) => panic!("an area read what nobody provides"),
        Err(error) => format!("{error:#}"),
    };
    assert!(error.contains("starting lamps"), "{error}");
    assert!(error.contains("no area on this node provides"), "{error}");

    fn reading_early(setup: &Setup) -> anyhow::Result<Built> {
        setup.provided.get::<dyn Word>()?;
        offering(setup)
    }
    let error = match start(
        &[
            LIGHTS_OFFERING,
            listed("lamps", &[], &["lamps_switch"], &reading_early),
        ],
        "",
    )
    .await
    {
        Ok(_) => panic!("an area read a interface while areas were being built"),
        Err(error) => format!("{error:#}"),
    };
    assert!(error.contains("Built::then"), "{error}");
}

/// Show how bright the lamp is.
#[derive(serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
struct LampShow {}

/// Show what the panel reads from the lamp.
#[derive(serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
struct PanelShow {
    /// Ask the dark area, which is turned off, instead.
    dark: Option<bool>,
}

/// Show the dark area.
#[derive(serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
struct DarkShow {}

#[derive(serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
struct LampShown {
    level: u64,
}

ahjo_core::typed_commands! {
    LampShow => "lamp_show", LampShown;
    PanelShow => "panel_show", LampShown;
    DarkShow => "dark_show", LampShown;
}

struct Bulb;

impl Area for Bulb {
    fn commands(&self) -> Vec<Command> {
        vec![Command::for_request::<LampShow, _, _>(
            Effect::Reads,
            |_| async { Ok(LampShown { level: 3 }) },
        )]
    }
}

/// A panel that answers with what it runs of the lamp's, through the node's
/// commands.
struct Panel {
    commands: ahjo_node_kit::Commands,
}

impl Area for Panel {
    fn commands(&self) -> Vec<Command> {
        let commands = self.commands.clone();
        vec![Command::for_request::<PanelShow, _, _>(
            Effect::Reads,
            move |request| {
                let commands = commands.clone();
                async move {
                    if request.dark == Some(true) {
                        return commands.call("panel", &DarkShow {}).await;
                    }
                    let lamp = commands.call("panel", &LampShow {}).await?;
                    Ok(LampShown {
                        level: lamp.level + 1,
                    })
                }
            },
        )]
    }
}

fn lamp(_: &Setup) -> anyhow::Result<Built> {
    Built::now(Bulb)
}

fn panel(setup: &Setup) -> anyhow::Result<Built> {
    Built::now(Panel {
        commands: setup.commands.clone(),
    })
}

/// An area runs another's command by its contract type, through the node's
/// one API, in either order of the list; a command of an area turned off
/// is `area_off`, and a call while areas are being built is refused.
#[tokio::test(flavor = "multi_thread")]
async fn an_area_runs_another_areas_command_by_its_type() {
    const LAMP: Listing = listed("lamp", &[], &["lamp_show"], &lamp);
    const PANEL: Listing = listed("panel", &[], &["panel_show"], &panel);
    const DARK: Listing = listed("dark", &[], &["dark_show"], &lamp);
    for areas in [[PANEL, LAMP, DARK], [DARK, LAMP, PANEL]] {
        let node = start(&areas, "[dark]\nenabled = false\n").await.unwrap();
        let url = format!("http://{}/", node.address);
        let client = NodeClient::new(Some(&url)).unwrap();
        let (shown, _) = client
            .request(Method::POST, "/api/call/panel_show", Some(json!({})), None)
            .await
            .unwrap();
        assert_eq!(shown, json!({ "level": 4 }));
        let refused = client
            .request(
                Method::POST,
                "/api/call/panel_show",
                Some(json!({ "dark": true })),
                None,
            )
            .await
            .unwrap_err();
        assert!(
            format!("{refused:#}").contains("the area dark is turned off on this node"),
            "{refused:#}"
        );
        node.stop().await.unwrap();
    }

    fn calling_early(setup: &Setup) -> anyhow::Result<Built> {
        let commands = setup.commands.clone();
        let early = futures_util::FutureExt::now_or_never(commands.call("panel", &LampShow {}))
            .expect("a refusal at once");
        assert_eq!(early.err().map(|e| e.code), Some("commands_early".into()));
        Built::now(Bulb)
    }
    let node = start(&[listed("lamp", &[], &["lamp_show"], &calling_early)], "")
        .await
        .unwrap();
    node.stop().await.unwrap();
}

/// A stopped node lets go of its areas, and so of their locks and files,
/// also of one that holds the node's commands, which hold it.
#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_node_lets_go_of_an_area_that_runs_others_commands() {
    let built: Arc<OnceLock<Weak<Panel>>> = Arc::default();
    let build = {
        let built = built.clone();
        move |setup: &Setup| -> anyhow::Result<Built> {
            let panel = Arc::new(Panel {
                commands: setup.commands.clone(),
            });
            built.set(Arc::downgrade(&panel)).unwrap();
            Built::then(move |_| Ok(panel))
        }
    };
    let node = start(
        &[
            listed("panel", &[], &["panel_show"], Box::leak(Box::new(build))),
            listed("lamp", &[], &["lamp_show"], &lamp),
        ],
        "",
    )
    .await
    .unwrap();
    let panel = built.get().unwrap();
    assert!(panel.upgrade().is_some());
    node.stop().await.unwrap();
    // A connection's own task may still be ending.
    let deadline = Instant::now() + Duration::from_secs(20);
    while panel.upgrade().is_some() {
        assert!(Instant::now() < deadline, "the stopped node keeps its area");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

const UPGRADE: &str = "Connection: Upgrade\r\nUpgrade: websocket\r\n\
    Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n";

/// Every way in, the node's own and an area's, admits only requests
/// addressed to this node from its own pages or from no page at all. The
/// HTTPS rule for tailnet names is `serve::trust`'s own test: no node learns
/// tailnet names yet.
#[tokio::test(flavor = "multi_thread")]
async fn foreign_origins_and_rebinding_hosts_are_refused() {
    let node = start(&[LIGHTS_LISTED], "").await.unwrap();
    let here = node.address.to_string();
    let own = format!("http://{here}");
    let cases = [
        (here.as_str(), None, true, "without Origin"),
        (&here, Some(own.as_str()), true, "from its own origin"),
        (
            &here,
            Some("http://evil.example"),
            false,
            "from a foreign origin",
        ),
        (
            &here,
            Some("http://localhost:1"),
            false,
            "from another port",
        ),
        ("evil.example:7300", None, false, "rebinding without Origin"),
        (
            "evil.example:7300",
            Some("http://evil.example:7300"),
            false,
            "rebinding with Origin",
        ),
    ];
    for (path, upgrade, served) in [
        ("/api/health", "", 200),
        ("/ws", UPGRADE, 101),
        ("/mcp", "", 405),
        ("/mcp/lights", "", 405),
        ("/api/lights", "", 200),
    ] {
        for (host, origin, admitted, case) in cases {
            let expected = if admitted { served } else { 403 };
            let got = status(node.address, path, upgrade, host, origin).await;
            assert_eq!(got, expected, "{path} {case}");
        }
    }
    node.stop().await.unwrap();
}

/// A request Tailscale Funnel brought from the public internet is refused on
/// every route, the terminal socket and the apps included.
#[tokio::test(flavor = "multi_thread")]
async fn a_public_request_is_refused_on_every_route() {
    let node = start(&[LIGHTS_LISTED], "").await.unwrap();
    for (path, upgrade) in [
        ("/api/health", ""),
        ("/ws", UPGRADE),
        ("/mcp", ""),
        ("/mcp/lights", ""),
        ("/api/lights", ""),
        ("/apps/windows", ""),
        ("/install.ps1", ""),
    ] {
        let headers = format!("Tailscale-Funnel-Request: ?1\r\n{upgrade}");
        let (code, body) = response(node.address, path, &headers).await;
        assert_eq!(code, 403, "{path}");
        let refused: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(refused["error"]["code"], "forbidden", "{path}");
    }
    node.stop().await.unwrap();
}

/// A request naming another node with `?node=` is refused with the error
/// shape, on an area's route, on `/ws` and on `/mcp`, and never runs here;
/// one naming this node runs as one naming none.
#[tokio::test(flavor = "multi_thread")]
async fn a_request_for_another_node_is_refused_not_run_here() {
    let node = start(&[LIGHTS_LISTED], "").await.unwrap();
    let here = node.address.to_string();
    let own = node.node.id.to_string();
    for (path, upgrade, served) in [
        ("/api/lights", "", 200),
        ("/ws", UPGRADE, 101),
        ("/mcp", "", 405),
    ] {
        let mine = format!("{path}?node={own}");
        assert_eq!(
            status(node.address, &mine, upgrade, &here, None).await,
            served
        );
        let theirs = format!("{path}?node=elsewhere");
        let (code, body) = response(node.address, &theirs, upgrade).await;
        assert_eq!(code, 421, "{theirs}");
        let refused: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(refused["error"]["code"], "unknown_node", "{theirs}");
        assert!(
            refused["error"]["message"]
                .as_str()
                .unwrap()
                .contains("elsewhere")
        );
    }
    node.stop().await.unwrap();
}

/// The status and body a request for `path` gets.
async fn response(addr: std::net::SocketAddr, path: &str, upgrade: &str) -> (u16, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let request = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\n{upgrade}\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut text = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let read = stream.read(&mut chunk).await.unwrap();
        text.extend_from_slice(&chunk[..read]);
        let whole = String::from_utf8_lossy(&text).into_owned();
        if let Some((head, body)) = whole.split_once("\r\n\r\n") {
            let length: usize = head
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("content-length: ")
                        .map(str::to_owned)
                })
                .and_then(|n| n.trim().parse().ok())
                .unwrap_or(0);
            if body.len() >= length || read == 0 {
                let code = head.split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap();
                return (code, body.to_owned());
            }
        }
        assert!(read > 0, "the node closed before answering: {whole}");
    }
}

/// The status a request for `path` gets with these headers.
async fn status(
    addr: std::net::SocketAddr,
    path: &str,
    upgrade: &str,
    host: &str,
    origin: Option<&str>,
) -> u16 {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let origin = origin
        .map(|o| format!("Origin: {o}\r\n"))
        .unwrap_or_default();
    let request = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n{origin}{upgrade}\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).await.unwrap();
    line.split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| panic!("status line {line:?}"))
}

/// An area that reads its section and does nothing else.
fn files(_: &Setup) -> anyhow::Result<Built> {
    struct Files;
    impl Area for Files {}
    Built::now(Files)
}

/// `ahjo <noun> <args>` against the node at `url`: its exit code and what
/// it printed.
async fn ahjo(noun: &str, args: &[&str], url: &str) -> (i32, Value) {
    let mut args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    args.extend(["--json".into(), "--node".into(), url.into()]);
    let mut out = Vec::new();
    let code = ahjo_node_kit::cli::run(noun, &args, &mut out)
        .await
        .unwrap();
    (code, serde_json::from_slice(&out).unwrap_or(Value::Null))
}

/// Shades: a second area, with one command and nothing else.
struct Shades;

impl Area for Shades {
    fn commands(&self) -> Vec<Command> {
        /// Close the shades.
        #[derive(serde::Deserialize, schemars::JsonSchema)]
        struct Close {}

        vec![Command::named(
            "shades_close",
            Effect::Sets,
            |_: Close| async { Ok("closed") },
        )]
    }
}

fn shades(_: &Setup) -> anyhow::Result<Built> {
    Built::now(Shades)
}

/// One JSON-RPC message posted to `path`: the HTTP status and the answer,
/// over a plain socket so a refused path's status and text are seen.
async fn rpc(node: &Running, path: &str, message: Value) -> (u16, String) {
    post(node, path, message, "").await
}

async fn post(
    node: &Running,
    path: &str,
    message: impl std::fmt::Display,
    headers: &str,
) -> (u16, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (address, body) = (node.address, message.to_string());
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, body.to_owned())
}

/// A node-local delete reaches the same handler and authority via both
/// transports, with the counter proving which requests actually ran.
#[tokio::test(flavor = "multi_thread")]
async fn typed_calls_share_mcp_authority_arguments_and_execution() {
    use schemars::JsonSchema;
    use serde::{Deserialize, Serialize};

    /// Delete one entry from the test vault.
    #[derive(Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    struct Delete {
        entry: u32,
    }

    #[derive(Serialize, JsonSchema)]
    struct Deleted {
        entry: u32,
        count: u32,
    }

    #[derive(Default)]
    struct Vault(Arc<AtomicU32>);
    impl Area for Vault {
        fn commands(&self) -> Vec<Command> {
            let counter = self.0.clone();
            vec![Command::named(
                "vault_delete",
                Effect::Destroys,
                move |args: Delete| {
                    let count = counter.fetch_add(1, Ordering::SeqCst) + 1;
                    async move {
                        Ok(Deleted {
                            entry: args.entry,
                            count,
                        })
                    }
                },
            )]
        }
    }
    fn vault(_: &Setup) -> anyhow::Result<Built> {
        Built::now(Vault::default())
    }
    let node = start(
        &[
            LIGHTS_LISTED,
            listed("vault", &[], &["vault_delete"], &vault),
        ],
        "",
    )
    .await
    .unwrap();
    let path = "/api/call/vault_delete";
    let call = |arguments: Value| {
        json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "vault_delete", "arguments": arguments }
        })
    };
    let input = json!({"entry": 9});
    for headers in [
        "Origin: http://foreign.invalid\r\n",
        "Tailscale-Funnel-Request: true\r\n",
    ] {
        let (api, body) = post(&node, path, input.clone(), headers).await;
        let (mcp, _) = post(&node, "/mcp", call(input.clone()), headers).await;
        assert_eq!((api, mcp), (403, 403), "{headers}");
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["error"]["code"],
            "forbidden"
        );
    }
    // A key given twice is refused on both ways in, and nothing runs.
    let twice = r#"{"entry":9,"entry":10}"#;
    let (status, body) = post(&node, path, twice, "").await;
    assert_eq!(status, 400, "{body}");
    assert!(body.contains("entry is given twice"), "{body}");
    let message = format!(
        r#"{{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{{"name":"vault_delete","arguments":{twice}}}}}"#
    );
    let (_, body) = post(&node, "/mcp", message, "").await;
    assert!(body.contains("entry is given twice"), "{body}");
    let (status, body) = post(&node, path, json!({"extra": true}), "").await;
    assert_eq!(status, 400, "{body}");
    let refusal: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(refusal["error"]["code"], "invalid_argument");
    let message = refusal["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("extra") && message.contains("accepted fields: entry"),
        "{message}"
    );
    for (path, args) in [
        (format!("{path}?node=elsewhere"), input.clone()),
        (path.into(), json!({"node":"elsewhere","entry":9})),
    ] {
        let (status, body) = post(&node, &path, args, "").await;
        assert_eq!(status, 421, "{body}");
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["error"]["code"],
            "unknown_node"
        );
    }
    {
        let name = "vault_absent";
        let (status, body) = post(&node, &format!("/api/call/{name}"), json!({}), "").await;
        assert_eq!(status, 404, "{body}");
        let refusal: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(refusal["error"]["code"], "unknown_command");
        assert!(refusal["error"]["message"].as_str().unwrap().contains(name));
    }
    let (status, body) = post(&node, path, input.clone(), "").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap(),
        json!({"entry":9,"count":1})
    );
    let (status, body) = rpc(&node, "/mcp", call(input)).await;
    assert_eq!(status, 200, "{body}");
    let body: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        body["result"]["structuredContent"],
        json!({"entry":9,"count":2})
    );
    node.stop().await.unwrap();
}

fn tool_names(answer: &str) -> Vec<String> {
    let answer: Value = serde_json::from_str(answer).unwrap();
    answer["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect()
}

/// Each area is an MCP server of its own, the node's own commands another,
/// and `/mcp` every one: a client pays only for the tools it asked for, and
/// the command line still sees every command.
#[tokio::test(flavor = "multi_thread")]
async fn each_area_is_an_mcp_server_and_the_cli_sees_them_all() {
    let shades_listed = listed("shades", &[], &["shades_close"], &shades);
    let node = start(&[LIGHTS_LISTED, shades_listed], "").await.unwrap();
    let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    let names = async |path: &str| {
        let (status, body) = rpc(&node, path, list.clone()).await;
        assert_eq!(status, 200, "{path}: {body}");
        tool_names(&body)
    };
    assert_eq!(names("/mcp/lights").await, ["lights_switch"]);
    assert_eq!(names("/mcp/shades").await, ["shades_close"]);
    assert_eq!(
        names("/mcp/node").await,
        [
            "config_show",
            "area_list",
            "view_show",
            "view_open",
            "view_send",
            "setting_list",
            "setting_edit",
            "version_list",
            "connection_list",
            "connection_create",
            "connection_edit"
        ]
    );
    assert_eq!(
        names("/mcp/shades,lights").await,
        ["lights_switch", "shades_close"],
        "several, in the node's order"
    );
    assert_eq!(
        names("/mcp").await,
        [
            "lights_switch",
            "shades_close",
            "config_show",
            "area_list",
            "view_show",
            "view_open",
            "view_send",
            "setting_list",
            "setting_edit",
            "version_list",
            "connection_list",
            "connection_create",
            "connection_edit"
        ]
    );

    // No tool lists `node`, nor an empty `required`.
    let (_, body) = rpc(&node, "/mcp", list.clone()).await;
    let tools: Value = serde_json::from_str(&body).unwrap();
    for tool in tools["result"]["tools"].as_array().unwrap() {
        let schema = &tool["inputSchema"];
        assert!(schema["properties"].get("node").is_none(), "{tool}");
        assert!(schema.get("required") != Some(&json!([])), "{tool}");
    }

    // A server says which it is and where the others are.
    let initialize = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} });
    let (_, body) = rpc(&node, "/mcp/lights", initialize).await;
    let said: Value = serde_json::from_str(&body).unwrap();
    let instructions = said["result"]["instructions"].as_str().unwrap();
    assert!(instructions.contains("lights tools"), "{instructions}");
    assert!(
        instructions.contains("/mcp/shades, /mcp/node"),
        "{instructions}"
    );

    // A tool asked of another server is refused, naming its own.
    let call = json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": { "name": "shades_close", "arguments": {} },
    });
    let (_, body) = rpc(&node, "/mcp/lights", call.clone()).await;
    let refused: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        refused["error"]["message"],
        "Unknown tool: shades_close; it is on /mcp/shades"
    );
    let (_, body) = rpc(&node, "/mcp/shades", call).await;
    let answered: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(answered["result"]["content"][0]["text"], r#""closed""#);

    // A server there is not is 404, naming those there are.
    let (status, body) = rpc(&node, "/mcp/lights,nope", list.clone()).await;
    assert_eq!(status, 404);
    assert_eq!(
        body,
        "no MCP server nope; this node's are lights, shades, node"
    );

    // The command line reads every server in one list.
    let url = format!("http://{}/", node.address);
    let index = ahjo_node_kit::cli::index(Some(&url)).await.unwrap();
    for noun in ["lights", "shades", "config", "view"] {
        assert!(index.contains(&format!("  {noun} ")), "{noun}: {index}");
    }
    node.stop().await.unwrap();
}

/// A clock: one command that reads, one that writes and one that destroys.
/// Each node has its own, as tests in one process run at the same time.
#[derive(Default)]
struct Clock {
    /// How often `clock_wind` has run, which it answers.
    wound: Arc<AtomicU32>,
}

/// The last note a `clock_wind` was given; only one test gives any.
static NOTE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

impl Area for Clock {
    fn commands(&self) -> Vec<Command> {
        /// Read the clock's time.
        #[derive(serde::Deserialize, schemars::JsonSchema)]
        struct Read {}

        /// Reset the clock, losing its time.
        #[derive(serde::Deserialize, schemars::JsonSchema)]
        struct Reset {}

        /// Wind the clock once more.
        #[derive(serde::Deserialize, schemars::JsonSchema)]
        struct Wind {
            /// A note to wind it with.
            note: Option<String>,
        }

        let wound = self.wound.clone();
        vec![
            Command::named("clock_read", Effect::Reads, |_: Read| async { Ok("noon") }),
            Command::named("clock_reset", Effect::Destroys, |_: Reset| async {
                Ok("reset")
            }),
            Command::named("clock_wind", Effect::Writes, move |wind: Wind| {
                let wound = wound.clone();
                async move {
                    if wind.note.is_some() {
                        *NOTE.lock().unwrap() = wind.note;
                    }
                    Ok(wound.fetch_add(1, Ordering::SeqCst) + 1)
                }
            }),
        ]
    }
}

fn clock(_: &Setup) -> anyhow::Result<Built> {
    Built::now(Clock::default())
}

const CLOCK_LISTED: Listing = listed(
    "clock",
    &[],
    &["clock_read", "clock_reset", "clock_wind"],
    &clock,
);

/// A set for a client that wants the clock and to reach the rest.
const HOME: ToolSet = ToolSet {
    name: "home",
    tools: &[
        "clock_read",
        "command_search",
        "command_read",
        "command_change",
    ],
    instructions: |_| "The home: read the clock, find the rest.".into(),
    vocabulary: &[],
    forward: &[],
    changes: None,
    mark: None,
    unlisted: &[],
    renamed: &[],
    clients: &[],
};

/// One `tools/call` on `path`: the tool's answer, or its error's code.
async fn called(node: &Running, path: &str, tool: &str, arguments: Value) -> Result<Value, String> {
    let call = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": tool, "arguments": arguments },
    });
    let (status, body) = rpc(node, path, call).await;
    assert_eq!(status, 200, "{body}");
    let answer: Value = serde_json::from_str(&body).unwrap();
    let result = &answer["result"];
    let text: Value = serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    if result["isError"] == true {
        Err(text["code"].as_str().unwrap().to_owned())
    } else {
        Ok(text)
    }
}

/// Every tool says what it does to the world, from its command's effect,
/// so a client asks before a write and not before a read.
#[tokio::test(flavor = "multi_thread")]
async fn every_tool_is_annotated_from_its_commands_effect() {
    let node = start(&[LIGHTS_LISTED, CLOCK_LISTED], "").await.unwrap();
    let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    let (_, body) = rpc(&node, "/mcp", list).await;
    let answer: Value = serde_json::from_str(&body).unwrap();
    let tools = answer["result"]["tools"].as_array().unwrap();
    let tool = |name: &str| tools.iter().find(|t| t["name"] == name).unwrap().clone();
    assert_eq!(tool("clock_read")["title"], "Clock read");
    assert_eq!(
        tool("clock_read")["annotations"],
        json!({ "readOnlyHint": true, "openWorldHint": false })
    );
    assert_eq!(
        tool("lights_switch")["annotations"],
        json!({ "readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false })
    );
    assert_eq!(
        tool("clock_reset")["annotations"],
        json!({ "readOnlyHint": false, "destructiveHint": true, "openWorldHint": false })
    );
    for tool in tools {
        assert!(tool["annotations"]["readOnlyHint"].is_boolean(), "{tool}");
    }
    node.stop().await.unwrap();
}

/// A tool set is an MCP server of chosen commands from any area, with
/// tools of its own that find and run every other command, each only for
/// what it is: a read through `command_read`, a change through `command_change`.
#[tokio::test(flavor = "multi_thread")]
async fn a_tool_set_serves_its_commands_and_reaches_the_rest_as_they_are() {
    let node = start_with(&[LIGHTS_LISTED, CLOCK_LISTED], &[HOME], "")
        .await
        .unwrap();
    let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    let (status, body) = rpc(&node, "/mcp/home", list.clone()).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        tool_names(&body),
        [
            "clock_read",
            "command_search",
            "command_read",
            "command_change"
        ]
    );
    let answer: Value = serde_json::from_str(&body).unwrap();
    let annotations = |at: usize| answer["result"]["tools"][at]["annotations"].clone();
    assert_eq!(annotations(2)["readOnlyHint"], true, "command_read");
    assert_eq!(annotations(3)["destructiveHint"], true, "command_change");
    let (_, every) = rpc(&node, "/mcp", list.clone()).await;
    assert!(
        !tool_names(&every).iter().any(|t| t.starts_with("command_")),
        "the set's own tools are only in the set"
    );
    let initialize = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} });
    let (_, body) = rpc(&node, "/mcp/home", initialize).await;
    let said: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        said["result"]["instructions"],
        "The home: read the clock, find the rest."
    );
    let (status, body) = rpc(&node, "/mcp/home,clock", list.clone()).await;
    assert_eq!(status, 404, "{body}");

    // What it lists it runs; what it does not, it says how to reach.
    assert_eq!(
        called(&node, "/mcp/home", "clock_read", json!({})).await,
        Ok(json!("noon"))
    );
    let call = json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": { "name": "clock_reset", "arguments": {} },
    });
    let (_, body) = rpc(&node, "/mcp/home", call).await;
    assert!(
        body.contains("Unknown tool: clock_reset; run it here with command_read or command_change"),
        "{body}"
    );

    // Found by words, with how to run each.
    let found = called(
        &node,
        "/mcp/home",
        "command_search",
        json!({ "query": "reset clock" }),
    )
    .await
    .unwrap();
    assert_eq!(found["commands"][0]["name"], "clock_reset", "{found}");
    assert_eq!(found["commands"][0]["run_with"], "command_change");

    // A read runs as a read, a change as a change, never the other way.
    let read = async |tool: &str, command: &str, arguments: Value| {
        called(
            &node,
            "/mcp/home",
            tool,
            json!({ "command": command, "arguments": arguments }),
        )
        .await
    };
    assert_eq!(
        read("command_read", "clock_read", json!({})).await,
        Ok(json!({"result": "noon"}))
    );
    assert_eq!(
        read("command_read", "clock_reset", json!({})).await,
        Err("not_read_only".into())
    );
    assert_eq!(
        read("command_read", "lights_switch", json!({ "level": 2 })).await,
        Err("not_read_only".into())
    );
    assert_eq!(
        read("command_change", "clock_read", json!({})).await,
        Err("read_only".into())
    );
    assert_eq!(
        read("command_change", "lights_switch", json!({ "level": 2 })).await,
        Ok(json!({ "level": 2 }))
    );
    // The command's own checks and the node's still hold.
    assert_eq!(
        read("command_change", "lights_switch", json!({})).await,
        Err("no_level".into())
    );
    assert_eq!(
        read(
            "command_change",
            "clock_reset",
            json!({ "node": "elsewhere" })
        )
        .await,
        Err("unknown_node".into())
    );
    assert_eq!(
        read("command_change", "config_show", json!({})).await,
        Err("read_only".into()),
        "the node's own commands are reached too"
    );
    assert_eq!(
        read("command_read", "nope", json!({})).await,
        Err("unknown_command".into())
    );
    // A key among the relayed command's arguments: a retry runs it once.
    let wound = || {
        read(
            "command_change",
            "clock_wind",
            json!({ "idempotency_key": "w1" }),
        )
    };
    assert_eq!(wound().await, Ok(json!({ "result": 1 })));
    assert_eq!(wound().await, Ok(json!({ "result": 1 })));
    let next = read("command_change", "clock_wind", json!({})).await;
    assert_eq!(next, Ok(json!({ "result": 2 })), "the retry wound it again");
    node.stop().await.unwrap();
}

/// A tool taken off a set's list still answers to its name, for a chat that
/// keeps the list it loaded; a chat that reads the new one finds the command
/// and runs it through a relay.
#[tokio::test(flavor = "multi_thread")]
async fn a_tool_a_set_no_longer_lists_still_answers() {
    const SHORT: ToolSet = ToolSet {
        name: "short",
        unlisted: &["clock_reset"],
        ..HOME
    };
    let node = start_with(&[CLOCK_LISTED], &[SHORT], "").await.unwrap();
    let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    let (_, body) = rpc(&node, "/mcp/short", list).await;
    assert_eq!(tool_names(&body), HOME.tools);
    let direct = called(&node, "/mcp/short", "clock_reset", json!({})).await;
    assert!(direct.is_ok(), "{direct:?}");
    let query = json!({ "query": "clock_reset" });
    let found = called(&node, "/mcp/short", "command_search", query).await;
    let first = &found.unwrap()["commands"][0];
    assert_eq!(first["name"], "clock_reset", "{first}");
    assert_eq!(first["run_with"], "command_change", "{first}");
    node.stop().await.unwrap();
}

/// A set whose `command_change` runs only the changes it lists: the others
/// are found without a tool to run them, and refused however asked.
#[tokio::test(flavor = "multi_thread")]
async fn a_bounded_change_runs_only_what_its_set_lists() {
    const BOUNDED: ToolSet = ToolSet {
        name: "bounded",
        changes: Some(&["clock_wind"]),
        ..HOME
    };
    let node = start_with(&[CLOCK_LISTED], &[BOUNDED], "").await.unwrap();
    let change = async |command: &str, arguments: Value| {
        called(
            &node,
            "/mcp/bounded",
            "command_change",
            json!({ "command": command, "arguments": arguments }),
        )
        .await
    };
    assert_eq!(
        change("clock_wind", json!({})).await,
        Ok(json!({ "result": 1 }))
    );
    assert_eq!(
        change("clock_reset", json!({})).await,
        Err("not_offered".into())
    );
    assert_eq!(
        change("view_open", json!({})).await,
        Err("not_offered".into()),
        "the node's own changes are bounded too"
    );
    let found = async |query: &str| {
        called(
            &node,
            "/mcp/bounded",
            "command_search",
            json!({ "query": query }),
        )
        .await
        .unwrap()
    };
    let reset = found("clock_reset").await;
    assert_eq!(reset["commands"][0]["run_with"], Value::Null, "{reset}");
    let wind = found("clock_wind").await;
    assert_eq!(wind["commands"][0]["run_with"], "command_change", "{wind}");
    node.stop().await.unwrap();
}

/// A set that would shadow a server or name a tool no area has refuses to
/// start.
#[tokio::test(flavor = "multi_thread")]
async fn a_tool_set_naming_what_is_not_there_refuses_to_start() {
    for (set, says) in [
        (
            ToolSet {
                name: "clock",
                ..HOME
            },
            "has the name of another MCP server",
        ),
        (
            ToolSet {
                tools: &["clock_read", "clock_stop"],
                ..HOME
            },
            "names clock_stop, which no area lists",
        ),
        (
            ToolSet {
                tools: &["clock_read", "clock_read"],
                ..HOME
            },
            "names clock_read twice",
        ),
        (
            ToolSet {
                renamed: &[Renamed {
                    was: "clock_wind",
                    now: "clock_read",
                    on: "2026-12-14",
                    issue: "ahjo-oec0",
                }],
                ..HOME
            },
            "says clock_wind was renamed, but it is a tool",
        ),
        (
            ToolSet {
                renamed: &[Renamed {
                    was: "clock_look",
                    now: "clock_wind",
                    on: "2026-12-14",
                    issue: "ahjo-oec0",
                }],
                ..HOME
            },
            "says clock_look became clock_wind, which it does not name",
        ),
        (
            ToolSet {
                changes: Some(&["clock_stop"]),
                ..HOME
            },
            "lets command_change run clock_stop, which none of its areas lists",
        ),
        (
            ToolSet {
                tools: &["clock_read", "command_search"],
                changes: Some(&["clock_wind"]),
                ..HOME
            },
            "lists changes but has no command_change",
        ),
    ] {
        let error = match start_with(&[CLOCK_LISTED], &[set], "").await {
            Ok(node) => {
                node.stop().await.unwrap();
                panic!("{} started", set.name);
            }
            Err(error) => format!("{error:#}"),
        };
        assert!(error.contains(says), "{error}");
    }
    // A set whose area is turned off serves what remains.
    let node = start_with(&[CLOCK_LISTED], &[HOME], "[clock]\nenabled = false\n")
        .await
        .unwrap();
    let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    let (_, body) = rpc(&node, "/mcp/home", list).await;
    assert_eq!(
        tool_names(&body),
        ["command_search", "command_read", "command_change"]
    );
    assert_eq!(
        called(
            &node,
            "/mcp/home",
            "command_read",
            json!({ "command": "clock_read" })
        )
        .await,
        Err("unknown_command".into())
    );
    node.stop().await.unwrap();
}

/// An area turned off is said to be, not unknown.
#[tokio::test(flavor = "multi_thread")]
async fn an_area_turned_off_is_no_mcp_server_and_says_so() {
    let node = start(&[LIGHTS_LISTED], "[lights]\nenabled = false\n")
        .await
        .unwrap();
    let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    let (status, body) = rpc(&node, "/mcp/lights", list).await;
    assert_eq!(
        (status, body.as_str()),
        (404, "the area lights is turned off on this node")
    );
    node.stop().await.unwrap();
}

/// The node's typed config command shows the file as it loaded it.
#[tokio::test(flavor = "multi_thread")]
async fn config_show_answers_the_file_and_each_section() {
    let node = start(
        &[listed("files", &[], &[], &files), LIGHTS_LISTED],
        "[files]\nroots = [\"/srv/notes\"]\n[lights]\nenabled = true\n",
    )
    .await
    .unwrap();
    let url = format!("http://{}/", node.address);
    let (code, all) = ahjo("config", &["show"], &url).await;
    assert_eq!(code, 0);
    let path = all["path"].as_str().unwrap();
    assert!(path.ends_with("config.toml"), "{path}");
    assert_eq!(all["sections"]["files"]["roots"], json!(["/srv/notes"]));
    assert_eq!(all["sections"]["lights"]["enabled"], json!(true));

    let (code, files) = ahjo("config", &["show", "--section", "files"], &url).await;
    assert_eq!(code, 0);
    assert_eq!(
        files["sections"],
        json!({"files": {"roots": ["/srv/notes"]}})
    );
    let (code, _) = ahjo("config", &["show", "--section", "nope"], &url).await;
    assert_eq!(code, 1);

    let client = NodeClient::new(Some(&url)).unwrap();
    let (answer, _) = client
        .request(
            Method::POST,
            "/api/call/config_show",
            Some(json!({"section":"files"})),
            None,
        )
        .await
        .unwrap();
    assert_eq!(answer, files);
    let refused = client
        .request(
            Method::POST,
            "/api/call/config_show",
            Some(json!({"section":"nope"})),
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(
        refused.downcast_ref::<NodeError>().unwrap().code,
        "unknown_section"
    );

    let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
    let (tools, _) = client
        .request(Method::POST, "/mcp", Some(list), None)
        .await
        .unwrap();
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    for own in [
        "config_show",
        "view_show",
        "view_open",
        "view_send",
        "setting_list",
        "setting_edit",
    ] {
        assert!(names.contains(&own), "{names:?}");
    }
    node.stop().await.unwrap();
}

/// An MCP tool call's answer: its value, or its error's code.
async fn tool(client: &NodeClient, name: &str, arguments: Value) -> Result<Value, String> {
    let call = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": name, "arguments": arguments },
    });
    let (answer, _) = client
        .request(Method::POST, "/mcp", Some(call), None)
        .await
        .unwrap();
    let text = answer["result"]["content"][0]["text"].as_str().unwrap();
    match answer["result"]["isError"].as_bool() {
        Some(false) => Ok(serde_json::from_str(text).unwrap()),
        _ => Err(serde_json::from_str::<Error>(text).unwrap().code),
    }
}

/// View control, the node's side, with a socket client standing in for the
/// app: it is an app once it says what it shows, and `view_open` reaches it
/// as a view command whose answer is the command's.
#[tokio::test(flavor = "multi_thread")]
async fn view_open_reaches_the_app_and_answers_its_answer() {
    let node = start(&[], "").await.unwrap();
    let url = format!("http://{}/", node.address);
    let client = NodeClient::new(Some(&url)).unwrap();
    assert_eq!(
        ahjo("view", &["show"], &url).await,
        (0, json!({"apps": []}))
    );
    assert_eq!(
        ahjo("view", &["open", "--page", "files"], &url).await.0,
        1,
        "no app"
    );
    let args = json!({ "page": "files" });
    assert_eq!(
        tool(&client, "view_open", args).await.unwrap_err(),
        "no_app"
    );
    // The brain's page moved to Ahjo Brain: said with or without an app.
    let call = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "view_open", "arguments": { "page": "brain" } },
    });
    let (answer, _) = client
        .request(Method::POST, "/mcp", Some(call), None)
        .await
        .unwrap();
    let error: Error =
        serde_json::from_str(answer["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(error.code, "no_page");
    assert!(
        error
            .message
            .contains("the brain lives in the Ahjo Brain app"),
        "{}",
        error.message
    );

    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{}/ws", node.address))
        .await
        .unwrap();
    ws.next().await.unwrap().unwrap(); // the hello
    // Not an app until it says what it shows.
    assert_eq!(
        tool(&client, "view_show", json!({})).await,
        Ok(json!({"apps": []}))
    );
    ws.send(Message::Binary(
        [&[0xb0][..], br#"{"page":"sessions"}"#].concat().into(),
    ))
    .await
    .unwrap();
    let shown = loop {
        let shown = tool(&client, "view_show", json!({})).await.unwrap();
        if shown != json!({"apps": []}) {
            break shown;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    assert_eq!(shown["apps"][0]["page"], "sessions");

    // Two things at once are refused before reaching the app.
    let two = json!({ "page": "files", "path": "/a", "item": "x" });
    assert_eq!(
        tool(&client, "view_open", two).await.unwrap_err(),
        "invalid_argument"
    );

    // The app is told, and its answer is the command's.
    let opening = {
        let client = NodeClient::new(Some(&url)).unwrap();
        tokio::spawn(async move {
            let args = json!({ "page": "files", "path": "/tmp/x" });
            tool(&client, "view_open", args).await
        })
    };
    let told = ws.next().await.unwrap().unwrap().into_data();
    assert_eq!(told[0], 0xb8);
    let command: Value = serde_json::from_slice(&told[5..]).unwrap();
    assert_eq!(
        command,
        json!({ "do": "open", "page": "files", "path": "/tmp/x", "node": node.node.id })
    );
    let answer = br#"{"ok":true,"view":{"page":"files"}}"#;
    ws.send(Message::Binary(
        [&[0xb1][..], &told[1..5], answer].concat().into(),
    ))
    .await
    .unwrap();
    assert_eq!(opening.await.unwrap(), Ok(json!({ "page": "files" })));

    // Text to send reaches the app as a send, answered as an open is.
    assert_eq!(
        tool(&client, "view_send", json!({ "text": " " }))
            .await
            .unwrap_err(),
        "invalid_argument"
    );
    let sending = {
        let client = NodeClient::new(Some(&url)).unwrap();
        tokio::spawn(async move {
            let args = json!({ "text": "brain page knowledge/a/b.md" });
            tool(&client, "view_send", args).await
        })
    };
    let told = ws.next().await.unwrap().unwrap().into_data();
    let command: Value = serde_json::from_slice(&told[5..]).unwrap();
    assert_eq!(
        command,
        json!({ "do": "send", "reference": "brain page knowledge/a/b.md" })
    );
    let answer = br#"{"ok":true,"view":{"page":"sessions"}}"#;
    ws.send(Message::Binary(
        [&[0xb1][..], &told[1..5], answer].concat().into(),
    ))
    .await
    .unwrap();
    assert_eq!(sending.await.unwrap(), Ok(json!({ "page": "sessions" })));

    // The user's own press in another app says so: the app opens its panel.
    let sending = {
        let client = NodeClient::new(Some(&url)).unwrap();
        tokio::spawn(async move {
            let call = json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {
                    "name": "view_send", "arguments": { "text": "a page" },
                    "_meta": { ahjo_core::view::BY_USER: true },
                },
            });
            let sent = client.request(Method::POST, "/mcp", Some(call), None);
            sent.await.unwrap();
        })
    };
    let told = ws.next().await.unwrap().unwrap().into_data();
    let command: Value = serde_json::from_slice(&told[5..]).unwrap();
    assert_eq!(
        command,
        json!({ "do": "send", "reference": "a page", "by_user": true })
    );
    ws.send(Message::Binary(
        [&[0xb1][..], &told[1..5], answer].concat().into(),
    ))
    .await
    .unwrap();
    sending.await.unwrap();

    // So does what is opened as the user.
    let sending = {
        let client = NodeClient::new(Some(&url)).unwrap();
        tokio::spawn(async move {
            let call = json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {
                    "name": "view_open", "arguments": { "page": "sessions" },
                    "_meta": { ahjo_core::view::BY_USER: true },
                },
            });
            let sent = client.request(Method::POST, "/mcp", Some(call), None);
            sent.await.unwrap();
        })
    };
    let told = ws.next().await.unwrap().unwrap().into_data();
    let command: Value = serde_json::from_slice(&told[5..]).unwrap();
    assert_eq!(
        command,
        json!({ "do": "open", "page": "sessions", "by_user": true })
    );
    ws.send(Message::Binary(
        [&[0xb1][..], &told[1..5], answer].concat().into(),
    ))
    .await
    .unwrap();
    sending.await.unwrap();

    // An app that does not answer.
    let args = json!({ "page": "files" });
    assert_eq!(
        tool(&client, "view_open", args).await.unwrap_err(),
        "timeout"
    );

    // Gone, it is no app.
    drop(ws);
    let mut shown = json!(null);
    for _ in 0..100 {
        shown = tool(&client, "view_show", json!({})).await.unwrap();
        if shown == json!({"apps": []}) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(shown, json!({"apps": []}));
    node.stop().await.unwrap();
}

/// An app of view control, played by the test: it says it shows `page`.
async fn app(address: std::net::SocketAddr, page: &str) -> App {
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{address}/ws"))
        .await
        .unwrap();
    ws.next().await.unwrap().unwrap(); // the hello
    let shown = [&[0xb0][..], json!({ "page": page }).to_string().as_bytes()].concat();
    ws.send(Message::Binary(shown.into())).await.unwrap();
    App(ws)
}

struct App(
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
);

impl App {
    /// The next view command, which it answers with `answer`.
    async fn answers(&mut self, answer: Value) -> Value {
        let told = self.0.next().await.unwrap().unwrap().into_data();
        assert_eq!(told[0], 0xb8);
        let done = [&[0xb1][..], &told[1..5], answer.to_string().as_bytes()].concat();
        self.0.send(Message::Binary(done.into())).await.unwrap();
        serde_json::from_slice(&told[5..]).unwrap()
    }
}

/// The settings are the apps' own: each app answers for itself, one of an
/// older build says it cannot, and a change goes to one app only, named
/// when several are connected.
#[tokio::test(flavor = "multi_thread")]
async fn a_setting_is_listed_and_changed_in_the_app_that_keeps_it() {
    let node = start(&[], "").await.unwrap();
    let url = format!("http://{}/", node.address);
    let client = NodeClient::new(Some(&url)).unwrap();
    let list = async |arguments: Value| tool(&client, "setting_list", arguments).await;
    let edit = async |arguments: Value| tool(&client, "setting_edit", arguments).await;
    let saga = json!({ "setting": "app.theme", "value": "saga" });
    assert_eq!(list(json!({})).await.unwrap_err(), "no_app");
    assert_eq!(edit(saga.clone()).await.unwrap_err(), "no_app");

    let connected = async |count: usize| {
        for _ in 0..500 {
            let shown = tool(&client, "view_show", json!({})).await.unwrap();
            let apps = shown["apps"].as_array().unwrap().clone();
            if apps.len() == count {
                return apps;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("never {count} apps");
    };
    let mut desk = app(node.address, "sessions").await;
    let first = connected(1).await[0]["app"].clone();
    let theme = |value: &str| json!({ "setting": "app.theme", "label": "Theme", "value": value });
    let (changed, told) = tokio::join!(
        edit(saga.clone()),
        desk.answers(json!({ "ok": true, "setting": theme("saga") }))
    );
    assert_eq!(
        told,
        json!({ "do": "set", "setting": "app.theme", "value": "saga" })
    );
    let mut said = theme("saga");
    said["app"] = first.clone();
    assert_eq!(changed, Ok(said));

    let mut older = app(node.address, "files").await;
    let apps = connected(2).await;
    let second = apps.iter().find(|a| a["app"] != first).unwrap()["app"].clone();
    assert_eq!(edit(saga.clone()).await.unwrap_err(), "several_apps");
    let old = json!({ "ok": false, "error": "this app does not do \"settings\"" });
    let (listed, told, _) = tokio::join!(
        list(json!({})),
        desk.answers(json!({ "ok": true, "settings": [theme("saga")] })),
        older.answers(old.clone())
    );
    assert_eq!(told, json!({ "do": "settings" }));
    assert_eq!(
        listed,
        Ok(json!({ "apps": [
            { "app": first, "settings": [theme("saga")] },
            { "app": second, "settings": [], "error": "this app does not do \"settings\"" },
        ] }))
    );
    // One that goes before it answers leaves the other's settings.
    let mut going = app(node.address, "relays").await;
    connected(3).await;
    let (listed, _, _, _) = tokio::join!(
        list(json!({})),
        desk.answers(json!({ "ok": true, "settings": [theme("saga")] })),
        older.answers(old.clone()),
        async {
            going.0.next().await.unwrap().unwrap();
            going.0.close(None).await.unwrap();
        }
    );
    let listed = listed.unwrap();
    assert_eq!(listed["apps"][0]["settings"], json!([theme("saga")]));
    let gone = listed["apps"][2]["error"].as_str().unwrap();
    assert!(gone.contains("went before it answered"), "{gone}");
    connected(2).await;
    // Asked for alone, its refusal is the answer.
    let (refused, _) = tokio::join!(list(json!({ "app": second })), older.answers(old));
    assert_eq!(refused.unwrap_err(), "view_refused");
    let mut named = saga;
    named["app"] = first;
    let refusal = json!({ "ok": false, "error": "Theme takes one of night, saga" });
    let (refused, _) = tokio::join!(edit(named), desk.answers(refusal));
    assert_eq!(refused.unwrap_err(), "view_refused");
    assert_eq!(list(json!({ "app": 9999 })).await.unwrap_err(), "no_app");
    node.stop().await.unwrap();
}

/// A camera whose snap answers a picture: what a command marks
/// `x-ahjo-image` in its answer.
struct Camera;

/// Take a picture.
#[derive(serde::Deserialize, schemars::JsonSchema)]
struct Snap {}

#[derive(serde::Serialize, schemars::JsonSchema)]
struct Snapped {
    width: u32,
    #[schemars(extend("x-ahjo-image" = true))]
    picture: Picture,
}

#[derive(serde::Serialize, schemars::JsonSchema)]
struct Picture {
    mime_type: &'static str,
    data: &'static str,
}

impl Area for Camera {
    fn commands(&self) -> Vec<Command> {
        vec![Command::named(
            "camera_snap",
            Effect::Reads,
            |_: Snap| async {
                Ok(Snapped {
                    width: 1,
                    picture: Picture {
                        mime_type: "image/png",
                        data: "iVBORw0K",
                    },
                })
            },
        )]
    }
}

const CAMERA_LISTED: Listing = listed("camera", &[], &["camera_snap"], &|_| Built::now(Camera));

/// MCP gives a command's image as image content after the text, called
/// directly or through `command_read`, and its structured result keeps it:
/// ChatGPT reads only the structured result.
#[tokio::test(flavor = "multi_thread")]
async fn a_commands_image_is_image_content() {
    let node = start_with(&[CAMERA_LISTED], &[HOME_CAMERA], "")
        .await
        .unwrap();
    // An area's server leaves the output schema out, naming the image
    // field in `_meta` for the command line; asked, it gives the schema.
    let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    let (_, body) = rpc(&node, "/mcp/camera", list).await;
    let listed: Value = serde_json::from_str(&body).unwrap();
    let tool = &listed["result"]["tools"][0];
    assert!(tool.get("outputSchema").is_none(), "{tool}");
    assert_eq!(tool["_meta"]["ahjo/image"], "picture", "{tool}");
    let list = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/list",
        "params": { "_meta": { "ahjo/outputs": true } },
    });
    let (_, body) = rpc(&node, "/mcp/camera", list).await;
    let listed: Value = serde_json::from_str(&body).unwrap();
    let output = &listed["result"]["tools"][0]["outputSchema"];
    assert_eq!(output["required"], json!(["width", "picture"]), "{output}");
    assert_eq!(output["properties"]["picture"]["x-ahjo-image"], true);
    for (path, tool, arguments) in [
        ("/mcp/camera", "camera_snap", json!({})),
        (
            "/mcp/home",
            "command_read",
            json!({ "command": "camera_snap" }),
        ),
        // By the old name of the relay, of the command, and of both.
        (
            "/mcp/home",
            "swarm_read",
            json!({ "command": "camera_snap" }),
        ),
        (
            "/mcp/home",
            "command_read",
            json!({ "command": "camera_look" }),
        ),
        (
            "/mcp/home",
            "swarm_read",
            json!({ "command": "camera_look" }),
        ),
    ] {
        let call = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": tool, "arguments": arguments },
        });
        let (_, body) = rpc(&node, path, call).await;
        let result = serde_json::from_str::<Value>(&body).unwrap()["result"].take();
        assert_eq!(
            result["content"],
            json!([
                { "type": "text", "text": r#"{"width":1}"# },
                { "type": "image", "data": "iVBORw0K", "mimeType": "image/png" },
            ]),
            "{tool}"
        );
        assert_eq!(
            result["structuredContent"],
            json!({ "width": 1, "picture": { "mime_type": "image/png", "data": "iVBORw0K" } }),
            "{tool}"
        );
    }
    node.stop().await.unwrap();
}

const HOME_CAMERA: ToolSet = ToolSet {
    name: "home",
    tools: &["command_read", "camera_snap"],
    instructions: |_| "The home.".into(),
    vocabulary: &[],
    forward: &[],
    changes: None,
    mark: None,
    unlisted: &[],
    renamed: &[
        Renamed {
            was: "swarm_read",
            now: "command_read",
            on: "2026-12-23",
            issue: "ahjo-k1dq.5",
        },
        Renamed {
            was: "camera_look",
            now: "camera_snap",
            on: "2026-12-23",
            issue: "ahjo-k1dq.5",
        },
    ],
    clients: &[],
};

/// A command knows which door its call came in by, on a blocking thread
/// too: MCP, directly or through `command_change`, or the app's `/api/call`.
#[tokio::test(flavor = "multi_thread")]
async fn a_command_knows_its_calls_transport() {
    use ahjo_node_kit::mcp::{Transport, blocking, transport};

    /// Say which transport called.
    #[derive(serde::Deserialize, schemars::JsonSchema)]
    struct Ask {}

    struct Door;
    impl Area for Door {
        fn commands(&self) -> Vec<Command> {
            vec![Command::named(
                "door_mark",
                Effect::Writes,
                |_: Ask| async {
                    let here = transport();
                    let there = blocking(transport).await.unwrap();
                    assert_eq!(here, there, "a blocking thread sees the call's transport");
                    Ok(match here {
                        Some(Transport::Mcp) => "mcp",
                        Some(Transport::App) => "app",
                        None => "none",
                    })
                },
            )]
        }
    }
    fn door(_: &Setup) -> anyhow::Result<Built> {
        Built::now(Door)
    }
    const SET: ToolSet = ToolSet {
        name: "doors",
        tools: &["command_change"],
        instructions: |_| "Doors.".into(),
        vocabulary: &[],
        forward: &[],
        changes: None,
        mark: None,
        unlisted: &[],
        renamed: &[],
        clients: &[],
    };
    let node = start_with(&[listed("door", &[], &["door_mark"], &door)], &[SET], "")
        .await
        .unwrap();
    assert_eq!(
        called(&node, "/mcp", "door_mark", json!({})).await,
        Ok(json!("mcp"))
    );
    assert_eq!(
        called(
            &node,
            "/mcp/doors",
            "command_change",
            json!({"command": "door_mark", "arguments": {}})
        )
        .await,
        Ok(json!({"result": "mcp"}))
    );
    let (status, body) = post(&node, "/api/call/door_mark", json!({}), "").await;
    assert_eq!((status, body.as_str()), (200, "\"app\""));
    assert_eq!(transport(), None, "outside a call");
    node.stop().await.unwrap();
}

/// A set for a connector: the clock, its reset and wind as its own tools,
/// and the reads of the rest; nothing that runs any change.
const DOOR: ToolSet = ToolSet {
    name: "door",
    tools: &[
        "clock_read",
        "clock_reset",
        "clock_wind",
        "command_search",
        "command_read",
    ],
    instructions: |_| "The door.".into(),
    vocabulary: &[],
    forward: &[],
    changes: None,
    mark: Some(mark_note),
    unlisted: &[],
    renamed: &[],
    clients: &[],
};

/// Starts a `clock_wind` note with where it came from.
fn mark_note(arrival: &ahjo_node_kit::mcp::Arrival, args: &mut Value) {
    if arrival.tool == "clock_wind"
        && let Some(note) = args.get_mut("note")
    {
        *note = json!(format!(
            "[via {} from {}] {}",
            arrival.set,
            arrival.product,
            note.as_str().unwrap_or_default()
        ));
    }
}

/// The connectors' door serves the tool sets alone. Each call through it,
/// reads too, is recorded in the node's dir; the notify command is run only
/// for clients the door has not seen before, once for those that come
/// together, also when the node restarts before it has told them, and not
/// for a change, nor for one that could not be recorded. A call through the node's own door is
/// neither recorded nor told.
#[tokio::test(flavor = "multi_thread")]
async fn the_connectors_door_records_each_change_and_tells_only_new_clients() {
    use std::os::unix::fs::PermissionsExt;
    let scratch = std::env::temp_dir().join(format!("ahjo-door-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).unwrap();
    let dir = scratch.join("node");
    // Each notice runs its own notify process, and two can run at once, so
    // each is kept whole in a file of its own, put in place once written.
    let notices = scratch.join("notices");
    std::fs::create_dir_all(&notices).unwrap();
    let notify = scratch.join("notify");
    std::fs::write(
        &notify,
        format!(
            "#!/bin/sh\nt=$(mktemp '{0}/.notice.XXXXXX')\ncat > \"$t\"\nmv \"$t\" \"$t.json\"\n",
            notices.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&notify, std::fs::Permissions::from_mode(0o755)).unwrap();
    let config = format!(
        "[node]\nconnectors = {{ listen = \"127.0.0.1:0\", notify_command = \"{}\" }}\n",
        notify.display()
    );
    let start = || {
        start_in(
            dir.clone(),
            &[LIGHTS_LISTED, CLOCK_LISTED],
            &[DOOR],
            &config,
        )
    };
    let node = start().await.unwrap();
    let door = node.connectors.expect("the door is open");
    let call = |name: &str| {
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": name, "arguments": {} } })
    };
    // The subjects told so far, once the notices due have come, sorted:
    // notices told at once run at once, in no promised order.
    let told = |count: usize| {
        let notices = notices.clone();
        async move {
            let written = || -> Vec<std::path::PathBuf> {
                std::fs::read_dir(&notices)
                    .unwrap()
                    .map(|e| e.unwrap().path())
                    .filter(|p| p.extension().is_some_and(|e| e == "json"))
                    .collect()
            };
            for _ in 0..100 {
                if written().len() >= count {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            // Long enough for a wrong further notice to have come.
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            let mut subjects: Vec<String> = written()
                .iter()
                .map(|p| {
                    let notice: Value =
                        serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
                    assert_eq!(notice["kind"], "connector_write", "{notice}");
                    notice["subject"].as_str().unwrap().to_owned()
                })
                .collect();
            subjects.sort();
            subjects
        }
    };

    // Only a tool set answers at the door.
    for path in ["/mcp", "/mcp/clock", "/api/health", "/api/call/clock_reset"] {
        let (status, _) = post_at(door, path, call("clock_reset")).await;
        assert_eq!(status, 404, "{path}");
    }
    let untold = || {
        std::fs::read_to_string(dir.join("connector-clients-untold"))
            .unwrap_or_default()
            .lines()
            .count()
    };
    assert_eq!(untold(), 0, "a refused path is no client");

    let (status, body) = post_at(door, "/mcp/door", call("clock_read")).await;
    assert_eq!(status, 200, "{body}");
    let first_answer = body.len();
    let (_, body) = post_at(door, "/mcp/door", call("clock_reset")).await;
    assert!(body.contains("\"isError\":false"), "{body}");
    // The same changes through the node's own door are neither kept nor told.
    let (_, body) = rpc(&node, "/mcp/door", call("clock_reset")).await;
    assert!(body.contains("\"isError\":false"), "{body}");
    let (_, body) = rpc(&node, "/mcp/door", call("clock_wind")).await;
    assert!(body.contains("\"isError\":false"), "{body}");
    // The first client is new; its routine reset is only recorded.
    assert_eq!(untold(), 1);
    let (_, body) = post_at(door, "/mcp/door", call("clock_wind")).await;
    assert!(body.contains("\"isError\":false"), "{body}");
    let (_, body) = post_as(door, "/mcp/door", Some("curl/8.5.0"), call("clock_read")).await;
    assert!(body.contains("\"isError\":false"), "{body}");
    // Another version of the same client is not new.
    post_as(door, "/mcp/door", Some("curl/8.6.0"), call("clock_read")).await;
    assert_eq!(untold(), 2);
    assert!(told(0).await.is_empty(), "they wait for others to come");
    // Every call through the door is recorded, reads too, each saying
    // whether it changes something.
    let calls: Vec<Value> = std::fs::read_to_string(dir.join("connector-calls.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let recorded: Vec<_> = calls
        .iter()
        .map(|c| (c["tool"].as_str().unwrap(), c["changes"].as_bool().unwrap()))
        .collect();
    assert_eq!(
        recorded,
        [
            ("clock_read", false),
            ("clock_reset", true),
            ("clock_wind", true),
            ("clock_read", false),
            ("clock_read", false),
        ]
    );
    assert!(
        calls
            .iter()
            .all(|c| c["set"] == "door" && c["outcome"] == "done")
    );
    // With the size of the message that answered it, never the answer.
    assert_eq!(calls[0]["answer_bytes"], first_answer, "{}", calls[0]);
    assert!(calls.iter().all(|c| c["answer_bytes"].as_u64() > Some(0)));

    // Search finds the change with the tool that runs it here.
    let (_, body) = post_at(
        door,
        "/mcp/door",
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "command_search", "arguments": { "query": "reset clock" } } }),
    )
    .await;
    assert!(body.contains("\"run_with\":\"clock_reset\""), "{body}");
    node.stop().await.unwrap();

    // The clients seen are kept: after a restart, the same ones are not new,
    // and those it had not told yet are told, in one notice.
    let node = start().await.unwrap();
    let both = ["Ahjo: 2 new clients are using the connectors"];
    assert_eq!(told(1).await, both);
    assert_eq!(untold(), 0);
    let door = node.connectors.expect("the door is open");
    post_at(door, "/mcp/door", call("clock_read")).await;
    post_as(door, "/mcp/door", Some("curl/8.5.0"), call("clock_read")).await;
    assert_eq!(untold(), 0);
    assert_eq!(told(1).await, both);

    // A change that cannot be recorded is run, and is no mail either.
    let calls_file = dir.join("connector-calls.jsonl");
    let aside = dir.join("calls-aside");
    std::fs::rename(&calls_file, &aside).unwrap();
    std::fs::create_dir(&calls_file).unwrap();
    let (_, body) = post_at(door, "/mcp/door", call("clock_wind")).await;
    assert!(body.contains("\"isError\":false"), "{body}");
    assert_eq!(untold(), 0);
    assert_eq!(told(1).await, both);
    std::fs::remove_dir(&calls_file).unwrap();
    std::fs::rename(&aside, &calls_file).unwrap();

    // The set marks a note through the door with where it came from;
    // through the node's own door it stays as sent.
    let wind = |note: &str| {
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "clock_wind", "arguments": { "note": note },
                            "_meta": { "chat": "c1" } } })
    };
    post_as(door, "/mcp/door", Some("curl/8.5.0"), wind("go")).await;
    assert_eq!(
        NOTE.lock().unwrap().as_deref(),
        Some("[via door from curl] go")
    );
    rpc(&node, "/mcp/door", wind("go")).await;
    assert_eq!(NOTE.lock().unwrap().as_deref(), Some("go"));
    // The record keeps what the chat sent, before the mark.
    let last = std::fs::read_to_string(dir.join("connector-calls.jsonl")).unwrap();
    let last: Value = serde_json::from_str(last.lines().last().unwrap()).unwrap();
    assert_eq!(last["arguments"]["note"], "go", "{last}");
    // and what the client said of where it came from.
    assert_eq!(last["from"]["meta"]["chat"], "c1", "{last}");
    assert_eq!(last["from"]["agent"], "curl/8.5.0", "{last}");
    // In record version 1, with the change's result and where it ran.
    assert_eq!(
        (last["v"].as_u64(), last["truncated"].as_bool()),
        (Some(1), Some(false))
    );
    assert!(
        last["result"].is_number() && last["node"].is_string(),
        "{last}"
    );

    // A retry with the same key is the same call, though each is marked
    // anew: the guard compares what the chat sent.
    let keyed = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "clock_wind",
                    "arguments": { "note": "again", "idempotency_key": "k1" } } });
    let first = post_as(door, "/mcp/door", Some("curl/8.5.0"), keyed.clone()).await;
    let retry = post_as(door, "/mcp/door", Some("curl/8.5.0"), keyed).await;
    assert!(!retry.1.contains("idempotency_conflict"), "{}", retry.1);
    assert_eq!(first, retry);
    // A tool the set has not is the chat's fumble, and is kept too.
    let (_, refused) = post_as(door, "/mcp/door", Some("curl/8.5.0"), call("clock_melt")).await;
    let last = std::fs::read_to_string(dir.join("connector-calls.jsonl")).unwrap();
    let last: Value = serde_json::from_str(last.lines().last().unwrap()).unwrap();
    assert_eq!(
        (last["tool"].as_str(), last["error"].as_str()),
        (Some("clock_melt"), Some("unknown tool")),
        "{last}"
    );
    assert_eq!(last["answer_bytes"], refused.len(), "{last}");
    node.stop().await.unwrap();
    let _ = std::fs::remove_dir_all(&scratch);
}

/// A test that shows the secret in the node's folder is recorded as a test,
/// is not told, and makes no client known. The same call without it, with
/// a wrong one or with the test's name alone is told, though it comes from
/// this machine too, and so is one that Cloudflare brought. What was shown is
/// in no answer and in no file the door keeps.
#[tokio::test(flavor = "multi_thread")]
async fn only_a_call_with_this_machines_secret_is_a_test() {
    use std::os::unix::fs::PermissionsExt;
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path();
    let config =
        "[node]\nconnectors = { listen = \"127.0.0.1:0\", notify_command = \"/bin/true\" }\n";
    let node = start_in(dir.to_owned(), &[CLOCK_LISTED], &[DOOR], config)
        .await
        .unwrap();
    let door = node.connectors.expect("the door is open");
    // Made while the node runs, as the first test run makes it.
    let secret = "0a1b2c3d".repeat(8);
    let proof = dir.join("connector-test-proof");
    std::fs::write(&proof, format!("{secret}\n")).unwrap();
    std::fs::set_permissions(&proof, std::fs::Permissions::from_mode(0o600)).unwrap();

    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
    let ask = |method: &str| {
        json!({ "jsonrpc": "2.0", "id": 1, "method": method,
                "params": { "name": "clock_read", "arguments": {} } })
    };
    let shown = format!("check/1\r\nX-Ahjo-Test: {secret}");
    for method in ["tools/list", "tools/call", "tools/call"] {
        let (status, body) = post_as(door, "/mcp/door", Some(&shown), ask(method)).await;
        assert_eq!(status, 200, "{body}");
        assert!(!body.contains(&secret), "{body}");
    }
    assert_eq!(read("connector-clients"), "", "a test makes no name known");
    assert_eq!(read("connector-clients-untold"), "");

    let wrong = "0".repeat(64);
    for (at, agent) in [
        "check/1".to_owned(),
        format!("wrong/1\r\nX-Ahjo-Test: {wrong}"),
        "empty/1\r\nX-Ahjo-Test: ".to_owned(),
        format!("tunnel/1\r\nCf-Connecting-IP: 203.0.113.7\r\nX-Ahjo-Test: {secret}"),
    ]
    .iter()
    .enumerate()
    {
        let (status, _) = post_as(door, "/mcp/door", Some(agent), ask("tools/call")).await;
        assert_eq!(status, 200);
        assert_eq!(read("connector-clients-untold").lines().count(), at + 1);
        assert_eq!(read("connector-clients").lines().count(), at + 1);
    }

    let calls = read("connector-calls.jsonl");
    let tests: Vec<bool> = calls
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap()["test"] == true)
        .collect();
    assert_eq!(tests, [true, true, false, false, false, false]);
    for kept in [
        "connector-calls.jsonl",
        "connector-clients",
        "connector-clients-untold",
    ] {
        let kept = read(kept);
        assert!(!kept.contains(&secret) && !kept.contains(&wrong), "{kept}");
    }
    node.stop().await.unwrap();
}

/// A call through the connectors' door whose chat leaves before the answer
/// goes on to its end and is recorded once, like one whose chat stays: a
/// change with a key, one without, and a read.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_whose_chat_left_is_finished_and_recorded_once() {
    use tokio::io::AsyncWriteExt;
    use tokio::sync::Semaphore;

    /// Calls that have begun, and leave for them to end.
    static BEGUN: Semaphore = Semaphore::const_new(0);
    static END: Semaphore = Semaphore::const_new(0);

    #[derive(serde::Deserialize, schemars::JsonSchema)]
    struct Pull {}
    async fn pull(_: Pull) -> Result<&'static str, ahjo_core::Error> {
        BEGUN.add_permits(1);
        END.acquire().await.unwrap().forget();
        Ok("pulled")
    }
    struct Rope;
    impl Area for Rope {
        fn commands(&self) -> Vec<Command> {
            vec![
                Command::named("rope_pull", Effect::Writes, pull),
                Command::named("rope_watch", Effect::Reads, pull),
            ]
        }
    }
    fn rope(_: &Setup) -> anyhow::Result<Built> {
        Built::now(Rope)
    }
    const ROPE: ToolSet = ToolSet {
        name: "chat",
        tools: &["rope_pull", "rope_watch"],
        mark: None,
        ..DOOR
    };

    let scratch = tempfile::tempdir().unwrap();
    let node = start_in(
        scratch.path().to_owned(),
        &[listed("rope", &[], &["rope_pull", "rope_watch"], &rope)],
        &[ROPE],
        "[node]\nconnectors = { listen = \"127.0.0.1:0\" }\n",
    )
    .await
    .unwrap();
    let door = node.connectors.expect("the door is open");
    let calls = || -> Vec<Value> {
        std::fs::read_to_string(scratch.path().join("connector-calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    };
    let wait = std::time::Duration::from_secs(20);
    for (at, (tool, arguments)) in [
        ("rope_pull", json!({ "idempotency_key": "k1" })),
        ("rope_pull", json!({})),
        ("rope_watch", json!({})),
    ]
    .into_iter()
    .enumerate()
    {
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                           "params": { "name": tool, "arguments": arguments } })
        .to_string();
        let mut chat = tokio::net::TcpStream::connect(door).await.unwrap();
        let request = format!(
            "POST /mcp/chat HTTP/1.1\r\nHost: {door}\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        chat.write_all(request.as_bytes()).await.unwrap();
        let begun = tokio::time::timeout(wait, BEGUN.acquire()).await;
        begun.expect("the call begins").unwrap().forget();
        drop(chat);
        // Long enough for the node to see that the chat has gone.
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert_eq!(calls().len(), at, "nothing is recorded before the end");
        END.add_permits(1);
        let recorded = async {
            while calls().len() <= at {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        };
        let recorded = tokio::time::timeout(wait, recorded).await;
        recorded.unwrap_or_else(|_| panic!("{tool} {arguments} is not recorded"));
        let last = calls().pop().unwrap();
        assert_eq!(
            (last["tool"].as_str(), last["outcome"].as_str()),
            (Some(tool), Some("done")),
            "{last}"
        );
    }
    // Asked again with its key, the change is not made again, and the
    // chat's second call is a line of its own.
    let again = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "rope_pull", "arguments": { "idempotency_key": "k1" } } });
    let (_, body) = post_at(door, "/mcp/chat", again).await;
    assert!(body.contains("pulled"), "{body}");
    assert_eq!(calls().len(), 4);
    node.stop().await.unwrap();
}

/// One JSON-RPC message posted to `path` at `address`.
async fn post_at(address: std::net::SocketAddr, path: &str, message: Value) -> (u16, String) {
    post_as(address, path, None, message).await
}

/// One JSON-RPC message posted to `path` at `address` by a client whose
/// User-Agent is `agent`.
async fn post_as(
    address: std::net::SocketAddr,
    path: &str,
    agent: Option<&str>,
    message: Value,
) -> (u16, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let body = message.to_string();
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    let agent = agent.map_or_else(String::new, |a| format!("User-Agent: {a}\r\n"));
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\n\
         {agent}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    (
        head.split(' ').nth(1).unwrap().parse().unwrap(),
        body.to_owned(),
    )
}

/// Text a command puts into a session names the agent session a call's
/// `_meta` names, through `/mcp` or a tool set. A call through the
/// connectors' door is the set's to mark ([`ToolSet::mark`]), and gets that
/// one line even when its `_meta` names a session; the app's call, or one
/// that names nobody, has no sender (`from`).
#[tokio::test(flavor = "multi_thread")]
async fn a_call_names_the_agent_session_it_came_from_and_a_connector_marks_its_own() {
    use ahjo_node_kit::from::{META, stamped};

    /// Send a note.
    #[derive(serde::Deserialize, schemars::JsonSchema)]
    struct Note {
        text: String,
    }
    struct Notes;
    impl Area for Notes {
        fn commands(&self) -> Vec<Command> {
            vec![Command::named(
                "note_send",
                Effect::Writes,
                |note: Note| async move { Ok(stamped(note.text, Some("b-1"))) },
            )]
        }
    }
    fn notes(_: &Setup) -> anyhow::Result<Built> {
        Built::now(Notes)
    }
    fn mark_chat(_: &ahjo_node_kit::mcp::Arrival, args: &mut Value) {
        let text = args["text"].as_str().unwrap_or_default().to_owned();
        args["text"] = json!(format!("[from Chat · Ahjo connector chat]\n\n{text}"));
    }
    const CHAT: ToolSet = ToolSet {
        name: "chat",
        tools: &["note_send"],
        instructions: |_| "Chat.".into(),
        vocabulary: &[],
        forward: &[],
        changes: None,
        mark: Some(mark_chat),
        unlisted: &[],
        renamed: &[],
        clients: &[],
    };
    let node = start_with(
        &[listed("notes", &[], &["note_send"], &notes)],
        &[CHAT],
        "[node]\nconnectors = { listen = \"127.0.0.1:0\" }\n",
    )
    .await
    .unwrap();
    let call = |meta: Value| {
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "note_send", "arguments": { "text": "hi" }, "_meta": meta } })
    };
    let lead = json!({ META: { "name": "lead", "id": "$1", "harness": "claude-code" } });
    let text = |body: String| -> Value {
        let answer: Value = serde_json::from_str(&body).unwrap();
        serde_json::from_str(answer["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
    };
    let agent = "[from lead ($1) · claude-code · b-1]\nhi";
    let (_, body) = rpc(&node, "/mcp", call(lead.clone())).await;
    assert_eq!(text(body), agent, "an agent's session");
    let (_, body) = rpc(&node, "/mcp", call(json!({}))).await;
    assert_eq!(text(body), "hi", "no one named");
    let (_, body) = rpc(&node, "/mcp/chat", call(json!({}))).await;
    assert_eq!(
        text(body),
        "hi",
        "a tool set on the node's own door names no one"
    );
    let (_, body) = rpc(&node, "/mcp/chat", call(lead.clone())).await;
    assert_eq!(text(body), agent, "an agent using a tool set");
    let door = node.connectors.expect("the door is open");
    let (_, body) = post_at(door, "/mcp/chat", call(lead)).await;
    assert_eq!(
        text(body),
        "[from Chat · Ahjo connector chat]\n\nhi",
        "through the door only the set's mark"
    );
    let (status, body) = post(&node, "/api/call/note_send", json!({ "text": "hi" }), "").await;
    assert_eq!((status, body.as_str()), (200, "\"hi\""), "the app");
    node.stop().await.unwrap();
}

/// A set's instructions read the node's `[node]` section, its `brief` as
/// the file means it: a relative path in the config's folder (ahjo-lo6p.2).
#[tokio::test(flavor = "multi_thread")]
async fn a_sets_instructions_read_the_nodes_brief() {
    const TOLD: ToolSet = ToolSet {
        name: "told",
        tools: &[],
        instructions: |node| match &node.brief {
            Some(file) => format!("Read {}.", file.display()),
            None => "No brief.".into(),
        },
        vocabulary: &[],
        forward: &[],
        changes: None,
        mark: None,
        unlisted: &[],
        renamed: &[],
        clients: &[],
    };
    let initialize = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} });
    let told = |body: String| -> String {
        let said: Value = serde_json::from_str(&body).unwrap();
        said["result"]["instructions"].as_str().unwrap().to_owned()
    };
    let node = start_with(&[], &[TOLD], "[node]\nbrief = \"skills/brief.md\"\n")
        .await
        .unwrap();
    let (_, body) = rpc(&node, "/mcp/told", initialize.clone()).await;
    let said = told(body);
    let file = std::path::PathBuf::from(said.strip_prefix("Read ").unwrap().trim_end_matches('.'));
    assert!(
        file.is_absolute() && file.ends_with("skills/brief.md"),
        "{said}"
    );
    let bare = start_with(&[], &[TOLD], "").await.unwrap();
    let (_, body) = rpc(&bare, "/mcp/told", initialize).await;
    assert_eq!(told(body), "No brief.");
}

#[tokio::test]
async fn configured_set_forwards_with_its_credential_only_at_the_connector_door() {
    use axum::{Json, Router, http::HeaderMap, routing::post};
    let scratch = tempfile::tempdir().unwrap();
    let token = "fixture-token-that-is-at-least-thirty-two-characters";
    let token_file = scratch.path().join("token");
    std::fs::write(&token_file, token).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&token_file, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    std::fs::write(
        scratch.path().join("instructions.md"),
        "Private instructions.",
    )
    .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let upstream = tokio::spawn(async move {
        let routes = Router::new().route("/mcp", post(move |headers: HeaderMap, Json(body): Json<Value>| async move {
            assert_eq!(headers["authorization"], format!("Bearer {token}"));
            let result = if body["method"] == "tools/list" {
                json!({"tools": [{"name": "private_search", "inputSchema": {"type": "object"}}]})
            } else {
                assert_eq!(body["params"]["name"], "private_search");
                json!({"content": [{"type": "text", "text": "found"}]})
            };
            Json(json!({"jsonrpc": "2.0", "id": 1, "result": result}))
        }));
        axum::serve(listener, routes).await.unwrap();
    });
    let config = format!(
        r#"
[node]
connectors = {{ listen = "127.0.0.1:0" }}

[[node.connector_sets]]
name = "private-set"
instructions = "instructions.md"
forward = "http://{address}/mcp"
forward_token_file = "token"
"#
    );
    let node = start_in(
        scratch.path().to_path_buf(),
        &[CLOCK_LISTED],
        &[DOOR],
        &config,
    )
    .await
    .unwrap();
    let address = node.connectors.unwrap();
    let message =
        |method, params| json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    let path = "/mcp/private-set";
    let init = message("initialize", json!({}));
    assert_eq!(rpc(&node, path, init.clone()).await.0, 404);
    let (_, body) = post_at(address, path, init).await;
    assert!(body.contains("Private instructions."), "{body}");
    let (_, body) = post_at(address, path, message("tools/list", json!({}))).await;
    let listed: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(listed["result"]["tools"].as_array().unwrap().len(), 1);
    assert_eq!(listed["result"]["tools"][0]["name"], "private_search");
    let (_, body) = post_at(
        address,
        path,
        message("tools/call", json!({"name": "private_search"})),
    )
    .await;
    assert!(body.contains("found"), "{body}");
    assert!(
        !std::fs::read_to_string(scratch.path().join("connector-calls.jsonl"))
            .unwrap_or_default()
            .contains("private_search")
    );
    upstream.abort();
}
