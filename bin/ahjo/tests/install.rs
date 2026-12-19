//! `ahjo install`, `ahjo upgrade` and `ahjo uninstall`, the whole binary, against a stand-in
//! for `systemctl --user` on PATH: it runs a unit's ExecStart as a process of
//! its own and, as `KillMode=process` does, stops only that process. The
//! node serves a tmux server of the test's own. Nothing here reaches the real
//! systemd, units, install folders or tmux. Linux only; skips without tmux
//! unless `AHJO_REQUIRE_TMUX=1`.
#![cfg(target_os = "linux")]

use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use ahjo::install::Unit;
use ahjo_testkit::fresh_dir;
use ahjo_testkit::tmux::{Server, eventually, write_script};
use serde_json::Value;

mod fake_systemd;
use fake_systemd::{FAKE_SYSTEMCTL, own_address};

const AHJO: &str = env!("CARGO_BIN_EXE_ahjo");
const UNIT: &str = "ahjo-install-test";
/// How long `install` and `upgrade` wait for a healthy node where the test
/// expects one. A healthy node ends the wait when it answers, so this costs
/// nothing when the machine is well; it is only how long a stalled runner is
/// waited out. One CI runner (run 48551320312) stalled long enough that
/// even `ahjo help` took 4 s instead of 0.3 s, and a node took over 10 s to
/// answer. A minute stays inside nextest's two-minute stop. Tests that expect
/// the health check to fail pass a short `--timeout` of their own.
const HEALTHY_WITHIN: &str = "60";

/// One machine's worth of scratch: the fake systemd, the unit folder, the
/// install root, HOME and the config. Its node is stopped when it drops.
struct Machine {
    dir: PathBuf,
    listen: SocketAddr,
}

impl Machine {
    fn new(tmux: &Server) -> Machine {
        let dir = fresh_dir("ahjo-install");
        for sub in [
            "fakebin", "systemd", "units", "home", "xdg", "builds", "releases",
        ] {
            std::fs::create_dir(dir.join(sub)).unwrap();
        }
        write_script(&dir.join("fakebin/systemctl"), FAKE_SYSTEMCTL);
        write_script(&dir.join("fakebin/curl"), FAKE_CURL);
        std::fs::write(
            dir.join("config.toml"),
            format!(
                "[node]\ndevice = \"install-test\"\n[terminals]\nsocket = {:?}\n",
                tmux.socket_path()
            ),
        )
        .unwrap();
        Machine {
            dir,
            listen: own_address(),
        }
    }

    /// A build of ahjo at `builds/<name>/ahjo`: a copy of this one.
    fn build(&self, name: &str) -> PathBuf {
        let dir = self.dir.join("builds").join(name);
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("ahjo");
        // Only the child holds the executable open for writing. Another
        // test's fork cannot inherit that handle and keep the build busy.
        let copied = Command::new("cp").arg(AHJO).arg(&path).status().unwrap();
        assert!(copied.success(), "copying {}", path.display());
        path
    }

    fn listen(&self) -> String {
        self.listen.to_string()
    }

    fn installed(&self) -> PathBuf {
        self.dir.join("root/bin/ahjo")
    }

    fn unit_file(&self) -> PathBuf {
        self.dir.join(format!("units/{UNIT}.service"))
    }

    /// Runs `ahjo <verb> --json` from `build` with the scratch flags.
    fn ahjo(&self, build: &Path, verb: &str, extra: &[&str]) -> Output {
        let mut command = self.command(build);
        command.arg(verb).arg("--json");
        command.args(["--unit", UNIT, "--unit-dir"]);
        command.arg(self.dir.join("units"));
        if verb != "uninstall" {
            command.args(["--timeout", HEALTHY_WITHIN]);
        }
        command.args(extra);
        command.output().unwrap()
    }

    /// `program` in this machine's scratch: its HOME, config folder and
    /// systemd.
    fn command(&self, program: &Path) -> Command {
        let mut command = Command::new(program);
        let path = format!(
            "{}:{}",
            self.dir.join("fakebin").display(),
            std::env::var("PATH").unwrap_or_default()
        );
        command
            .env("PATH", path)
            .env("HOME", self.dir.join("home"))
            .env("XDG_CONFIG_HOME", self.dir.join("xdg"))
            .env("XDG_DATA_HOME", self.dir.join("home/.local/share"))
            .env_remove("AHJO_DESK")
            .env_remove("AHJO_BRAIN")
            .env_remove("DESK_PROJECT")
            .env("FAKE_SYSTEMD", self.dir.join("systemd"))
            .env("FAKE_SYSTEMD_UNITS", self.dir.join("units"))
            .env("FAKE_RELEASES", self.dir.join("releases"));
        command
    }

    fn install(&self, build: &Path) -> Output {
        let root = self.dir.join("root");
        let config = self.dir.join("config.toml");
        self.ahjo(
            build,
            "install",
            &[
                "--root",
                root.to_str().unwrap(),
                "--listen",
                &self.listen(),
                "--config",
                config.to_str().unwrap(),
            ],
        )
    }

    /// The node process the fake systemd runs now.
    fn node_pid(&self) -> Option<u32> {
        let text = std::fs::read_to_string(self.dir.join(format!("systemd/{UNIT}.service.pid")));
        text.ok()?.trim().parse().ok()
    }

    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.join("systemd/calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// `ahjo <args> --node <this node>` with the installed CLI.
    fn cli(&self, args: &[&str]) -> Output {
        Command::new(self.installed())
            .args(args)
            .args(["--node", &format!("http://{}", self.listen())])
            .output()
            .unwrap()
    }

    fn screen(&self, session: &str) -> String {
        let out = self.cli(&["session", "read", session]);
        String::from_utf8_lossy(&out.stdout).into_owned()
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        // The node, and each product server the fake systemd started.
        let started = std::fs::read_dir(self.dir.join("systemd"))
            .into_iter()
            .flatten();
        for entry in started.flatten() {
            if entry.path().extension().is_some_and(|e| e == "pid")
                && let Ok(pid) = std::fs::read_to_string(entry.path())
            {
                let _ = Command::new("kill").args(["-KILL", pid.trim()]).status();
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A process the test started, stopped when the test ends however it ends.
struct Stopped(std::process::Child);

impl Drop for Stopped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Machine {
    /// What `out` printed, as JSON, after asserting it succeeded; if not,
    /// the node's own log says how far it got.
    fn succeeded(&self, out: &Output) -> Value {
        let log = self.dir.join(format!("systemd/{UNIT}.service.log"));
        assert!(
            out.status.success(),
            "{}\n{}\nthe node's log:\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
            std::fs::read_to_string(&log).unwrap_or_default()
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }
}

async fn health(listen: &str) -> Value {
    let client = ahjo_node_kit::NodeClient::new(Some(&format!("http://{listen}/"))).unwrap();
    let (health, _) = client
        .request(axum::http::Method::GET, "/api/health", None, None)
        .await
        .unwrap();
    health
}

/// Types `text` into `session` through the node, once the node lists it.
async fn send(machine: &Machine, session: &str, text: &str) {
    eventually(&format!("{text} sent to {session}"), || {
        machine
            .cli(&["session", "send", session, text])
            .status
            .success()
            .then_some(())
    })
    .await;
}

/// Waits until `session`'s screen through the node shows `line`.
async fn shows(machine: &Machine, session: &str, line: &str) {
    eventually(&format!("{session} shows {line}"), || {
        machine
            .screen(session)
            .lines()
            .any(|shown| shown.trim() == line)
            .then_some(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upgrade_keeps_every_session_and_the_new_node_serves_it() {
    let Some(tmux) = Server::start_in("ahjo-upgrade") else {
        return;
    };
    tmux.new_session("alpha", 100, 30);
    let machine = Machine::new(&tmux);
    let first = machine.build("first");
    machine.succeeded(&machine.install(&first));
    let pane = tmux.display("alpha", "#{pane_pid}");
    send(&machine, "alpha", "echo before-$((6*7))").await;
    shows(&machine, "alpha", "before-42").await;
    let old_node = machine.node_pid().unwrap();

    let second = machine.build("second");
    let upgraded = machine.succeeded(&machine.ahjo(&second, "upgrade", &[]));
    assert_eq!(upgraded["version"], ahjo_node_kit::VERSION);
    assert_eq!(upgraded["previous"], ahjo_node_kit::VERSION);

    let new_node = machine.node_pid().unwrap();
    assert_ne!(old_node, new_node, "the node did not restart");
    assert!(std::fs::read(machine.installed()).unwrap() == std::fs::read(&second).unwrap());
    let old_build = machine.installed().with_file_name("ahjo.previous");
    assert!(!old_build.exists(), "the replaced build was left behind");
    // The same session, its same process and its screen, through the new node.
    assert_eq!(tmux.display("alpha", "#{pane_pid}"), pane);
    shows(&machine, "alpha", "before-42").await;
    send(&machine, "alpha", "echo after-$((6*7))").await;
    shows(&machine, "alpha", "after-42").await;
    assert_eq!(
        health(&machine.listen()).await["version"],
        ahjo_node_kit::VERSION
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_build_that_fails_its_health_check_is_rolled_back() {
    let Some(tmux) = Server::start_in("ahjo-rollback") else {
        return;
    };
    tmux.new_session("alpha", 100, 30);
    let machine = Machine::new(&tmux);
    let first = machine.build("first");
    machine.succeeded(&machine.install(&first));
    send(&machine, "alpha", "echo kept-$((6*7))").await;
    shows(&machine, "alpha", "kept-42").await;

    // A build that says its version and runs upgrade, but cannot serve.
    let broken = machine.dir.join("builds/broken");
    std::fs::create_dir(&broken).unwrap();
    let broken = broken.join("ahjo");
    write_script(
        &broken,
        format!(
            "#!/bin/sh\ncase \"$1\" in serve) echo 'broken build' >&2; exit 3 ;; esac\nexec {AHJO} \"$@\"\n"
        ),
    );
    let out = machine.ahjo(
        &first,
        "upgrade",
        &["--from", broken.to_str().unwrap(), "--timeout", "3"],
    );
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let error: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(error["error"]["code"], "upgrade_failed", "{error}");
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("no healthy node"), "{message}");
    assert!(message.contains("inactive"), "{message}");

    // The previous build is back, serving, with the session.
    assert!(std::fs::read(machine.installed()).unwrap() == std::fs::read(&first).unwrap());
    let health = health(&machine.listen()).await;
    assert_eq!(health["status"], "ok");
    shows(&machine, "alpha", "kept-42").await;
}

/// A build that upgraded a stored relay file and then failed its health
/// check is stopped first, then the file goes back as the build before it
/// wrote it, then that build starts (ahjo-pza8). Out of order the old
/// build would start on the newer file, or the new one would upgrade it
/// again after the put-back.
#[tokio::test(flavor = "multi_thread")]
async fn a_rollback_stops_the_new_build_then_puts_its_upgraded_files_back_then_starts() {
    let Some(tmux) = Server::start_in("ahjo-rollback-files") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let first = machine.build("first");
    machine.succeeded(&machine.install(&first));
    let relays = machine.dir.join("xdg/ahjo/relays/relays");
    let relay = relays.join("x.relay.toml");

    // A build that upgrades the file as a start does, keeping its old copy
    // and the marker naming what it wrote, then cannot serve.
    let broken = machine.dir.join("builds/broken");
    std::fs::create_dir(&broken).unwrap();
    let broken = broken.join("ahjo");
    let d = relays.display();
    write_script(
        &broken,
        format!(
            "#!/bin/sh
case \"$1\" in serve)
  mkdir -p '{d}'
  printf old > '{d}/x.relay.toml.bak'
  printf '%s\\n%s\\nbroken\\n' \"$(printf old | sha256sum | cut -d' ' -f1)\" \"$(printf new | sha256sum | cut -d' ' -f1)\" > '{d}/x.relay.toml.bak.ahjo-migration'
  printf new > '{d}/x.relay.toml'
  echo 'broken build' >&2; exit 3 ;;
esac\nexec {AHJO} \"$@\"\n"
        ),
    );
    std::fs::write(machine.dir.join("systemd/watch"), relay.to_str().unwrap()).unwrap();
    let out = machine.ahjo(
        &first,
        "upgrade",
        &["--from", broken.to_str().unwrap(), "--timeout", "3"],
    );
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let error: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(error["error"]["code"], "upgrade_failed", "{error}");
    let message = error["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("with the 1 stored relay files"),
        "{message}"
    );

    let seen = std::fs::read_to_string(machine.dir.join("systemd/seen")).unwrap();
    let seen: Vec<&str> = seen.lines().collect();
    let stop = seen
        .iter()
        .rposition(|line| line.starts_with("stop "))
        .unwrap();
    let start = seen
        .iter()
        .rposition(|line| line.starts_with("start "))
        .unwrap();
    assert!(stop < start, "{seen:?}");
    assert_eq!(seen[stop], "stop new", "{seen:?}");
    assert_eq!(seen[start], "start old", "{seen:?}");
    assert!(!relays.join("x.relay.toml.bak").exists());
    assert_eq!(health(&machine.listen()).await["status"], "ok");
}

/// A rollback to a build from before `/api/health` said its process takes
/// that build on its version alone, and says so.
#[tokio::test(flavor = "multi_thread")]
async fn a_rollback_to_a_build_that_does_not_say_its_process_says_it_took_its_version() {
    let Some(tmux) = Server::start_in("ahjo-pidless") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let first = machine.build("first");
    machine.succeeded(&machine.install(&first));
    // The installed build becomes an older one: its node answers health
    // with its version and status alone. The unit's process only waits; the
    // test answers for it.
    let stopped = Command::new(machine.dir.join("fakebin/systemctl"))
        .args(["--user", "stop", &format!("{UNIT}.service")])
        .env("FAKE_SYSTEMD", machine.dir.join("systemd"))
        .env("FAKE_SYSTEMD_UNITS", machine.dir.join("units"))
        .status()
        .unwrap();
    assert!(stopped.success());
    write_script(
        &machine.installed(),
        format!("#!/bin/sh\ncase \"$1\" in serve) exec sleep 60 ;; esac\nexec {AHJO} \"$@\"\n"),
    );
    let older = tokio::net::TcpListener::bind(machine.listen).await.unwrap();
    let answering = tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        loop {
            let (mut stream, _) = older.accept().await.unwrap();
            let mut asked = [0; 4096];
            let _ = stream.read(&mut asked).await;
            let body = format!(
                "{{\"status\":\"ok\",\"version\":\"{}\"}}",
                ahjo_node_kit::VERSION
            );
            let answer = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(answer.as_bytes()).await;
        }
    });

    // A new build that cannot serve: the older one is put back.
    let broken = machine.dir.join("builds/broken");
    std::fs::create_dir(&broken).unwrap();
    let broken = broken.join("ahjo");
    write_script(
        &broken,
        format!(
            "#!/bin/sh\ncase \"$1\" in serve) echo 'broken build' >&2; exit 3 ;; esac\nexec {AHJO} \"$@\"\n"
        ),
    );
    let out = machine.ahjo(
        &first,
        "upgrade",
        &["--from", broken.to_str().unwrap(), "--timeout", "2"],
    );
    answering.abort();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let error: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(error["error"]["code"], "upgrade_failed", "{error}");
    let message = error["error"]["message"].as_str().unwrap();
    // The new build was not taken on its version: it says why.
    assert!(message.contains("without its process"), "{message}");
    assert!(
        message.contains("(taken on its version alone: that build does not say its process)"),
        "{message}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn install_is_idempotent_and_writes_the_expected_unit() {
    let Some(tmux) = Server::start_in("ahjo-install") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let first = machine.build("first");
    let installed = machine.succeeded(&machine.install(&first));
    assert_eq!(installed["changed"], true);
    assert_eq!(installed["listen"], machine.listen());
    let unit = std::fs::read_to_string(machine.unit_file()).unwrap();
    let mut environment = vec![(
        "PATH".to_owned(),
        format!(
            "{}:{}",
            machine.dir.join("fakebin").display(),
            std::env::var("PATH").unwrap_or_default()
        ),
    )];
    if let Some(tmux) = std::env::var_os("AHJO_TMUX").filter(|v| !v.is_empty()) {
        environment.push(("AHJO_TMUX".into(), tmux.to_string_lossy().into()));
    }
    let expected = Unit {
        binary: machine.installed(),
        listen: machine.listen(),
        config: Some(machine.dir.join("config.toml")),
        environment,
    };
    assert_eq!(unit, expected.render());
    let service = format!("{UNIT}.service");
    assert_eq!(
        machine.calls(),
        [
            format!("--user is-active {service}"),
            "--user daemon-reload".into(),
            format!("--user enable --quiet {service}"),
            format!("--user start {service}"),
            format!("--user show --property=MainPID --value {service}"),
        ]
    );
    let pid = machine.node_pid().unwrap();

    let again = machine.succeeded(&machine.install(&first));
    assert_eq!(again["changed"], false, "{again}");
    assert!(
        again["summary"]
            .as_str()
            .unwrap()
            .starts_with("Already installed")
    );
    assert_eq!(std::fs::read_to_string(machine.unit_file()).unwrap(), unit);
    assert_eq!(
        machine.node_pid(),
        Some(pid),
        "a second install restarted it"
    );
    assert_eq!(
        machine.calls()[5..],
        [
            format!("--user is-active {service}"),
            format!("--user enable --quiet {service}"),
            format!("--user show --property=MainPID --value {service}"),
        ]
    );

    // A different build is an upgrade's job, not install's.
    let other = machine.build("other");
    let changed = Command::new("sh")
        .args(["-c", r#"printf '\0' >> "$1""#, "sh"])
        .arg(&other)
        .status()
        .unwrap();
    assert!(changed.success(), "changing {}", other.display());
    let refused = machine.install(&other);
    assert_eq!(refused.status.code(), Some(1));
    let error: Value = serde_json::from_slice(&refused.stderr).unwrap();
    assert_eq!(error["error"]["code"], "install_running", "{error}");
    assert_eq!(machine.node_pid(), Some(pid));
}

#[tokio::test(flavor = "multi_thread")]
async fn install_does_not_take_another_node_on_its_port_for_its_own() {
    let Some(tmux) = Server::start_in("ahjo-squatter") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let first = machine.build("first");
    // A node of the same build, not the unit's, already serving the port.
    let squatter = Command::new(&first)
        .args(["serve", "--listen", &machine.listen(), "--config"])
        .arg(machine.dir.join("config.toml"))
        .env("HOME", machine.dir.join("home"))
        .env("XDG_CONFIG_HOME", machine.dir.join("xdg"))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let squatter = Stopped(squatter);
    eventually("the other node serves", || {
        std::net::TcpStream::connect(machine.listen).ok()
    })
    .await;

    let root = machine.dir.join("root");
    let config = machine.dir.join("config.toml");
    let out = machine.ahjo(
        &first,
        "install",
        &[
            "--root",
            root.to_str().unwrap(),
            "--listen",
            &machine.listen(),
            "--config",
            config.to_str().unwrap(),
            "--timeout",
            "3",
        ],
    );
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let error: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(error["error"]["code"], "install_unhealthy", "{error}");
    let message = error["error"]["message"].as_str().unwrap();
    assert!(
        message.contains(&format!("process {}", squatter.0.id())),
        "{message}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn install_says_when_systemd_cannot_name_the_units_process() {
    let Some(tmux) = Server::start_in("ahjo-nobus") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let first = machine.build("first");
    std::fs::write(machine.dir.join("systemd/show-fails"), "").unwrap();
    let root = machine.dir.join("root");
    let config = machine.dir.join("config.toml");
    let out = machine.ahjo(
        &first,
        "install",
        &[
            "--root",
            root.to_str().unwrap(),
            "--listen",
            &machine.listen(),
            "--config",
            config.to_str().unwrap(),
            // Long enough for the node to be up and answering on a busy
            // machine: the wait ends on what it saw last, which must be
            // the node's answer, not its silence while it starts.
            "--timeout",
            "15",
        ],
    );
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let error: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(error["error"]["code"], "install_unhealthy", "{error}");
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("main process failed"), "{message}");
    assert!(message.contains("Failed to connect to bus"), "{message}");
    assert!(!message.contains("another node"), "{message}");
}

#[tokio::test(flavor = "multi_thread")]
async fn uninstall_takes_the_unit_and_the_build_away_and_keeps_sessions_and_config() {
    let Some(tmux) = Server::start_in("ahjo-uninstall") else {
        return;
    };
    tmux.new_session("alpha", 100, 30);
    let machine = Machine::new(&tmux);
    let first = machine.build("first");
    machine.succeeded(&machine.install(&first));
    let node = machine.node_pid().unwrap();
    let pane = tmux.display("alpha", "#{pane_pid}");
    let service = format!("{UNIT}.service");
    let enabled = machine.dir.join(format!("systemd/{service}.enabled"));
    assert!(enabled.exists());

    let gone = machine.succeeded(&machine.ahjo(&first, "uninstall", &[]));
    assert_eq!(gone["unit"], service.as_str());
    assert_eq!(
        gone["removed"],
        serde_json::json!([machine.installed()]),
        "{gone}"
    );
    assert!(!machine.unit_file().exists());
    assert!(!machine.installed().exists());
    assert!(!enabled.exists(), "the unit is still enabled");
    assert_eq!(machine.node_pid(), None, "the node still runs");
    assert!(
        !Path::new(&format!("/proc/{node}")).exists(),
        "the node process outlived its unit"
    );
    // What is not the install's stays: the session, and the config.
    assert_eq!(tmux.display("alpha", "#{pane_pid}"), pane);
    assert!(machine.dir.join("config.toml").exists());

    // Nothing is left to take away, and a wrong flag is a wrong command line.
    let again = machine.ahjo(&first, "uninstall", &[]);
    assert_eq!(again.status.code(), Some(1));
    let error: Value = serde_json::from_slice(&again.stderr).unwrap();
    assert_eq!(error["error"]["code"], "not_installed", "{error}");
    let wrong = machine.ahjo(&first, "uninstall", &["--root", "/nowhere"]);
    assert_eq!(wrong.status.code(), Some(2));
    let error: Value = serde_json::from_slice(&wrong.stderr).unwrap();
    assert_eq!(error["error"]["code"], "bad_arguments", "{error}");
}

/// One GET to the node on `listen`: its status and body.
fn get(listen: &str, path: &str) -> (u16, Vec<u8>) {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect(listen).unwrap();
    write!(
        s,
        "GET {path} HTTP/1.1\r\nHost: {listen}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut all = Vec::new();
    s.read_to_end(&mut all).unwrap();
    let end = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&all[..end]).into_owned();
    assert!(
        !head
            .to_ascii_lowercase()
            .contains("transfer-encoding: chunked"),
        "{head}"
    );
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, all[end + 4..].to_vec())
}

/// The Windows apps and ahjo.exe as cargo leaves them, each carrying `version`.
fn windows_build(dir: &Path, version: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    for name in [
        "ahjo-swarm.exe",
        "ahjo-brain.exe",
        "ahjo-desk.exe",
        "ahjo.exe",
    ] {
        let bytes = format!("MZ {name} ... {version} ...");
        std::fs::write(dir.join(name), bytes).unwrap();
    }
    dir.to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upgrade_puts_the_windows_apps_beside_the_node_which_hands_them_out() {
    let Some(tmux) = Server::start_in("ahjo-apps") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let first = machine.build("first");
    machine.succeeded(&machine.install(&first));
    let listen = machine.listen();
    // The node keeps none yet, and says how they come.
    let (status, body) = get(&listen, "/apps/windows");
    assert_eq!(status, 404);
    let error: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(error["error"]["code"], "no_apps", "{error}");
    let apps = machine.dir.join("root/apps/windows");
    let stale = apps.join("0.0.0+0000000");
    std::fs::create_dir_all(&stale).unwrap();

    // Builds of another commit are refused before anything changes.
    let wrong = windows_build(&machine.dir.join("win-wrong"), "0.0.0+0000000");
    let pid = machine.node_pid();
    let second = machine.build("second");
    let out = machine.ahjo(
        &second,
        "upgrade",
        &["--windows-apps", wrong.to_str().unwrap()],
    );
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let error: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(error["error"]["code"], "apps_mismatch", "{error}");
    assert_eq!(
        machine.node_pid(),
        pid,
        "a refused upgrade restarted the node"
    );
    assert!(std::fs::read(machine.installed()).unwrap() == std::fs::read(&first).unwrap());

    let version = ahjo_node_kit::VERSION;
    let windows = windows_build(&machine.dir.join("win"), version);
    let upgraded = machine.succeeded(&machine.ahjo(
        &second,
        "upgrade",
        &["--windows-apps", windows.to_str().unwrap()],
    ));
    assert_eq!(
        upgraded["windows_apps"].as_str().map(PathBuf::from),
        Some(apps.join(version)),
        "{upgraded}"
    );
    assert!(!stale.exists(), "another version's apps were left");

    let (status, body) = get(&listen, "/apps/windows");
    assert_eq!(status, 200);
    let manifest: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(manifest["version"], version);
    let files = manifest["files"].as_array().unwrap();
    assert_eq!(files.len(), 4, "{manifest}");
    for file in files {
        let name = file["name"].as_str().unwrap();
        let (status, bytes) = get(&listen, &format!("/apps/windows/{name}"));
        assert_eq!(status, 200, "{name}");
        assert_eq!(bytes, std::fs::read(windows.join(name)).unwrap());
        assert_eq!(file["size"], bytes.len());
        use sha2::Digest;
        let sum: String = sha2::Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(file["sha256"], sum);
    }
    // Only what the manifest names.
    assert_eq!(get(&listen, "/apps/windows/manifest.json").0, 404);
    assert_eq!(get(&listen, "/apps/windows/..%2Fmanifest.json").0, 404);

    // The script installs from this node, as the request named it.
    let (status, script) = get(&listen, "/install.ps1");
    assert_eq!(status, 200);
    let script = String::from_utf8(script).unwrap();
    assert!(
        script.contains(&format!("$node = 'http://{listen}'")),
        "{script}"
    );
    assert!(script.is_ascii(), "Windows PowerShell reads it as ANSI");

    // From the installed build, the apps alone: nothing restarts.
    let pid = machine.node_pid();
    let again = machine.succeeded(&machine.ahjo(
        &machine.installed(),
        "upgrade",
        &["--windows-apps", windows.to_str().unwrap()],
    ));
    assert_eq!(again["version"], version, "{again}");
    assert_eq!(
        machine.node_pid(),
        pid,
        "placing the apps restarted the node"
    );
    assert_eq!(get(&listen, "/apps/windows").0, 200);

    // Uninstall takes them away with the build.
    machine.succeeded(&machine.ahjo(&machine.installed(), "uninstall", &[]));
    assert!(!machine.dir.join("root/apps").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_that_answered_and_then_went_quiet_is_named_in_the_failure() {
    let Some(tmux) = Server::start_in("ahjo-quiet") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let first = machine.build("first");
    // What holds the port answers its first health check as another build,
    // then takes every later one and never answers, as a node on a busy
    // machine may. The failure must still say what it answered.
    let port = TcpListener::bind(machine.listen).unwrap();
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        let mut held = Vec::new();
        for (n, stream) in port.incoming().enumerate() {
            let Ok(mut stream) = stream else { return };
            if n == 0 {
                let mut request = [0; 4096];
                let _ = stream.read(&mut request);
                let body = r#"{"status":"ok","version":"squatter"}"#;
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
            } else {
                held.push(stream);
            }
        }
    });

    let root = machine.dir.join("root");
    let config = machine.dir.join("config.toml");
    let out = machine.ahjo(
        &first,
        "install",
        &[
            "--root",
            root.to_str().unwrap(),
            "--listen",
            &machine.listen(),
            "--config",
            config.to_str().unwrap(),
            "--timeout",
            "5",
        ],
    );
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let error: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(error["error"]["code"], "install_unhealthy", "{error}");
    let message = error["error"]["message"].as_str().unwrap();
    assert!(
        message.contains(
            "it answers as version squatter, status \"ok\", then /api/health did not answer"
        ),
        "{message}"
    );
}

// Upgrading from a signed release (ahjo-ssz1.2.4). Releases are laid out
// as GitHub serves them under `releases/`, in ahjo-ssz1.2.1's format, and
// signed with keys each test makes. A build "carrying" a key is this ahjo
// with that key in place of the one compiled in, as a build of that key
// would be.

/// `curl --output <file> <url>` for one scratch folder: a URL's part after
/// `/releases/` is a path under `$FAKE_RELEASES`, missing as GitHub's 404
/// is. Each URL asked for goes to `asked`.
const FAKE_CURL: &str = r#"#!/bin/sh
out= take= url=
for arg; do
  if [ -n "$take" ]; then out=$arg; take=; continue; fi
  [ "$arg" = --output ] && take=1
  url=$arg
done
echo "$url" >> "$FAKE_RELEASES/asked"
file="$FAKE_RELEASES/${url#*/releases/}"
[ -f "$file" ] || { echo "curl: (22) The requested URL returned error: 404" >&2; exit 22; }
cat "$file" > "$out"
"#;

/// The compiled-in key's line: Ahjo's release key.
fn compiled_key() -> &'static str {
    let file = include_str!("../src/install/release-key.pub");
    file.lines().nth(1).unwrap()
}

fn key() -> minisign::KeyPair {
    minisign::KeyPair::generate_unencrypted_keypair(minisign::KeyAlgorithm::Ed25519).unwrap()
}

/// The installed build's version, without its commit: `0.0.1`.
fn base_version() -> &'static str {
    ahjo_node_kit::VERSION.split('+').next().unwrap()
}

/// A version `n` patch releases after this build's.
fn later(n: u64) -> String {
    let mut parts: Vec<u64> = base_version()
        .split('.')
        .map(|p| p.parse().unwrap())
        .collect();
    *parts.last_mut().unwrap() += n;
    parts
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(".")
}

const OLDER: &str = "0.0.0";

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

impl Machine {
    /// A build of ahjo at `builds/<name>/ahjo` that carries `key`.
    fn carrying(&self, name: &str, key: &minisign::PublicKey) -> PathBuf {
        self.carrying_line(name, &key.to_base64())
    }

    /// This build with no release key: a line of a key's length that is
    /// none, as the repository held before the key was made.
    fn keyless(&self) -> PathBuf {
        let line = format!("{:-<1$}", "no-release-key:", compiled_key().len());
        self.carrying_line("keyless", &line)
    }

    /// This build with `key` written over its compiled-in key line.
    fn carrying_line(&self, name: &str, key: &str) -> PathBuf {
        let slot = compiled_key();
        assert_eq!(slot.len(), key.len(), "release-key.pub holds a key line");
        let mut bytes = std::fs::read(AHJO).unwrap();
        let found: Vec<usize> = memchr::memmem::find_iter(&bytes, slot.as_bytes()).collect();
        assert!(!found.is_empty(), "the compiled-in key is not in {AHJO}");
        for at in found {
            bytes[at..at + slot.len()].copy_from_slice(key.as_bytes());
        }
        let dir = self.dir.join("builds").join(name);
        std::fs::create_dir(&dir).unwrap();
        // Written as plain bytes, then copied into place by a child, so no
        // fork of this process holds the executable open for writing.
        let bytes_file = dir.join("ahjo.bytes");
        std::fs::write(&bytes_file, &bytes).unwrap();
        let path = dir.join("ahjo");
        assert!(
            Command::new("cp")
                .arg(&bytes_file)
                .arg(&path)
                .status()
                .unwrap()
                .success()
        );
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// Publishes release `version` holding `ahjo` and an `ahjo-swarm` of
    /// `app`, signed by `signer`. Answers its folder.
    fn publish(
        &self,
        version: &str,
        signer: &minisign::KeyPair,
        ahjo: &Path,
        app: &[u8],
    ) -> PathBuf {
        let dir = self.dir.join(format!("releases/download/v{version}"));
        std::fs::create_dir_all(&dir).unwrap();
        let top = format!("ahjo-{version}-{}-linux", std::env::consts::ARCH);
        let archive = format!("{top}.tar.gz");
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            // Stored, not squeezed: a debug build is large and the test
            // is about the checks, not the size.
            flate2::Compression::none(),
        ));
        tar.append_path_with_name(ahjo, format!("{top}/ahjo"))
            .unwrap();
        let mut header = tar::Header::new_gnu();
        header.set_size(app.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        tar.append_data(&mut header, format!("{top}/ahjo-swarm"), app)
            .unwrap();
        let bytes = tar.into_inner().unwrap().finish().unwrap();
        std::fs::write(dir.join(&archive), &bytes).unwrap();
        std::fs::write(dir.join("install.sh"), "#!/bin/sh\n").unwrap();
        let sums = format!(
            "{}  {archive}\n{}  install.sh\n",
            sha256_hex(&bytes),
            sha256_hex(b"#!/bin/sh\n")
        );
        std::fs::write(dir.join("SHA256SUMS"), &sums).unwrap();
        self.sign(&dir, signer, sums.as_bytes());
        dir
    }

    /// Writes `dir`'s SHA256SUMS.minisig: `signer`'s signature over `what`.
    fn sign(&self, dir: &Path, signer: &minisign::KeyPair, what: &[u8]) {
        let signature = minisign::sign(
            None,
            &signer.sk,
            std::io::Cursor::new(what),
            Some("timestamp:0\tfile:SHA256SUMS\thashed"),
            None,
        )
        .unwrap();
        std::fs::write(dir.join("SHA256SUMS.minisig"), signature.into_string()).unwrap();
    }

    /// A small ahjo for a release that is refused before its build would
    /// run: publishing and checking it costs less than a real build.
    fn never_run(&self) -> PathBuf {
        let path = self.dir.join("builds/never-run");
        if !path.exists() {
            write_script(&path, "#!/bin/sh\nexit 9\n");
        }
        path
    }

    /// Makes `version` the release GitHub answers as the latest.
    fn make_latest(&self, version: &str) {
        let latest = self.dir.join("releases/latest");
        std::fs::create_dir_all(&latest).unwrap();
        let link = latest.join("download");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(format!("../download/v{version}"), &link).unwrap();
    }

    fn upgrade_to(&self, release: &str) -> Output {
        self.ahjo(&self.installed(), "upgrade", &["--release", release])
    }

    /// What `out` printed on stderr as JSON, after asserting it failed
    /// with `code`.
    fn refused(&self, out: &Output, code: &str) -> String {
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        let error: Value = serde_json::from_slice(&out.stderr).unwrap();
        assert_eq!(error["error"]["code"], code, "{error}");
        error["error"]["message"].as_str().unwrap().to_owned()
    }

    /// What is installed, and the node running it: a refused release
    /// leaves all of it as it was.
    fn state(&self) -> (Vec<u8>, Option<u32>, Vec<String>, Vec<String>) {
        let mut files: Vec<String> = std::fs::read_dir(self.installed().parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        files.sort();
        (
            std::fs::read(self.installed()).unwrap(),
            self.node_pid(),
            self.calls(),
            files,
        )
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_signed_release_replaces_ahjo_and_ahjo_swarm_and_latest_never_goes_back() {
    let Some(tmux) = Server::start_in("ahjo-release") else {
        return;
    };
    tmux.new_session("alpha", 100, 30);
    let machine = Machine::new(&tmux);
    let signer = key();
    let client = machine.carrying("client", &signer.pk);
    machine.succeeded(&machine.install(&client));
    send(&machine, "alpha", "echo before-$((6*7))").await;
    shows(&machine, "alpha", "before-42").await;
    let old_node = machine.node_pid().unwrap();

    let next = later(1);
    let shipped = machine.carrying("shipped", &signer.pk);
    machine.publish(&next, &signer, &shipped, b"the app");
    machine.make_latest(&next);
    let upgraded = machine.succeeded(&machine.upgrade_to("latest"));
    assert_eq!(upgraded["release"], next.as_str());
    assert_eq!(upgraded["version"], ahjo_node_kit::VERSION);
    let summary = upgraded["summary"].as_str().unwrap();
    assert!(summary.contains("matched its signature"), "{summary}");

    assert!(std::fs::read(machine.installed()).unwrap() == std::fs::read(&shipped).unwrap());
    let app = machine.installed().with_file_name("ahjo-swarm");
    assert_eq!(std::fs::read(&app).unwrap(), b"the app");
    assert_ne!(
        machine.node_pid().unwrap(),
        old_node,
        "the node did not restart"
    );
    // Only the build and its app are left beside it: no download, no
    // previous build.
    assert_eq!(machine.state().3, ["ahjo", "ahjo-swarm"]);
    shows(&machine, "alpha", "before-42").await;
    let asked = std::fs::read_to_string(machine.dir.join("releases/asked")).unwrap();
    assert!(
        asked.lines().all(|url| url.starts_with("https://")),
        "{asked}"
    );

    // A latest of the installed build's own version: nothing to do.
    machine.publish(base_version(), &signer, &machine.never_run(), b"the app");
    machine.make_latest(base_version());
    let before = machine.state();
    let again = machine.succeeded(&machine.upgrade_to("latest"));
    assert_eq!(again["changed"], false, "{again}");
    assert_eq!(machine.state(), before);
}

/// A wrong signature, a changed archive, an unknown key, an older latest
/// and a build without a key each refuse before anything is touched.
#[tokio::test(flavor = "multi_thread")]
async fn a_release_that_fails_a_check_changes_nothing() {
    let Some(tmux) = Server::start_in("ahjo-release-refused") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let signer = key();
    let client = machine.carrying("client", &signer.pk);
    machine.succeeded(&machine.install(&client));
    let shipped = machine.carrying("shipped", &signer.pk);
    let before = machine.state();

    let wrong = later(1);
    let dir = machine.publish(&wrong, &signer, &machine.never_run(), b"app");
    machine.sign(&dir, &signer, b"other sums");
    machine.make_latest(&wrong);
    let said = machine.refused(&machine.upgrade_to("latest"), "release_signature_bad");
    assert!(said.contains("does not match its signature"), "{said}");
    assert_eq!(machine.state(), before);

    let changed = later(2);
    let dir = machine.publish(&changed, &signer, &machine.never_run(), b"app");
    let archive = dir.join(format!(
        "ahjo-{changed}-{}-linux.tar.gz",
        std::env::consts::ARCH
    ));
    let mut bytes = std::fs::read(&archive).unwrap();
    bytes.push(0);
    std::fs::write(&archive, bytes).unwrap();
    let said = machine.refused(&machine.upgrade_to(&changed), "release_archive_bad");
    assert!(
        said.contains("does not match the release's signed SHA256SUMS"),
        "{said}"
    );
    assert_eq!(machine.state(), before);

    let unknown = later(3);
    machine.publish(&unknown, &key(), &machine.never_run(), b"app");
    machine.make_latest(&unknown);
    let said = machine.refused(&machine.upgrade_to("latest"), "release_signature_bad");
    assert!(said.contains("a key this build does not trust"), "{said}");
    assert_eq!(machine.state(), before);

    machine.publish(OLDER, &signer, &shipped, b"app");
    machine.make_latest(OLDER);
    let said = machine.refused(&machine.upgrade_to("latest"), "release_older");
    assert!(said.contains("is older than"), "{said}");
    assert_eq!(machine.state(), before);

    // The key that counts is the running build's: one without a key checks
    // nothing and refuses.
    let out = machine.ahjo(&machine.keyless(), "upgrade", &["--release", OLDER]);
    machine.refused(&out, "no_release_key");
    assert_eq!(machine.state(), before);

    // Named, an older release is put in.
    let went_back = machine.succeeded(&machine.upgrade_to(OLDER));
    assert_eq!(went_back["release"], OLDER);
    assert!(std::fs::read(machine.installed()).unwrap() == std::fs::read(&shipped).unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_release_whose_build_does_not_start_is_rolled_back() {
    let Some(tmux) = Server::start_in("ahjo-release-rollback") else {
        return;
    };
    tmux.new_session("alpha", 100, 30);
    let machine = Machine::new(&tmux);
    let signer = key();
    let client = machine.carrying("client", &signer.pk);
    machine.succeeded(&machine.install(&client));
    send(&machine, "alpha", "echo kept-$((6*7))").await;
    shows(&machine, "alpha", "kept-42").await;

    let broken = machine.dir.join("builds/broken");
    std::fs::create_dir(&broken).unwrap();
    let broken = broken.join("ahjo");
    write_script(
        &broken,
        format!(
            "#!/bin/sh\ncase \"$1\" in serve) echo 'broken build' >&2; exit 3 ;; esac\nexec {AHJO} \"$@\"\n"
        ),
    );
    let next = later(1);
    machine.publish(&next, &signer, &broken, b"app");
    machine.make_latest(&next);
    let out = machine.ahjo(
        &machine.installed(),
        "upgrade",
        &["--release", "latest", "--timeout", "3"],
    );
    let said = machine.refused(&out, "upgrade_failed");
    assert!(said.contains("no healthy node"), "{said}");

    assert!(std::fs::read(machine.installed()).unwrap() == std::fs::read(&client).unwrap());
    assert!(
        !machine.installed().with_file_name("ahjo-swarm").exists(),
        "the release's app stayed after its build was taken out"
    );
    assert_eq!(health(&machine.listen()).await["status"], "ok");
    shows(&machine, "alpha", "kept-42").await;
}

/// Key rotation: a release signed with the old key carries a build with
/// the new one, which from then on trusts the new key alone.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_key_is_trusted_through_a_release_signed_with_the_old_one() {
    let Some(tmux) = Server::start_in("ahjo-release-rotation") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let (old_key, new_key) = (key(), key());
    let client = machine.carrying("client", &old_key.pk);
    machine.succeeded(&machine.install(&client));

    let rotating = later(1);
    let with_new_key = machine.carrying("with-new-key", &new_key.pk);
    machine.publish(&rotating, &old_key, &with_new_key, b"app");
    machine.make_latest(&rotating);
    machine.succeeded(&machine.upgrade_to("latest"));
    assert!(std::fs::read(machine.installed()).unwrap() == std::fs::read(&with_new_key).unwrap());

    let signed_new = later(2);
    machine.publish(&signed_new, &new_key, &with_new_key, b"app");
    machine.make_latest(&signed_new);
    let upgraded = machine.succeeded(&machine.upgrade_to("latest"));
    assert_eq!(upgraded["release"], signed_new.as_str());

    let signed_old = later(3);
    machine.publish(&signed_old, &old_key, &machine.never_run(), b"app");
    machine.make_latest(&signed_old);
    let before = machine.state();
    let said = machine.refused(&machine.upgrade_to("latest"), "release_signature_bad");
    assert!(said.contains("a key this build does not trust"), "{said}");
    assert_eq!(machine.state(), before);
}

/// The `desk` program of this build, beside `ahjo`: built when this crate's
/// tests ran alone.
fn desk_program() -> PathBuf {
    let desk = Path::new(AHJO).with_file_name("desk");
    if !desk.exists() {
        let target = desk.parent().and_then(Path::parent).unwrap();
        let built = Command::new(env!("CARGO"))
            .args(["build", "-p", "desk", "--bin", "desk", "--target-dir"])
            .arg(target)
            .status()
            .unwrap();
        assert!(built.success(), "building desk");
    }
    desk
}

impl Machine {
    /// `ahjo <args> --json` from `build`, with the scratch unit folder.
    fn product(&self, build: &Path, args: &[&str]) -> Output {
        let mut command = self.command(build);
        command.args(args).arg("--json");
        command.arg("--unit-dir").arg(self.dir.join("units"));
        command.output().unwrap()
    }

    fn install_desk(&self, build: &Path, name: &str, extra: &[&str]) -> Output {
        let root = self.dir.join("root");
        // No name: install's own.
        let mut args = vec!["install", "desk"];
        args.extend(Some(name).filter(|name| !name.is_empty()));
        args.extend(["--root", root.to_str().unwrap()]);
        args.extend(["--timeout", HEALTHY_WITHIN]);
        args.extend(extra);
        let desk = desk_program();
        args.extend(["--from", desk.to_str().unwrap()]);
        self.product(build, &args)
    }

    fn installed_list(&self, build: &Path) -> Vec<Value> {
        let listed = self.product(build, &["installed", "--unit", UNIT]);
        let listed = self.succeeded(&listed);
        listed["installed"].as_array().unwrap().clone()
    }

    fn desk_file(&self, name: &str) -> PathBuf {
        self.dir.join(format!("xdg/ahjo/desk/{name}.toml"))
    }

    fn pid_of(&self, service: &str) -> Option<u32> {
        let text = std::fs::read_to_string(self.dir.join(format!("systemd/{service}.pid")));
        text.ok()?.trim().parse().ok()
    }
}

/// An address on this test process's own loopback address that nothing
/// listens on.
fn another_address() -> String {
    own_address().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn swarm_and_two_desks_install_list_and_one_desk_goes_alone() {
    let Some(tmux) = Server::start_in("ahjo-products") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let build = machine.build("first");
    machine.succeeded(&machine.install(&build));
    let (main_at, grove_at) = (another_address(), another_address());
    let main = machine.succeeded(&machine.install_desk(&build, "main", &["--listen", &main_at]));
    assert_eq!(main["unit"], "ahjo-desk-main.service", "{main}");
    let grove = machine.install_desk(&build, "grove", &["--listen", &grove_at]);
    let grove = machine.succeeded(&grove);
    assert_eq!(grove["version"], ahjo_node_kit::VERSION);

    // Each has its own file, data folder, unit and address.
    let program = machine.dir.join("root/bin/desk");
    assert!(std::fs::read(&program).unwrap() == std::fs::read(desk_program()).unwrap());
    for (name, at) in [("main", &main_at), ("grove", &grove_at)] {
        let text = std::fs::read_to_string(machine.desk_file(name)).unwrap();
        assert!(text.contains(&format!("listen = \"{at}\"")), "{text}");
        let data = machine
            .dir
            .join(format!("home/.local/share/ahjo/desk/{name}"));
        assert!(
            text.contains(&format!("data = \"{}\"", data.display())),
            "{text}"
        );
        assert!(
            data.join("lock").exists(),
            "{name}'s server holds no data folder"
        );
        let unit = machine.dir.join(format!("units/ahjo-desk-{name}.service"));
        let unit = std::fs::read_to_string(unit).unwrap();
        let file = machine.desk_file(name);
        let exec = format!("ExecStart={} serve {}\n", program.display(), file.display());
        assert!(unit.contains(&exec), "{unit}");
        let health = health(at).await;
        assert_eq!(
            (health["product"].as_str(), health["instance"].as_str()),
            (Some("desk"), Some(name))
        );
    }

    // Run again it changes nothing; another section of the file stays.
    let main_file = machine.desk_file("main");
    let mut text = std::fs::read_to_string(&main_file).unwrap();
    text.push_str("\n[desk]\nuser = \"Robin\"\n");
    std::fs::write(&main_file, &text).unwrap();
    let again = machine.succeeded(&machine.install_desk(&build, "main", &[]));
    assert_eq!(again["changed"], false, "{again}");
    assert_eq!(std::fs::read_to_string(&main_file).unwrap(), text);

    // One command lists all three, with address, version and health.
    let listed = machine.installed_list(&build);
    let rows: Vec<(&str, &str, &str, &str, &str)> = listed
        .iter()
        .map(|row| {
            (
                row["product"].as_str().unwrap(),
                row["instance"].as_str().unwrap_or("-"),
                row["address"].as_str().unwrap(),
                row["version"].as_str().unwrap_or("-"),
                row["health"].as_str().unwrap(),
            )
        })
        .collect();
    let version = ahjo_node_kit::VERSION;
    let swarm_at = machine.listen();
    assert_eq!(
        rows,
        [
            ("swarm", "-", swarm_at.as_str(), version, "ok"),
            ("desk", "grove", grove_at.as_str(), version, "ok"),
            ("desk", "main", main_at.as_str(), version, "ok"),
        ]
    );
    let mut table = machine.command(&build);
    table.args(["installed", "--unit", UNIT, "--unit-dir"]);
    let table = table.arg(machine.dir.join("units")).output().unwrap();
    let table = String::from_utf8(table.stdout).unwrap();
    assert!(table.starts_with("PRODUCT"), "{table}");
    assert_eq!(table.lines().count(), 4, "{table}");

    // Removing grove leaves Swarm and main as they were.
    let node = machine.node_pid().unwrap();
    let main_pid = machine.pid_of("ahjo-desk-main.service").unwrap();
    let main_data = machine.dir.join("home/.local/share/ahjo/desk/main");
    let gone = machine.succeeded(&machine.product(&build, &["uninstall", "desk", "grove"]));
    assert_eq!(
        gone["removed"],
        Value::Null,
        "the program went with main still there"
    );
    assert!(program.exists());
    assert!(!machine.dir.join("units/ahjo-desk-grove.service").exists());
    assert!(!machine.desk_file("grove").exists());
    assert!(
        machine
            .dir
            .join("xdg/ahjo/desk/grove.toml.removed")
            .exists()
    );
    assert!(
        machine
            .dir
            .join("home/.local/share/ahjo/desk/grove")
            .is_dir()
    );
    assert_eq!(machine.pid_of("ahjo-desk-grove.service"), None);
    assert_eq!(std::fs::read_to_string(&main_file).unwrap(), text);
    assert!(main_data.join("lock").exists());
    assert_eq!(machine.node_pid(), Some(node));
    assert_eq!(machine.pid_of("ahjo-desk-main.service"), Some(main_pid));
    let rows: Vec<String> = (machine.installed_list(&build).iter())
        .map(|row| format!("{} {} {}", row["product"], row["instance"], row["health"]))
        .collect();
    assert_eq!(rows, ["\"swarm\" null \"ok\"", "\"desk\" \"main\" \"ok\""]);

    // The desk command finds main from its file and reaches its server.
    let listed = machine
        .command(&program)
        .args(["list", "--json"])
        .output()
        .unwrap();
    assert!(
        listed.status.success(),
        "{}",
        String::from_utf8_lossy(&listed.stderr)
    );

    // Installing grove again takes back its file and its data.
    let back = machine.succeeded(&machine.install_desk(&build, "grove", &[]));
    assert_eq!(back["listen"], grove_at.as_str(), "{back}");

    // The last instance takes the program with it; Swarm's install stays.
    for name in ["grove", "main"] {
        machine.succeeded(&machine.product(&build, &["uninstall", "desk", name]));
    }
    assert!(!program.exists());
    assert!(machine.installed().exists());
    assert_eq!(machine.node_pid(), Some(node));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_desk_command_the_user_already_has_is_never_replaced() {
    let Some(tmux) = Server::start_in("ahjo-not-ours") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let build = machine.build("first");
    let theirs = machine.dir.join("root/bin/desk");
    std::fs::create_dir_all(theirs.parent().unwrap()).unwrap();
    write_script(&theirs, "#!/bin/sh\necho their desk\n");
    let refused = machine.install_desk(&build, "main", &["--listen", &another_address()]);
    assert_eq!(refused.status.code(), Some(1));
    let error: Value = serde_json::from_slice(&refused.stderr).unwrap();
    assert_eq!(error["error"]["code"], "not_ours", "{error}");
    assert_eq!(
        std::fs::read_to_string(&theirs).unwrap(),
        "#!/bin/sh\necho their desk\n"
    );
    assert!(!machine.desk_file("main").exists());
    assert!(!machine.dir.join("units/ahjo-desk-main.service").exists());

    // One put there by install and then replaced is theirs again: kept.
    std::fs::remove_file(&theirs).unwrap();
    let at = another_address();
    machine.succeeded(&machine.install_desk(&build, "main", &["--listen", &at]));
    std::fs::remove_file(&theirs).unwrap();
    write_script(&theirs, "#!/bin/sh\necho their desk\n");
    machine.succeeded(&machine.product(&build, &["uninstall", "desk", "main"]));
    assert_eq!(
        std::fs::read_to_string(&theirs).unwrap(),
        "#!/bin/sh\necho their desk\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_machine_that_uses_anothers_desk_runs_none_and_its_command_reaches_it() {
    let Some(tmux) = Server::start_in("ahjo-client") else {
        return;
    };
    let home = Machine::new(&tmux);
    let build = home.build("first");
    let at = another_address();
    home.succeeded(&home.install_desk(&build, "grove", &["--listen", &at]));

    let device = Machine::new(&tmux);
    let build = device.build("first");
    // Named after the instance its home serves.
    let installed = device.succeeded(&device.install_desk(&build, "", &["--home", &at]));
    assert_eq!(installed["instance"], "grove", "{installed}");
    let file = device.desk_file("grove");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        format!("[server]\nhome = \"{at}\"\n")
    );
    assert_eq!(
        std::fs::read_dir(device.dir.join("units")).unwrap().count(),
        0
    );
    assert!(
        !device.dir.join("systemd/calls").exists(),
        "systemd was asked"
    );
    assert!(!device.dir.join("home/.local/share/ahjo").exists());

    // Its command reaches the home's server from the file install wrote.
    let program = device.dir.join("root/bin/desk");
    let listed = device
        .command(&program)
        .args(["list", "--json"])
        .output()
        .unwrap();
    assert!(
        listed.status.success(),
        "{}",
        String::from_utf8_lossy(&listed.stderr)
    );
    let rows = device.installed_list(&build);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["address"], at.as_str());
    assert_eq!(rows[0]["health"], "ok");
    assert_eq!(rows[0]["home"], true);

    // Another name than the home's is refused, and so is serving it here too.
    let wrong = device.install_desk(&build, "main", &["--home", &at]);
    let error: Value = serde_json::from_slice(&wrong.stderr).unwrap();
    assert_eq!(error["error"]["code"], "wrong_instance", "{error}");
    assert!(!device.desk_file("main").exists());

    // Removing it takes the command away and touches nothing at the home.
    device.succeeded(&device.product(&build, &["uninstall", "desk", "grove"]));
    assert!(!program.exists());
    assert_eq!(health(&at).await["instance"], "grove");
}
