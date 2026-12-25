//! Host commands and subscriptions through a testkit node.
use std::time::Duration;

use ahjo_host_contract::{
    self as contract, ReadingFrame, State,
    commands::{ProcessesListed, ServicesListed},
};
use ahjo_node_kit::{Listing, NodeClient, cli};
use ahjo_testkit::node::Node;
use axum::http::{Method, StatusCode};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

/// A node with no host setup: the machine's own setup folder is not read.
async fn start() -> Node {
    Node::start(&[ahjo_host::LISTING], "[host]\nsetup = \"\"\n")
        .await
        .unwrap()
}

#[cfg(target_os = "linux")]
/// A fake `systemctl` and `journalctl`: each answers from the files beside
/// it, by manager, and notes how it was called. No real systemd is touched.
const SYSTEMCTL: &str = r#"#!/bin/sh
here=$(dirname "$0")
scope=system
if [ "$1" = --user ]; then scope=user; shift; fi
echo "$scope $*" >>"$here/systemctl.calls"
case "$1" in
list-unit-files) cat "$here/$scope.files" ;;
list-units) if [ -f "$here/$scope.loaded" ]; then cat "$here/$scope.loaded"; else echo '[]'; fi ;;
show)
  # Only the properties asked for, as systemctl gives them.
  props=
  for a; do case "$a" in --property=*) props="${a#--property=}" ;; esac; done
  if [ -z "$props" ]; then cat "$here/$scope.show"
  else awk -v p=",$props," 'BEGIN { RS = ""; FS = "\n" }
    { for (i = 1; i <= NF; i++) { k = $i; sub(/=.*/, "", k); if (index(p, "," k ",")) print $i }
      print "" }' "$here/$scope.show"
  fi ;;
start|stop|restart)
  if [ "$2" = broken.service ]; then echo "Job for broken.service failed." >&2; exit 1; fi ;;
*) exit 1 ;;
esac
"#;

#[cfg(target_os = "linux")]
const JOURNALCTL: &str = r#"#!/bin/sh
here=$(dirname "$0")
echo "$*" >>"$here/journalctl.calls"
echo '{"__REALTIME_TIMESTAMP":"1700000000000000","MESSAGE":"listening","PRIORITY":"6"}'
# A public unit's line naming the private workspace's session and a path
# in it, a space in the path.
root="$(dirname "$here")/broken"
echo "{\"__REALTIME_TIMESTAMP\":\"1700000001000000\",\"MESSAGE\":\"session broken-grok: working on $root/My Notes/x.md\",\"PRIORITY\":\"6\"}"
"#;

#[cfg(target_os = "linux")]
/// The name of the user the tests run as.
fn me() -> String {
    let out = std::process::Command::new("id")
        .arg("-un")
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

#[cfg(target_os = "linux")]
/// Fakes on the PATH, a setup folder with a boot record and a Windows
/// task, a cgroup tree, a private workspaces' list and the config naming
/// them: the user's web service (running), its broken one, a keeper in
/// whose cgroup this test (and so its node) runs, a sessions service whose
/// cgroup is empty until a test puts a tmux server in it
/// ([`SESSIONS_PROCS`]), a nightly backup timer, and the system's ssh.
/// Returns the config and the fakes' folder.
fn fake_machine(dir: &std::path::Path) -> (String, std::path::PathBuf) {
    use ahjo_testkit::tmux::{stubbed_path, write_script};
    let fakes = dir.join("fakes");
    let setup = dir.join("host-setup");
    std::fs::create_dir_all(&fakes).unwrap();
    std::fs::create_dir_all(setup.join(".git")).unwrap();
    std::fs::create_dir_all(setup.join("windows")).unwrap();
    write_script(&fakes.join("systemctl"), SYSTEMCTL);
    write_script(&fakes.join("journalctl"), JOURNALCTL);
    let files = |names: &[&str]| {
        json!(
            names
                .iter()
                .map(|n| json!({"unit_file": n, "state": "enabled", "preset": null}))
                .collect::<Vec<_>>()
        )
        .to_string()
    };
    let write = |name: &str, text: String| std::fs::write(fakes.join(name), text).unwrap();
    write(
        "user.files",
        files(&[
            "web.service",
            "broken.service",
            "backup.timer",
            "backup.service",
            "keeper.service",
            "sessions.service",
        ]),
    );
    write("system.files", files(&["ssh.service"]));
    let unit = |id: &str, active: &str, more: &str| {
        format!(
            "Id={id}\nDescription={id} does its work\nLoadState=loaded\nActiveState={active}\n\
             SubState={}\nResult=success\nMemoryCurrent=[not set]\nUnitFileState=enabled\n\
             FragmentPath=/etc/systemd/user/{id}\nTransient=no\n{more}\n",
            if active == "active" {
                "running"
            } else {
                "dead"
            }
        )
    };
    write(
        "user.show",
        [
            unit("web.service", "active", "").replace("[not set]", "4096"),
            unit("broken.service", "failed", ""),
            unit("backup.timer", "active", "Triggers=backup.service\n"),
            unit("backup.service", "inactive", ""),
            unit(
                "keeper.service",
                "active",
                "ControlGroup=/user.slice/keeper.service\n",
            ),
            unit(
                "sessions.service",
                "active",
                "ControlGroup=/user.slice/sessions.service\n",
            ),
        ]
        .join(""),
    );
    write(
        "system.show",
        unit("ssh.service", "active", "").replace("/etc/systemd/user", "/usr/lib/systemd/system"),
    );
    std::fs::write(
        setup.join("boot.toml"),
        format!(
            "[{}]\n\"web.service\" = {{ source = \"units/web.service\", boot = true }}\n\
             \n[system]\n\"ssh.service\" = {{ boot = true }}\n\
             \n[files]\n\"wsl.conf\" = {{ source = \"wsl/wsl.conf\" }}\n",
            me()
        ),
    )
    .unwrap();
    std::fs::write(
        setup.join("windows/autostart.xml"),
        "<Task><RegistrationInfo><URI>\\Autostart</URI></RegistrationInfo>\
         <Triggers><BootTrigger/></Triggers>\
         <Actions><Exec><Command>wsl.exe</Command></Exec></Actions></Task>",
    )
    .unwrap();
    // The cgroup tree: this test's process runs the keeper.
    let cgroups = dir.join("cgroup/user.slice");
    for (unit, procs) in [
        ("keeper.service", std::process::id().to_string()),
        ("sessions.service", String::new()),
    ] {
        std::fs::create_dir_all(cgroups.join(unit)).unwrap();
        std::fs::write(cgroups.join(unit).join("cgroup.procs"), procs).unwrap();
    }
    // SAFETY: nextest runs each test in a process of its own.
    unsafe {
        std::env::set_var("PATH", stubbed_path(&fakes));
        std::env::set_var("AHJO_HOST_CGROUPS", dir.join("cgroup"));
    }
    // A private workspace named like the broken service: its log is not
    // read.
    let private = dir.join("private-workspaces.json");
    let root = dir.join("broken").display().to_string();
    std::fs::write(&private, json!({"roots": [{"path": root}]}).to_string()).unwrap();
    let config = format!(
        "[host]\nsetup = {:?}\nprivate_workspaces = {:?}\n",
        setup.display().to_string(),
        private.display().to_string()
    );
    (config, fakes)
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn processes_and_services_read_one_machine_with_coded_errors() {
    let dir = ahjo_testkit::fresh_dir("host-processes");
    let (config, fakes) = fake_machine(&dir);
    let node = Node::start(&[ahjo_host::LISTING], &config).await.unwrap();
    let client = NodeClient::new(Some(&node.url())).unwrap();
    let post = async |command: &str, input: Value| {
        client
            .request(
                Method::POST,
                &format!("/api/call/{command}"),
                Some(input),
                None,
            )
            .await
    };
    let code = |e: anyhow::Error| {
        let e = e.downcast_ref::<ahjo_node_kit::NodeError>().unwrap();
        (e.code.clone(), e.status)
    };

    let (body, _) = post("process_list", json!({})).await.unwrap();
    let listed: ProcessesListed = serde_json::from_value(body.clone()).unwrap();
    assert_eq!(listed.errors, Vec::<String>::new());
    let mut ids: Vec<&str> = listed.processes.iter().map(|p| p.id.as_str()).collect();
    ids.sort();
    assert_eq!(
        ids,
        [
            "system/ssh.service",
            "user/backup.timer",
            "user/broken.service",
            "user/keeper.service",
            "user/sessions.service",
            "user/web.service",
            "windows/Autostart"
        ],
        "the timer's service is in its row"
    );
    let one = |id: &str| listed.processes.iter().find(|p| p.id == id).unwrap();
    let web = one("user/web.service");
    assert_eq!(
        (web.state, web.memory, web.owner.as_deref()),
        (
            contract::ProcessState::Running,
            Some(4096),
            Some("host-setup")
        ),
        "owned by the project whose folder holds its source"
    );
    assert_eq!(
        one("user/broken.service").state,
        contract::ProcessState::Failed
    );
    let backup = one("user/backup.timer");
    assert_eq!(backup.state, contract::ProcessState::Waiting);
    assert_eq!(backup.starts.as_deref(), Some("backup.service"));
    assert!(!one("system/ssh.service").controllable);
    let task = one("windows/Autostart");
    assert_eq!(task.state, contract::ProcessState::Recorded);
    assert_eq!(task.triggers, ["at boot"]);
    let args = ["list", "--node", &node.url(), "--json"].map(String::from);
    let mut out = Vec::new();
    assert_eq!(cli::run("process", &args, &mut out).await.unwrap(), 0);
    assert_eq!(body, serde_json::from_slice::<Value>(&out).unwrap());

    // Run now: a timer's start starts its service, never the timer.
    let (ran, _) = post("process_start", json!({"id": "user/backup.timer"}))
        .await
        .unwrap();
    assert_eq!(ran["outcome"], "done");
    let calls = std::fs::read_to_string(fakes.join("systemctl.calls")).unwrap();
    assert!(calls.contains("user start backup.service"), "{calls}");
    assert!(!calls.contains("start backup.timer"), "{calls}");
    // The system's and Windows' are not controlled from here.
    for id in ["system/ssh.service", "windows/Autostart"] {
        let refused = post("process_stop", json!({"id": id})).await.unwrap_err();
        assert_eq!(code(refused).0, contract::NOT_CONTROLLABLE, "{id}");
    }
    let failed = post("process_restart", json!({"id": "user/broken.service"}))
        .await
        .unwrap_err();
    assert_eq!(
        code(failed),
        (contract::SERVICE_FAILED.to_owned(), StatusCode::BAD_GATEWAY)
    );
    for id in ["user/absent.service", "nothing"] {
        let missing = post("process_show", json!({"id": id})).await.unwrap_err();
        let (code, _) = code(missing);
        assert!(
            code == contract::NOT_FOUND || code == contract::BAD_REQUEST,
            "{id}: {code}"
        );
    }

    // `ahjo service` keeps its verbs and shapes, over the same processes.
    let (body, _) = post("service_list", json!({})).await.unwrap();
    let services: ServicesListed = serde_json::from_value(body).unwrap();
    let mut ids: Vec<&str> = services.services.iter().map(|s| s.id.as_str()).collect();
    ids.sort();
    assert_eq!(
        ids,
        [
            "system/ssh.service",
            "user/broken.service",
            "user/keeper.service",
            "user/sessions.service",
            "user/web.service"
        ],
        "services only"
    );
    let answer = node
        .call("service_show", json!({"id": "user/web.service"}))
        .await
        .unwrap();
    assert_eq!(answer["node"], node.id());
    assert_eq!(answer["service"]["state"], "running");
    assert_eq!(answer["service"]["components"][0]["unit"], "web.service");
    let (acted, _) = post("service_restart", json!({"id": "user/web.service"}))
        .await
        .unwrap();
    assert_eq!(acted["service"]["id"], "user/web.service");
    assert_eq!(
        node.call("service_start", json!({"id": "user/broken.service"}))
            .await
            .unwrap_err()
            .code,
        contract::SERVICE_FAILED
    );
    assert_eq!(
        node.call("service_stop", json!({"id": "system/ssh.service"}))
            .await
            .unwrap_err()
            .code,
        contract::NOT_CONTROLLABLE
    );
    assert_eq!(
        node.call("service_show", json!({"id": 42}))
            .await
            .unwrap_err()
            .code,
        "invalid_argument"
    );
    assert_eq!(
        node.call("service_list", json!({"node": "another-node"}))
            .await
            .unwrap_err()
            .code,
        "unknown_node"
    );
    let log = node
        .call(
            "service_read",
            json!({"id": "user/web.service", "lines": 5}),
        )
        .await
        .unwrap();
    assert_eq!(log["lines"][0]["text"], "listening", "{log}");
    // A public unit's log names no private workspace, by name or path.
    assert_eq!(
        log["lines"][1]["text"], "session [private] working on [private]",
        "{log}"
    );
    assert!(!log.to_string().contains("broken"), "{log}");
    let journal = std::fs::read_to_string(fakes.join("journalctl.calls")).unwrap();
    assert!(
        journal.contains("-n 5") && journal.contains("-u web.service"),
        "{journal}"
    );
    let refused = node
        .call("service_read", json!({"id": "user/broken.service"}))
        .await
        .unwrap_err();
    assert_eq!(refused.code, contract::PRIVATE, "{}", refused.message);
    let journal = std::fs::read_to_string(fakes.join("journalctl.calls")).unwrap();
    assert!(!journal.contains("broken"), "{journal}");
    let args = ["show", "user/web.service", "--node", &node.url(), "--json"].map(String::from);
    let mut output = Vec::new();
    assert_eq!(cli::run("service", &args, &mut output).await.unwrap(), 0);
    let cli_answer: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(cli_answer["service"]["id"], "user/web.service");

    let list = json!({"jsonrpc":"2.0", "id":1, "method":"tools/list", "params":{"_meta":{"ahjo/outputs":true}}});
    let (body, _) = client
        .request(Method::POST, "/mcp", Some(list), None)
        .await
        .unwrap();
    let tools = body["result"]["tools"].as_array().unwrap();
    let names: Vec<_> = tools
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .filter(|name| !ahjo_node_kit::own::COMMANDS.contains(name))
        .collect();
    assert_eq!(
        names,
        [
            "host_show",
            "process_list",
            "process_show",
            "process_start",
            "process_stop",
            "process_restart",
            "service_list",
            "service_show",
            "service_start",
            "service_stop",
            "service_restart",
            "service_read",
            "timer_list",
            "load_show",
            "software_show",
            "event_list",
            "heavy_show",
            "heavy_list",
        ]
    );
    // `node` is taken by every tool but listed by none: an MCP client names
    // the node in the URL (`?node=`), the command line with --node.
    for tool in tools {
        assert!(tool["inputSchema"]["properties"].get("node").is_none());
        if names.contains(&tool["name"].as_str().unwrap()) {
            assert_eq!(tool["inputSchema"]["additionalProperties"], false, "{tool}");
            assert_eq!(tool["outputSchema"]["type"], "object", "{tool}");
        }
    }

    let host = node.call("host_show", json!({})).await.unwrap();
    assert_eq!(host["node"], node.id());
    assert!(host["facts"]["threads"].as_u64().is_some_and(|n| n > 0));
    // Processes and events only when asked for in full.
    assert!(host.get("events").is_none(), "{host}");
    assert!(host["latest"].get("heavy").is_none(), "{host}");
    let full = node.call("host_show", json!({"full": true})).await.unwrap();
    assert!(full["events"].is_array(), "{full}");
    #[cfg(target_os = "linux")]
    {
        assert!(host["latest"]["memory"].is_object());
        assert!(!full["latest"]["heavy"].as_array().unwrap().is_empty());
        assert!(!host["latest"]["disks"].as_array().unwrap().is_empty());
    }
    let host_args = ["show", "--node", &node.url(), "--json"].map(String::from);
    let mut host_output = Vec::new();
    assert_eq!(
        cli::run("host", &host_args, &mut host_output)
            .await
            .unwrap(),
        0
    );
    let cli_host: Value = serde_json::from_slice(&host_output).unwrap();
    assert!(cli_host["latest"].get("gpu_reason").is_some());
    node.stop().await;
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn services_of_one_manager_come_with_what_the_other_failed_to_say() {
    let dir = ahjo_testkit::fresh_dir("host-half-read");
    let (config, fakes) = fake_machine(&dir);
    std::fs::remove_file(fakes.join("user.files")).unwrap();
    let node = Node::start(&[ahjo_host::LISTING], &config).await.unwrap();
    let body = node.call("service_list", json!({})).await.unwrap();
    let listed: ServicesListed = serde_json::from_value(body).unwrap();
    let ids: Vec<&str> = listed.services.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["system/ssh.service"]);
    let [error] = &listed.errors[..] else {
        panic!("{:?}", listed.errors);
    };
    assert!(error.contains("user's units could not be read"), "{error}");
    node.stop().await;
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_setup_the_processes_are_systemds_word() {
    // No systemctl at all here: each manager's failure is said, not thrown.
    // Only Linux has systemd, so elsewhere nothing failed.
    let dir = ahjo_testkit::fresh_dir("host-no-systemd");
    // SAFETY: nextest runs each test in a process of its own.
    unsafe { std::env::set_var("PATH", &dir) };
    let node = start().await;
    let listed = node.call("process_list", json!({})).await.unwrap();
    assert_eq!(listed["processes"], json!([]));
    let errors = listed["errors"].as_array().unwrap();
    let services = node.call("service_list", json!({})).await;
    if cfg!(target_os = "linux") {
        assert_eq!(errors.len(), 2, "{listed}");
        assert_eq!(services.unwrap_err().code, contract::UNAVAILABLE);
    } else {
        assert!(errors.is_empty(), "{listed}");
        assert_eq!(services.unwrap()["services"], json!([]));
    }
    node.stop().await;
    std::fs::remove_dir_all(dir).unwrap();
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn read(socket: &mut Socket) -> tokio_tungstenite::tungstenite::Bytes {
    tokio::time::timeout(Duration::from_secs(12), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap()
        .into_data()
}

/// The area reading the host every second while someone looks.
const QUICK: Listing = Listing {
    build: &|setup| {
        let every = Duration::from_secs(1);
        let idle = ahjo_host::HostTimings::default().idle;
        ahjo_host::build_timed(setup, ahjo_host::HostTimings { every, idle })
    },
    ..ahjo_host::LISTING
};

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn socket_subscription_starts_with_state_streams_readings_and_stops() {
    let dir = ahjo_testkit::fresh_dir("host-socket");
    let (config, _) = fake_machine(&dir);
    let node = Node::start(&[QUICK], &config).await.unwrap();
    let (mut socket, _) = tokio_tungstenite::connect_async(node.ws()).await.unwrap();
    let hello = socket.next().await.unwrap().unwrap();
    assert!(matches!(hello, Message::Binary(_)));
    socket
        .send(Message::Binary(contract::encode_on(true).into()))
        .await
        .unwrap();
    let state = read(&mut socket).await;
    assert_eq!(state[0], contract::HOST_STATE);
    let state: State = serde_json::from_slice(&state[1..]).unwrap();
    assert!(state.facts.threads > 0);
    // Someone looking gets a reading with what is heavy at once, not at
    // the next idle tick (one the node was taking as they came may be
    // first, without it).
    let mut looked = None;
    for _ in 0..2 {
        let frame = tokio::time::timeout(Duration::from_secs(3), socket.next())
            .await
            .expect("a reading as soon as the channel opens")
            .unwrap()
            .unwrap()
            .into_data();
        assert_eq!(frame[0], contract::HOST_READING);
        let reading: ReadingFrame = serde_json::from_slice(&frame[1..]).unwrap();
        assert_eq!(reading.reading.at, reading.point.at);
        if reading
            .reading
            .heavy
            .as_ref()
            .is_some_and(|heavy| !heavy.is_empty())
            || cfg!(not(target_os = "linux"))
        {
            looked = Some(reading);
            break;
        }
    }
    let looked = looked.expect("what is heavy, read while someone looks");
    #[cfg(target_os = "linux")]
    assert!(looked.reading.memory.is_some());

    // A refused start logs an event; the fake systemctl refuses it.
    assert_eq!(
        node.call("service_start", json!({"id":"user/broken.service"}))
            .await
            .unwrap_err()
            .code,
        contract::SERVICE_FAILED
    );
    // Readings keep streaming beside events, each on its own clock, so a
    // reading (or another event, such as the kernel killing a process) may
    // come first: wait for the service's event.
    let event = tokio::time::timeout(Duration::from_secs(12), async {
        loop {
            let frame = read(&mut socket).await;
            match frame[0] {
                contract::HOST_READING => continue,
                contract::HOST_EVENT => {
                    let event: contract::EventFrame = serde_json::from_slice(&frame[1..]).unwrap();
                    if event.event.kind == "service" {
                        return event;
                    }
                }
                kind => panic!("a frame of kind {kind} while waiting for the event"),
            }
        }
    })
    .await
    .expect("the service's event");
    assert!(event.event.failure);
    socket
        .send(Message::Binary(contract::encode_on(false).into()))
        .await
        .unwrap();
    // A frame already on its way when the node takes the stop may still
    // come. Then two sampling ticks pass with nothing sent; a node that goes
    // on sends one every second, so it is never quiet that long.
    tokio::time::timeout(Duration::from_secs(12), async {
        while let Ok(frame) = tokio::time::timeout(Duration::from_millis(2500), socket.next()).await
        {
            frame.expect("the socket stays open").unwrap();
        }
    })
    .await
    .expect("quiet once the subscription is off");
    socket
        .send(Message::Binary(contract::encode_on(true).into()))
        .await
        .unwrap();
    assert_eq!(read(&mut socket).await[0], contract::HOST_STATE);
    drop(socket);
    node.stop().await;
}

/// Where [`fake_machine`]'s sessions service lists its processes.
#[cfg(target_os = "linux")]
const SESSIONS_PROCS: &str = "cgroup/user.slice/sessions.service/cgroup.procs";

/// A fake tmux server, killed when dropped. A script, not a copy of
/// `sleep`: uutils' coreutils is one program that answers to its name,
/// and a copy named tmux exits at once. It waits on its open stdin, so no
/// child of it outlives it.
#[cfg(target_os = "linux")]
struct FakeTmux(std::process::Child);

#[cfg(target_os = "linux")]
impl FakeTmux {
    fn start(dir: &std::path::Path) -> FakeTmux {
        let bin = dir.join("tmux");
        std::fs::write(&bin, "#!/bin/sh\nread _\n").unwrap();
        std::fs::set_permissions(&bin, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        let server = std::process::Command::new(&bin)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        FakeTmux(server)
    }
}

#[cfg(target_os = "linux")]
impl Drop for FakeTmux {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A unit that holds terminal sessions, and one that runs the node, is
/// never stopped or restarted by any command: each refusal comes before
/// systemd is asked. The cgroup tree is the test's own, so this holds
/// whatever the machine's cgroups are.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_unit_holding_sessions_or_the_node_never_reaches_systemctl_stop() {
    let dir = ahjo_testkit::fresh_dir("host-keeper");
    let (config, fakes) = fake_machine(&dir);
    let tmux = FakeTmux::start(&dir);
    std::fs::write(dir.join(SESSIONS_PROCS), tmux.0.id().to_string()).unwrap();
    let node = Node::start(&[ahjo_host::LISTING], &config).await.unwrap();
    for (id, sessions, runs_node) in [
        ("user/sessions.service", true, false),
        ("user/keeper.service", false, true),
    ] {
        let shown = node.call("process_show", json!({"id": id})).await.unwrap();
        let p = &shown["process"];
        assert_eq!(
            (&p["holds_sessions"], &p["holds_node"], &p["controllable"]),
            (&json!(sessions), &json!(runs_node), &json!(true)),
            "{shown}"
        );
        for command in [
            "process_stop",
            "process_restart",
            "service_stop",
            "service_restart",
        ] {
            let refused = node.call(command, json!({"id": id})).await.unwrap_err();
            assert_eq!(
                refused.code,
                contract::NOT_CONTROLLABLE,
                "{id} {command}: {}",
                refused.message
            );
        }
    }
    let calls = std::fs::read_to_string(fakes.join("systemctl.calls")).unwrap();
    assert!(
        !calls.contains("stop") && !calls.contains("restart"),
        "{calls}"
    );
    // Each still starts.
    for id in ["user/sessions.service", "user/keeper.service"] {
        node.call("process_start", json!({"id": id})).await.unwrap();
    }
    node.stop().await;
}

/// A private workspace's unit says no path in its description, and a
/// transient one, whose description is the command `systemd-run` was
/// given, says none; others say theirs. Without the private list every
/// unit asked of is taken as private.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_private_workspaces_description_names_no_path_and_a_transient_ones_nothing() {
    let dir = ahjo_testkit::fresh_dir("host-private-description");
    let (config, fakes) = fake_machine(&dir);
    let root = dir.join("broken").display().to_string();
    let block = |id: &str, more: &str| {
        format!(
            "Id={id}\nLoadState=loaded\nActiveState=inactive\nSubState=dead\nResult=success\n\
             MemoryCurrent=[not set]\n{more}\n\n"
        )
    };
    let transient = |id: &str, more: &str| {
        block(
            id,
            &format!(
                "UnitFileState=transient\nTransient=yes\n\
                 FragmentPath=/run/user/1000/systemd/transient/{id}\n{more}"
            ),
        )
    };
    let shown = std::fs::read_to_string(fakes.join("user.show")).unwrap()
        + &transient(
            "run-r5.timer",
            &format!("Description={root}/bin/sweep --all\nTriggers=run-r5.service"),
        )
        + &transient(
            "run-r5.service",
            &format!(
                "Description={root}/bin/sweep --all\nWorkingDirectory={root}\n\
                 ExecStart={{ path={root}/bin/sweep ; argv[]={root}/bin/sweep --all ; }}"
            ),
        )
        + &transient(
            "run-r6.timer",
            "Description=/usr/bin/true --x\nTriggers=run-r6.service",
        )
        + &transient("run-r6.service", "Description=/usr/bin/true --x")
        + &block(
            "quiet.service",
            &format!(
                "Description=Tidy {root}/old and /srv/tmp\nUnitFileState=enabled\n\
                 Transient=no\nFragmentPath=/etc/systemd/user/quiet.service\n\
                 WorkingDirectory={root}"
            ),
        )
        + &block(
            "broken-drop.path",
            "Description=Watch the drop\nUnitFileState=enabled\nTransient=no\n\
             FragmentPath=/etc/systemd/user/broken-drop.path\nActiveState=active\n\
             Triggers=drop.service\nPaths=/srv/drop (PathChanged)",
        )
        + &block(
            "drop.service",
            "Description=Sort the drop\nUnitFileState=static\nTransient=no\n\
             FragmentPath=/etc/systemd/user/drop.service",
        )
        // Private only by its environment, and a timer whose service
        // systemd cannot find.
        + &block(
            "env.service",
            &format!(
                "Description=Serve /srv/env\nUnitFileState=enabled\nTransient=no\n\
                 FragmentPath=/etc/systemd/user/env.service\nEnvironment=DATA={root}/data"
            ),
        )
        + &block(
            "ghost.timer",
            "Description=Haunt /srv/ghost\nUnitFileState=enabled\nTransient=no\n\
             FragmentPath=/etc/systemd/user/ghost.timer\nTriggers=ghost.service",
        )
        + "Id=ghost.service\nLoadState=not-found\n\n"
        + &block(
            "open.service",
            "Description=Serve /srv/www\nUnitFileState=enabled\nTransient=no\n\
             FragmentPath=/etc/systemd/user/open.service",
        );
    std::fs::write(fakes.join("user.show"), shown).unwrap();
    let files = std::fs::read_to_string(fakes.join("user.files")).unwrap();
    let files = files.replacen(
        '[',
        r#"[{"unit_file":"quiet.service","state":"enabled"},{"unit_file":"broken-drop.path","state":"enabled"},{"unit_file":"drop.service","state":"static"},{"unit_file":"env.service","state":"enabled"},{"unit_file":"ghost.timer","state":"enabled"},{"unit_file":"open.service","state":"enabled"},"#,
        1,
    );
    std::fs::write(fakes.join("user.files"), files).unwrap();
    // The private broken service is the setup's, like the web service.
    let boot = dir.join("host-setup/boot.toml");
    let record = std::fs::read_to_string(&boot).unwrap().replacen(
        "\"web.service\" = ",
        "\"broken.service\" = { source = \"units/broken.service\" }\n\"web.service\" = ",
        1,
    );
    std::fs::write(&boot, record).unwrap();
    std::fs::write(
        fakes.join("user.loaded"),
        json!([{"unit": "run-r5.timer"}, {"unit": "run-r5.service"}, {"unit": "run-r6.timer"}, {"unit": "run-r6.service"}])
            .to_string(),
    )
    .unwrap();
    let node = Node::start(&[ahjo_host::LISTING], &config).await.unwrap();
    let rows = async || {
        let listed: ProcessesListed =
            serde_json::from_value(node.call("process_list", json!({})).await.unwrap()).unwrap();
        let text = serde_json::to_string(&listed).unwrap();
        assert!(!text.contains(&root), "{text}");
        listed
            .processes
            .into_iter()
            .map(|p| (p.unit.clone(), p))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let described = async || {
        rows()
            .await
            .into_iter()
            .map(|(unit, p)| (unit, p.description))
            .collect::<std::collections::BTreeMap<_, _>>()
    };

    let said = described().await;
    assert_eq!(said["run-r5.timer"], "", "a private transient timer");
    assert_eq!(said["run-r6.timer"], "/usr/bin/true --x", "not private");
    assert_eq!(
        said["quiet.service"],
        "Tidy a private workspace's file and a private workspace's file"
    );
    assert_eq!(said["open.service"], "Serve /srv/www");
    assert_eq!(said["env.service"], "Serve a private workspace's file");
    assert_eq!(said["ghost.timer"], "Haunt a private workspace's file");
    assert_eq!(said["web.service"], "web.service does its work");
    // No project owns a private row, and it watches no path it names.
    let all = rows().await;
    assert_eq!(all["web.service"].owner.as_deref(), Some("host-setup"));
    assert_eq!(all["broken.service"].owner, None);
    assert_eq!(
        all["broken-drop.path"].triggers,
        ["PathChanged=a private workspace's file"]
    );

    std::fs::remove_file(dir.join("private-workspaces.json")).unwrap();
    let said = described().await;
    assert_eq!(said["run-r5.timer"], "");
    assert_eq!(said["run-r6.timer"], "", "no transient one can be told");
    assert_eq!(said["open.service"], "Serve a private workspace's file");
    assert_eq!(said["web.service"], "web.service does its work", "no path");
    node.stop().await;
}

/// A private workspace's session can have any name: a public unit's log
/// does not say it, and says nothing while the private ones are not known.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_public_units_log_names_no_private_session() {
    let dir = ahjo_testkit::fresh_dir("host-private-session");
    let (config, _) = fake_machine(&dir);
    let areas = [ahjo_testkit::sessions::LISTING, ahjo_host::LISTING];
    let node = Node::start(&areas, &config).await.unwrap();
    let read = async || {
        node.call("service_read", json!({"id": "user/web.service"}))
            .await
            .unwrap()
    };
    let said = async || {
        let log = read().await;
        [0, 1].map(|line| log["lines"][line]["text"].as_str().unwrap().to_owned())
    };
    let open = "session [private] working on [private]";
    assert_eq!(said().await, ["listening", open]);
    // `listening` is what the first line says.
    node.fake_sessions().set_private(Some(&["listening"]));
    assert_eq!(said().await, ["[private]", open]);
    node.fake_sessions().set_private(None);
    assert_eq!(said().await, ["[private]", "[private]"]);
    // And says why (ahjo-hl8f).
    let errors = read().await["errors"].clone();
    let why = errors[0].as_str().unwrap_or_default();
    assert!(why.contains("were not listed in time"), "{errors}");
    node.stop().await;
}

/// Without the private workspaces' list no unit can be told not to be
/// private: every log is refused, no heavy process says its folder, and
/// the node says why once.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn without_the_private_list_no_log_is_read() {
    let dir = ahjo_testkit::fresh_dir("host-no-private-list");
    let (config, fakes) = fake_machine(&dir);
    std::fs::remove_file(dir.join("private-workspaces.json")).unwrap();
    let node = Node::start(&[ahjo_host::LISTING], &config).await.unwrap();
    for _ in 0..2 {
        let refused = node
            .call("service_read", json!({"id": "user/web.service"}))
            .await
            .unwrap_err();
        assert_eq!(refused.code, contract::PRIVATE, "{}", refused.message);
        assert!(
            refused.message.contains("is missing"),
            "{}",
            refused.message
        );
    }
    assert!(
        !fakes.join("journalctl.calls").exists(),
        "no journal was read"
    );
    let full = node.call("host_show", json!({"full": true})).await.unwrap();
    // Nor does any heavy process say its folder.
    let heavy = full["latest"]["heavy"].as_array().unwrap();
    assert!(!heavy.is_empty(), "{full}");
    assert!(
        heavy
            .iter()
            .all(|h| h.get("cwd").is_none_or(Value::is_null)),
        "{full}"
    );
    let said = full["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| {
            e["text"]
                .as_str()
                .is_some_and(|t| t.contains("private workspaces are not known"))
        })
        .count();
    assert_eq!(said, 1, "{full}");
    node.stop().await;
}

/// A node on a machine that is not the user's: an empty config and a home
/// of the test's own (testkit's), so nothing of `/srv` is named. With no
/// list of private workspaces named no unit is private: the processes are
/// listed as they are and a unit's log is read, and nothing is said of an
/// unknown list.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn with_no_list_named_no_unit_is_private() {
    let dir = ahjo_testkit::fresh_dir("host-no-list-named");
    let (_, fakes) = fake_machine(&dir);
    let node = Node::start(&[ahjo_host::LISTING], "").await.unwrap();
    let listed: ProcessesListed =
        serde_json::from_value(node.call("process_list", json!({})).await.unwrap()).unwrap();
    assert_eq!(listed.errors, Vec::<String>::new());
    let mut ids: Vec<&str> = listed.processes.iter().map(|p| p.id.as_str()).collect();
    ids.sort();
    assert_eq!(
        ids,
        [
            "user/backup.timer",
            "user/broken.service",
            "user/keeper.service",
            "user/sessions.service",
            "user/web.service"
        ],
        "no setup named: the user's own units, no system one or Windows task"
    );
    let web = listed
        .processes
        .iter()
        .find(|p| p.id == "user/web.service")
        .unwrap();
    assert_eq!(web.description, "web.service does its work");
    // The broken service, private by name on the fake machine's list, is
    // not private without one: its log is read and its words are kept.
    let log = node
        .call(
            "service_read",
            json!({"id": "user/broken.service", "lines": 5}),
        )
        .await
        .unwrap();
    assert_eq!(log["lines"][0]["text"], "listening", "{log}");
    let root = dir.join("broken").display().to_string();
    assert_eq!(
        log["lines"][1]["text"],
        format!("session broken-grok: working on {root}/My Notes/x.md"),
        "{log}"
    );
    assert!(fakes.join("journalctl.calls").exists());
    let full = node.call("host_show", json!({"full": true})).await.unwrap();
    let heavy = full["latest"]["heavy"].as_array().unwrap();
    assert!(
        heavy.iter().any(|h| h["cwd"].is_string()),
        "a heavy process says its folder: {full}"
    );
    let unknown = full["events"].as_array().unwrap().iter().any(|e| {
        e["text"]
            .as_str()
            .is_some_and(|t| t.contains("private workspaces are not known"))
    });
    assert!(!unknown, "{full}");
    node.stop().await;
}

/// A list that is named but does not read hides as a missing one does:
/// no unit's log is read.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_named_list_that_does_not_read_hides_every_log() {
    let dir = ahjo_testkit::fresh_dir("host-broken-private-list");
    let (config, fakes) = fake_machine(&dir);
    std::fs::write(dir.join("private-workspaces.json"), "{\"roots\": [").unwrap();
    let node = Node::start(&[ahjo_host::LISTING], &config).await.unwrap();
    let refused = node
        .call("service_read", json!({"id": "user/web.service"}))
        .await
        .unwrap_err();
    assert_eq!(refused.code, contract::PRIVATE, "{}", refused.message);
    assert!(
        !fakes.join("journalctl.calls").exists(),
        "no journal was read"
    );
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn disabled_host_has_no_routes_or_tools() {
    let node = Node::start(&[ahjo_host::LISTING], "[host]\nenabled = false\n")
        .await
        .unwrap();
    let client = NodeClient::new(Some(&node.url())).unwrap();
    let (health, _) = client
        .request(Method::GET, "/api/health", None, None)
        .await
        .unwrap();
    assert_eq!(health["off"], json!(["host"]));
    assert!(
        client
            .request(
                Method::POST,
                "/api/call/service_list",
                Some(json!({})),
                None
            )
            .await
            .is_err()
    );
    let list = json!({"jsonrpc":"2.0", "id":1, "method":"tools/list"});
    let (body, _) = client
        .request(Method::POST, "/mcp", Some(list), None)
        .await
        .unwrap();
    let names: Vec<_> = body["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ahjo_node_kit::own::COMMANDS, "only the node's own");
    node.stop().await;
}

#[cfg(unix)]
#[test]
fn host_cli_json_reports_gpu_failure() {
    const CHILD: &str = "AHJO_GPU_REASON_CHILD";
    if std::env::var_os(CHILD).is_some() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let node = start().await;
            let args = ["show", "--node", &node.url(), "--json"].map(String::from);
            let mut output = Vec::new();
            assert_eq!(cli::run("host", &args, &mut output).await.unwrap(), 0);
            let answer: Value = serde_json::from_slice(&output).unwrap();
            let reason = answer["latest"]["gpu_reason"].as_str().unwrap();
            assert!(
                reason.contains("9") && reason.contains("NVIDIA-SMI has failed"),
                "{reason}"
            );
            node.stop().await;
        });
        return;
    }
    let dir = ahjo_testkit::fresh_dir("host-cli-gpu");
    let executable = dir.join("nvidia-smi");
    ahjo_testkit::tmux::write_script(
        &executable,
        "#!/bin/sh\necho 'NVIDIA-SMI has failed' >&2\nexit 9\n",
    );
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "host_cli_json_reports_gpu_failure",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .env("PATH", &dir)
        .status()
        .unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    assert!(status.success());
}
