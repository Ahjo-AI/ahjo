//! Top-level help uses the requested node, even when a different local node
//! is recorded in the CLI's config directory.
use ahjo_node_kit::{Area, Built, Command, Listing, Setup};
use ahjo_testkit::node::Node;
use serde_json::json;

/// A test command.
#[derive(serde::Deserialize, schemars::JsonSchema)]
struct Show {}

struct One(&'static str);
impl Area for One {
    fn commands(&self) -> Vec<Command> {
        vec![Command::named(
            self.0,
            ahjo_node_kit::Effect::Reads,
            |_: Show| async { Ok(json!({})) },
        )]
    }
}
fn alpha(_: &Setup) -> anyhow::Result<Built> {
    Built::now(One("alpha_show"))
}
fn beta(_: &Setup) -> anyhow::Result<Built> {
    Built::now(One("beta_show"))
}
const ALPHA: Listing = Listing {
    name: "alpha",
    kinds: &[],
    commands: &["alpha_show"],
    build: &alpha,
};
const BETA: Listing = Listing {
    name: "beta",
    kinds: &[],
    commands: &["beta_show"],
    build: &beta,
};

#[tokio::test(flavor = "multi_thread")]
async fn help_selects_the_requested_node_instead_of_the_local_node() {
    let local = Node::start(&[ALPHA], "").await.unwrap();
    let other = Node::start(&[BETA], "").await.unwrap();
    let xdg = ahjo_testkit::fresh_dir("ahjo-help-xdg");
    let config = xdg.join("ahjo");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("listen"), local.address().to_string()).unwrap();

    for help in ["help", "--help"] {
        for flag in [
            vec!["--node".to_owned(), other.url()],
            vec![format!("--node={}", other.url())],
        ] {
            let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_ahjo"))
                .arg(help)
                .args(flag)
                .env("XDG_CONFIG_HOME", &xdg)
                .output()
                .await
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            let stdout = String::from_utf8(out.stdout).unwrap();
            assert!(lists(&stdout, "beta"), "{stdout}");
            assert!(!lists(&stdout, "alpha"), "{stdout}");
        }
    }
    let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_ahjo"))
        .arg("help")
        .env("XDG_CONFIG_HOME", &xdg)
        .output()
        .await
        .unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(lists(&stdout, "alpha"), "{stdout}");
    assert!(!lists(&stdout, "beta"), "{stdout}");
    // Every command, with what it does, only when asked for all.
    assert!(!stdout.contains("A test command"), "{stdout}");
    let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_ahjo"))
        .args(["help", "--all"])
        .env("XDG_CONFIG_HOME", &xdg)
        .output()
        .await
        .unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(
        stdout.contains("ahjo alpha show  A test command"),
        "{stdout}"
    );
    for args in [
        vec!["help", "--node"],
        vec!["--help", "--node="],
        vec!["help", "--bogus"],
    ] {
        let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_ahjo"))
            .args(args)
            .env("XDG_CONFIG_HOME", &xdg)
            .output()
            .await
            .unwrap();
        assert!(!out.status.success());
    }
    local.stop().await;
    other.stop().await;
    std::fs::remove_dir_all(xdg).unwrap();
}

/// Whether help names `noun` on a line of its own with its verb.
fn lists(help: &str, noun: &str) -> bool {
    help.lines()
        .any(|line| line.split_whitespace().eq([noun, "show"]))
}

/// Runs `ahjo` with an empty home of its own, so it reads nothing of the
/// user's, nor the home of a node another test of this process starts.
fn ahjo(args: &[&str]) -> std::process::Output {
    let home = ahjo_testkit::fresh_dir("ahjo-help-home");
    let out = ahjo_at(&home, args);
    std::fs::remove_dir_all(home).unwrap();
    out
}

/// Runs `ahjo` with `home` as its home.
fn ahjo_at(home: &std::path::Path, args: &[&str]) -> std::process::Output {
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_ahjo"));
    for xdg in ["CONFIG", "DATA", "STATE", "CACHE"] {
        command.env_remove(format!("XDG_{xdg}_HOME"));
    }
    command.args(args).env("HOME", home).output().unwrap()
}

/// The binary's own commands answer `--help` without doing anything, and a
/// wrong command line is one usage line and exit 2, not the whole usage.
#[test]
fn own_commands_have_help_and_a_wrong_command_line_exits_2() {
    // Help names the config folder, so answers compared share one home.
    let home = ahjo_testkit::fresh_dir("ahjo-help-same-home");
    for command in [
        "serve",
        "install",
        "upgrade",
        "uninstall",
        "installed",
        "connect",
        "version",
        "mcp",
        "kinds",
        "hook",
        "help",
    ] {
        let out = ahjo_at(&home, &[command, "--help"]);
        let text = String::from_utf8_lossy(&out.stdout);
        assert_eq!(out.status.code(), Some(0), "{command}: {out:?}");
        assert!(
            text.starts_with(&format!("usage: ahjo {command}")),
            "{command}: {text}"
        );
        assert!(text.lines().count() > 1, "{command} says only its usage");
        let asked = ahjo_at(&home, &["help", command]);
        assert_eq!(asked.stdout, out.stdout, "ahjo help {command}");
    }
    std::fs::remove_dir_all(home).unwrap();
    for (args, says) in [
        (&["serve", "--bogus"][..], "usage: ahjo serve"),
        (&["version", "extra"], "usage: ahjo version"),
        (&["version", "list", "extra"], "usage: ahjo version"),
        (&["mcp", "--bogus"], "usage: ahjo mcp"),
        (
            &["mcp", "--area", "nope"],
            "no area nope; the areas are harness, terminals",
        ),
        (&["install", "--bogus", "x"], "usage: ahjo install"),
        (&["upgrade", "--root", "x"], "usage: ahjo upgrade"),
        (&["install", "lamps"], "usage: ahjo install desk|brain"),
        (
            &["install", "desk", "--home", "x", "--data", "y"],
            "usage: ahjo install desk|brain",
        ),
        (
            &["uninstall", "desk", "--data", "y"],
            "usage: ahjo uninstall desk|brain",
        ),
        (&["installed", "--bogus"], "usage: ahjo installed"),
        (&["connect", "lamps", "off"], "usage: ahjo connect"),
        (&["connect", "brain"], "usage: ahjo connect"),
        (&["connect", "swarm", "grove", "off"], "usage: ahjo connect"),
        (
            &["connect", "brain", "main", "maybe"],
            "usage: ahjo connect",
        ),
        (&["--bogus"], "ahjo --help"),
    ] {
        let out = ahjo(args);
        let error = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {error}");
        assert!(error.contains(says), "{args:?}: {error}");
        assert!(error.lines().count() <= 3, "{args:?}: {error}");
        assert!(out.stdout.is_empty(), "{args:?}");
    }
}

/// With no node there, a command says so in one line and exits 3 soon, in
/// plain words or as the one JSON error shape.
#[test]
fn a_node_that_is_not_running_is_said_in_one_line_and_exits_3() {
    // tcpmux: a port no test is ever given, and nothing serves.
    let node = "127.0.0.1:1".to_owned();
    let started = std::time::Instant::now();
    let out = ahjo(&["session", "list", "--node", &node]);
    assert!(started.elapsed() < std::time::Duration::from_secs(30));
    let error = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "{error}");
    assert_eq!(error.lines().count(), 1, "{error}");
    assert!(
        error.starts_with(&format!("ahjo: no node answers on {node} (")),
        "{error}"
    );
    assert!(error.contains("ahjo serve"), "{error}");

    let out = ahjo(&["session", "list", "--json", "--node", &node]);
    assert_eq!(out.status.code(), Some(3));
    let error: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(error["error"]["code"], "no_node", "{error}");

    let out = ahjo(&["version", "list", "--node", &node]);
    assert_eq!(out.status.code(), Some(3), "{out:?}");

    // The build is named with its version and commit, as the app names it.
    let out = ahjo(&["version", "--node", &node]);
    assert_eq!(out.status.code(), Some(3));
    let said = String::from_utf8(out.stdout).unwrap();
    let first = said.lines().next().unwrap();
    assert!(first.starts_with("ahjo is Ahjo "), "{said}");
    assert!(first.contains(ahjo_node_kit::VERSION), "{said}");

    let out = ahjo(&["version", "--json", "--node", &node]);
    assert_eq!(out.status.code(), Some(3));
    let version: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(version["version"], ahjo_node_kit::VERSION);
    assert!(version["node"].is_null(), "{version}");
}

/// A node that answers with an error is not a node that is not there: both
/// ways of asking exit 1, not 3, and with --json say why in the error shape.
#[test]
fn a_node_answering_with_an_error_exits_1_in_either_format() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let node = listener.local_addr().unwrap().to_string();
    let server = std::thread::spawn(move || {
        let body = r#"{"error":{"code":"broken","message":"it broke"}}"#;
        for stream in listener.incoming().take(2) {
            let mut stream = stream.unwrap();
            let mut request = [0_u8; 4096];
            let _ = stream.read(&mut request).unwrap();
            write!(
                stream,
                "HTTP/1.1 500 Internal Server Error\r\ncontent-type: application/json\r\n\
                 content-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    let plain = ahjo(&["version", "--node", &node]);
    assert_eq!(plain.status.code(), Some(1), "{plain:?}");
    let json = ahjo(&["version", "--json", "--node", &node]);
    assert_eq!(json.status.code(), Some(1), "{json:?}");
    let version: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(version["version"], ahjo_node_kit::VERSION);
    let error: serde_json::Value = serde_json::from_slice(&json.stderr).unwrap();
    assert!(error["error"]["code"].is_string(), "{error}");
    server.join().unwrap();
}

/// `ahjo version list` prints each version the node lists, newest first,
/// its notes under it and the one the node runs marked.
#[test]
fn version_list_prints_each_version_with_what_moved() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let node = listener.local_addr().unwrap().to_string();
    let server = std::thread::spawn(move || {
        let body = serde_json::json!({
            "build": "0.0.1+bbbbbbb",
            "current": 2,
            "versions": [
                {"number": 2, "commit": "bbbbbbb", "date": "2026-12-14",
                 "notes": "Desk: an answer offers to start a session\nHost: the meter names GPU jobs\n"},
                {"number": 1, "commit": "aaaaaaa", "date": "2026-12-13",
                 "notes": "Swarm: the first version\n"},
            ],
        })
        .to_string();
        let mut stream = listener.incoming().next().unwrap().unwrap();
        let mut request = [0_u8; 4096];
        let n = stream.read(&mut request).unwrap();
        assert!(
            String::from_utf8_lossy(&request[..n]).starts_with("GET /api/versions "),
            "{}",
            String::from_utf8_lossy(&request[..n])
        );
        write!(
            stream,
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
             content-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    });
    let out = ahjo(&["version", "list", "--node", &node]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "Ahjo 2 · 2026-12-14 (the node runs this)\n\
         \x20 Desk: an answer offers to start a session\n\
         \x20 Host: the meter names GPU jobs\n\
         Ahjo 1 · 2026-12-13\n\
         \x20 Swarm: the first version\n"
    );
}
