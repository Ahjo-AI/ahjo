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
use ahjo_testkit::warden::Warden;
use fake_systemd::{FAKE_SYSTEMCTL, own_address, warden};

/// `journalctl --user --unit <unit> ...`: the output the fake systemd kept
/// of that unit's processes.
const FAKE_JOURNALCTL: &str = r#"#!/bin/sh
while [ $# -gt 0 ]; do
  [ "$1" = --unit ] && { cat "$FAKE_SYSTEMD/$2.log" 2>/dev/null; exit 0; }
  shift
done
"#;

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

/// When the test made its first machine.
fn begun() -> std::time::Instant {
    static BEGUN: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    *BEGUN.get_or_init(std::time::Instant::now)
}

/// One machine's worth of scratch: the fake systemd, the unit folder, the
/// install root, HOME and the config. Every process it runs is stopped,
/// and its folder removed, when it drops or its test dies ([`warden`]).
struct Machine {
    dir: PathBuf,
    listen: SocketAddr,
    _warden: Warden,
}

impl Machine {
    fn new(tmux: &Server) -> Machine {
        begun();
        let dir = fresh_dir("ahjo-install");
        for sub in [
            "fakebin", "systemd", "units", "home", "xdg", "builds", "releases",
        ] {
            std::fs::create_dir(dir.join(sub)).unwrap();
        }
        write_script(&dir.join("fakebin/systemctl"), FAKE_SYSTEMCTL);
        write_script(&dir.join("fakebin/curl"), FAKE_CURL);
        write_script(&dir.join("fakebin/journalctl"), FAKE_JOURNALCTL);
        write_script(&dir.join("fakebin/tailscale"), FAKE_TAILSCALE);
        // Lingering on, as the node's install.sh asks for outside WSL.
        write_script(&dir.join("fakebin/loginctl"), "#!/bin/sh\necho yes\n");
        std::fs::write(
            dir.join("config.toml"),
            format!(
                "[node]\ndevice = \"install-test\"\n[terminals]\nsocket = {:?}\n",
                tmux.socket_path()
            ),
        )
        .unwrap();
        Machine {
            _warden: warden(&dir),
            dir,
            listen: own_address(),
        }
    }

    /// A build of ahjo at `builds/<name>/ahjo`: this one, as a hard link
    /// where it can be, so a test does not write its 200 MB again for each
    /// (ahjo-kulj). Nothing may write into it: `deployable` and
    /// `carrying_line` make builds of their own to change.
    fn build(&self, name: &str) -> PathBuf {
        let dir = self.dir.join("builds").join(name);
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("ahjo");
        if std::fs::hard_link(AHJO, &path).is_ok() {
            return path;
        }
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

    /// The node's apps folder: `ahjo/apps` in its `XDG_DATA_HOME`.
    fn apps(&self) -> PathBuf {
        self.dir.join("home/.local/share/ahjo/apps")
    }

    /// `name` in the Linux build this node hands out.
    fn handed_out(&self, name: &str) -> PathBuf {
        self.apps()
            .join(format!("linux/{}/{name}", ahjo_node_kit::VERSION))
    }

    fn unit_file(&self) -> PathBuf {
        self.dir.join(format!("units/{UNIT}.service"))
    }

    /// Runs `ahjo <verb> --json` from `build` with the scratch flags. Each
    /// run is said on stderr with when it began, so a test nextest stops
    /// says what it waited for.
    fn ahjo(&self, build: &Path, verb: &str, extra: &[&str]) -> Output {
        eprintln!(
            "{:.1?} into the test: {} {verb} {}",
            begun().elapsed(),
            build.display(),
            extra.join(" ")
        );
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
            .env_remove("AHJO_DESK_CONFIG")
            .env_remove("AHJO_BRAIN_CONFIG")
            .env_remove("AHJO_SWARM_CONFIG")
            .env("FAKE_SYSTEMD", self.dir.join("systemd"))
            .env("FAKE_SYSTEMD_UNITS", self.dir.join("units"))
            .env("FAKE_RELEASES", self.dir.join("releases"))
            .env("FAKE_PEERS", self.dir.join("peers"));
        command
    }

    fn install(&self, build: &Path) -> Output {
        self.install_with(build, &[])
    }

    /// `ahjo install` with the scratch flags and `extra`.
    fn install_with(&self, build: &Path, extra: &[&str]) -> Output {
        let root = self.dir.join("root");
        let config = self.dir.join("config.toml");
        let listen = self.listen();
        let mut args = vec![
            "--root",
            root.to_str().unwrap(),
            "--listen",
            &listen,
            "--config",
            config.to_str().unwrap(),
        ];
        args.extend(extra);
        self.ahjo(build, "install", &args)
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

/// Where `a_test_killed_outright_leaves_nothing_of_its_machine_running`
/// has its stand-in say which machine it made.
const ABANDON: &str = "AHJO_INSTALL_TEST_ABANDON";

/// The processes whose environment names `dir`: what a scratch machine
/// runs, and only that.
fn running_in(dir: &Path) -> Vec<u32> {
    let needle = format!("={}/", dir.display());
    let needle = needle.as_bytes();
    let mut found = Vec::new();
    for entry in std::fs::read_dir("/proc").unwrap().flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse().ok()) else {
            continue;
        };
        let environ = std::fs::read(entry.path().join("environ")).unwrap_or_default();
        if environ
            .split(|b| *b == 0)
            .any(|var| var.windows(needle.len()).any(|at| at == needle))
        {
            found.push(pid);
        }
    }
    found
}

/// A test nextest stops on its timeout, or a cancelled run kills, drops
/// nothing: its process group gets SIGTERM, then SIGKILL. The node the
/// fake systemd started apart from it, another unit and that unit's own
/// child still stop, and the machine's folder goes, so nothing holds the
/// run's heavy reservation (ahjo-j33e, ahjo-zr35).
#[test]
fn a_test_killed_outright_leaves_nothing_of_its_machine_running() {
    use std::os::unix::process::CommandExt;
    if Server::start().is_none() {
        return;
    }
    let said = fresh_dir("ahjo-abandon").join("said");
    let mut test = Command::new(std::env::current_exe().unwrap())
        .args([
            "a_machine_whose_test_is_killed",
            "--exact",
            "--ignored",
            "--nocapture",
        ])
        .env(ABANDON, &said)
        .stdout(std::process::Stdio::null())
        .process_group(0)
        .spawn()
        .unwrap();
    let deadline =
        std::time::Instant::now() + ahjo_testkit::timeout(std::time::Duration::from_secs(60));
    let dir = loop {
        if let Some(dir) = std::fs::read_to_string(&said)
            .ok()
            .and_then(|t| t.strip_suffix('\n').map(PathBuf::from))
        {
            break dir;
        }
        assert!(
            std::time::Instant::now() < deadline && test.try_wait().unwrap().is_none(),
            "the stand-in never installed its machine"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    // The node, the shell of the other unit and that shell's child.
    let running = running_in(&dir);
    assert!(running.len() >= 3, "{running:?}");
    let killed = Command::new("kill")
        .args(["-KILL", "--", &format!("-{}", test.id())])
        .status()
        .unwrap();
    assert!(killed.success());
    test.wait().unwrap();
    loop {
        let left = running_in(&dir);
        if left.is_empty() && !dir.exists() {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{left:?} or {} outlived their killed test",
            dir.display()
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    std::fs::remove_dir_all(said.parent().unwrap()).unwrap();
}

/// The stand-in for a killed test: run only by the test above. It installs
/// a node, starts a unit whose process starts a child of its own, says
/// where its machine is and waits to be killed.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "run by a_test_killed_outright_leaves_nothing_of_its_machine_running"]
async fn a_machine_whose_test_is_killed() {
    let Some(said) = std::env::var_os(ABANDON) else {
        return;
    };
    let tmux = Server::start_in("ahjo-abandoned").unwrap();
    let machine = Machine::new(&tmux);
    machine.succeeded(&machine.install(&machine.build("first")));
    std::fs::write(
        machine.dir.join("units/ahjo-abandoned.service"),
        "[Service]\nExecStart=/bin/sh -c 'sleep 600 & wait'\n",
    )
    .unwrap();
    let started = machine
        .command(&machine.dir.join("fakebin/systemctl"))
        .args(["--user", "start", "ahjo-abandoned.service"])
        .status()
        .unwrap();
    assert!(started.success());
    eventually("the unit's child runs", || {
        (running_in(&machine.dir).len() >= 3).then_some(())
    })
    .await;
    let said = PathBuf::from(said);
    std::fs::write(
        said.with_extension("part"),
        format!("{}\n", machine.dir.display()),
    )
    .unwrap();
    std::fs::rename(said.with_extension("part"), &said).unwrap();
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
    }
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
    assert!(same_bytes(&machine.installed(), &second));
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
    machine.succeeded(&machine.install(&machine.build("installed")));
    // The build in place starts slowly the next time, as on a loaded
    // machine: slower than the --timeout the upgrade below is given
    // (ahjo-nryz). Its process stays the unit's, and runs from beside the
    // installed one, so it hands out the Linux build from there.
    let slow = machine.dir.join("builds/slow");
    std::fs::create_dir(&slow).unwrap();
    let slow = slow.join("ahjo");
    let real = machine.installed().with_file_name("slow-ahjo");
    assert!(
        Command::new("cp")
            .arg(AHJO)
            .arg(&real)
            .status()
            .unwrap()
            .success()
    );
    let started = machine.dir.join("slow-started");
    write_script(
        &slow,
        format!(
            "#!/bin/sh\ncase \"$1\" in serve) [ -e '{s}' ] && sleep 5; touch '{s}' ;; esac\nexec '{r}' \"$@\"\n",
            s = started.display(),
            r = real.display()
        ),
    );
    machine.succeeded(&machine.ahjo(&first, "upgrade", &["--from", slow.to_str().unwrap()]));
    send(&machine, "alpha", "echo kept-$((6*7))").await;
    shows(&machine, "alpha", "kept-42").await;
    let handed_out = get(&machine.listen(), "/apps/linux");
    assert_eq!(handed_out.0, 200);
    // What it hands out is the installed program's own file (ahjo-pwj6).
    assert!(one_file(&machine.handed_out("ahjo"), &machine.installed()));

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
    // The broken build is given up on once systemd has it stopped, not
    // after the timeout; the slow one put back is waited for longer.
    assert!(
        message.contains("no healthy node")
            && message.contains("is inactive and not starting again"),
        "{message}"
    );

    // The previous build is back, serving, with the session.
    assert!(same_bytes(&machine.installed(), &slow));
    let health = health(&machine.listen()).await;
    assert_eq!(health["status"], "ok");
    shows(&machine, "alpha", "kept-42").await;
    // The machines that follow it were never offered the broken build:
    // the build it hands out still has the bytes its manifest names, those
    // of the build put back, though the upgrade replaced the file it was
    // linked to.
    assert_eq!(get(&machine.listen(), "/apps/linux"), handed_out);
    let manifest: Value = serde_json::from_slice(&handed_out.1).unwrap();
    assert_eq!(manifest["files"][0]["name"], "ahjo", "{manifest}");
    assert_eq!(manifest["files"][0]["sha256"], digest(&slow), "{manifest}");
    assert_eq!(digest(&machine.handed_out("ahjo")), digest(&slow));
}

/// A build that answers but closes an area the build before it had open is
/// put back like one that does not start (ahjo-sbb7).
#[tokio::test(flavor = "multi_thread")]
async fn a_build_that_closes_an_area_is_rolled_back() {
    let Some(tmux) = Server::start_in("ahjo-closing-build") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let first = machine.build("first");
    machine.succeeded(&machine.install(&first));
    let closing = machine.dir.join("builds/closing");
    std::fs::create_dir(&closing).unwrap();
    let closing = closing.join("ahjo");
    // Beside the installed one, so it hands out the Linux build from there.
    let real = machine.installed().with_file_name("real-ahjo");
    std::fs::copy(AHJO, &real).unwrap();
    write_script(
        &closing,
        format!(
            "#!/bin/sh\ncase \"$1\" in serve) rm -rf '{a}'; echo > '{a}' ;; esac\nexec '{r}' \"$@\"\n",
            a = machine.dir.join("xdg/ahjo/agents").display(),
            r = real.display()
        ),
    );
    let out = machine.ahjo(
        &first,
        "upgrade",
        &["--from", closing.to_str().unwrap(), "--timeout", "20"],
    );
    let error = machine.refused(&out, "upgrade_failed").to_string();
    assert!(error.contains("it closed the area harness"), "{error}");
    assert!(same_bytes(&machine.installed(), &first));
}

/// Install, and an upgrade of a node that had the area closed before, hold
/// and name each closed area with why (ahjo-sbb7).
#[tokio::test(flavor = "multi_thread")]
async fn install_and_upgrade_name_the_areas_the_node_closed() {
    let Some(tmux) = Server::start_in("ahjo-closed-areas") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let config = machine.dir.join("xdg/ahjo");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("agents"), "").unwrap();
    let first = machine.build("first");
    let installed = machine.succeeded(&machine.install(&first));
    let second = machine.build("second");
    let upgraded = machine.succeeded(&machine.ahjo(
        &first,
        "upgrade",
        &[
            "--from",
            second.to_str().unwrap(),
            "--timeout",
            HEALTHY_WITHIN,
        ],
    ));
    for (said, too) in [(&installed, false), (&upgraded, true)] {
        let said = said["summary"].as_str().unwrap();
        assert!(said.contains("without the area harness"), "{said}");
        assert!(
            said.contains("`agents` in the node's folder is not a folder"),
            "{said}"
        );
        assert_eq!(
            said.contains("closed before the upgrade too"),
            too,
            "{said}"
        );
        assert!(!said.contains(config.to_str().unwrap()), "{said}");
    }
}

/// A node that crashes as it starts is restarted by systemd, which says
/// `activating` until then: that is waited for, not taken for a node that
/// has stopped (ahjo-nryz).
#[tokio::test(flavor = "multi_thread")]
async fn a_node_systemd_restarts_after_a_crash_is_waited_for() {
    let Some(tmux) = Server::start_in("ahjo-crash-once") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let first = machine.build("first");
    machine.succeeded(&machine.install(&machine.build("installed")));
    let service = format!("{UNIT}.service");
    std::fs::write(machine.dir.join(format!("systemd/{service}.restarts")), "").unwrap();
    // Its first serve crashes; the restart runs the real build, from
    // beside the installed one so it hands out the Linux build from there.
    let once = machine.dir.join("builds/once");
    std::fs::create_dir(&once).unwrap();
    let once = once.join("ahjo");
    let real = machine.installed().with_file_name("real-ahjo");
    assert!(
        Command::new("cp")
            .arg(AHJO)
            .arg(&real)
            .status()
            .unwrap()
            .success()
    );
    let crashed = machine.dir.join("crashed");
    write_script(
        &once,
        format!(
            "#!/bin/sh\ncase \"$1\" in serve) [ -e '{c}' ] || {{ touch '{c}'; exit 3; }} ;; esac\nexec '{r}' \"$@\"\n",
            c = crashed.display(),
            r = real.display()
        ),
    );
    let upgraded = machine.succeeded(&machine.ahjo(
        &first,
        "upgrade",
        &["--from", once.to_str().unwrap(), "--timeout", "20"],
    ));
    assert_eq!(upgraded["changed"], true, "{upgraded}");
    assert!(crashed.exists(), "the new build never crashed");
    assert!(same_bytes(&machine.installed(), &once));
    assert_eq!(health(&machine.listen()).await["status"], "ok");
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
    // The node keeps the apps it hands out where install puts them.
    environment.push((
        "XDG_DATA_HOME".into(),
        machine.dir.join("home/.local/share").display().to_string(),
    ));
    let expected = Unit {
        binary: machine.installed(),
        listen: machine.listen(),
        config: Some(machine.dir.join("config.toml")),
        environment,
    };
    assert_eq!(unit, expected.render());
    let service = format!("{UNIT}.service");
    // Then, while the node comes up, install only asks systemd how it is.
    let calls = machine.calls();
    assert_eq!(
        calls[..4],
        [
            format!("--user is-active {service}"),
            "--user daemon-reload".into(),
            format!("--user enable --quiet {service}"),
            format!("--user start {service}"),
        ]
    );
    let asks = |call: &String| {
        *call == format!("--user is-active {service}")
            || *call == format!("--user show --property=MainPID --value {service}")
    };
    assert!(calls[4..].iter().all(asks), "{calls:?}");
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
    let second = &machine.calls()[calls.len()..];
    assert_eq!(
        second[..2],
        [
            format!("--user is-active {service}"),
            format!("--user enable --quiet {service}"),
        ]
    );
    assert!(second[2..].iter().all(asks), "{second:?}");

    // A different build is an upgrade's job, not install's.
    let other = machine.dir.join("builds/other-ahjo");
    let changed = Command::new("sh")
        .args(["-c", r#"cp "$1" "$2" && printf '\0' >> "$2""#, "sh", AHJO])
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
    // Answering, not only listening: a busy machine may take a while.
    health(&machine.listen()).await;

    let out = machine.install_with(&first, &["--timeout", "3"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let error: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(error["error"]["code"], "install_unhealthy", "{error}");
    let message = error["error"]["message"].as_str().unwrap();
    assert!(
        message.contains(&format!("process {}", squatter.0.id())),
        "{message}"
    );
}

/// A server on `listen` that answers every request as a node's health, this
/// test's process, `after` it was asked.
fn slow_node(listen: SocketAddr, after: std::time::Duration) {
    use std::io::{Read, Write};
    let listener = TcpListener::bind(listen).unwrap();
    let body = serde_json::json!({
        "status": "ok", "version": ahjo_node_kit::VERSION, "pid": std::process::id(),
    })
    .to_string();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let (mut stream, body) = (stream.unwrap(), body.clone());
            std::thread::spawn(move || {
                let _ = stream.read(&mut [0; 4096]);
                std::thread::sleep(after);
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
            });
        }
    });
}

/// Another node on the port that takes longer than one ask to answer, every
/// time, is still named: its late answer counts (ahjo-u56g).
#[tokio::test(flavor = "multi_thread")]
async fn install_names_another_node_on_its_port_however_slowly_it_answers() {
    let Some(tmux) = Server::start_in("ahjo-slow-squatter") else {
        return;
    };
    let machine = Machine::new(&tmux);
    slow_node(machine.listen, std::time::Duration::from_millis(2500));
    let out = machine.install_with(&machine.build("first"), &["--timeout", "3"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let error: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(error["error"]["code"], "install_unhealthy", "{error}");
    let message = error["error"]["message"].as_str().unwrap();
    assert!(
        message.contains(&format!("process {}", std::process::id())),
        "{message}"
    );
}

/// Install, upgrade and uninstall of Swarm take turns: while one holds the
/// machine, another changes nothing and says so (ahjo-03oo, ahjo-d5je).
#[tokio::test(flavor = "multi_thread")]
async fn install_and_uninstall_change_nothing_while_an_upgrade_runs() {
    let Some(tmux) = Server::start_in("ahjo-install-busy") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let first = machine.build("first");
    let settings = machine.dir.join("xdg/ahjo");
    std::fs::create_dir_all(&settings).unwrap();
    let running = std::fs::File::create(settings.join("follow.lock")).unwrap();
    running.lock().unwrap();
    let out = machine.install(&first);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let error: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(error["error"]["code"], "upgrade_busy", "{error}");
    assert!(!machine.installed().exists());
    assert!(!machine.unit_file().exists());
    // A product's program is one an upgrade changes too.
    let desk = machine.install_desk(&first, "grove", &[]);
    machine.refused(&desk, "upgrade_busy");
    assert!(!machine.desk_file("grove").exists());
    let gone = machine.product(&first, &["uninstall", "desk", "grove"]);
    machine.refused(&gone, "upgrade_busy");
    drop(running);
    machine.succeeded(&machine.install(&first));
    let node = machine.node_pid();

    let running = std::fs::File::create(settings.join("follow.lock")).unwrap();
    running.lock().unwrap();
    machine.refused(&machine.ahjo(&first, "uninstall", &[]), "upgrade_busy");
    assert!(machine.unit_file().exists());
    assert!(machine.installed().exists());
    assert!(node.is_some() && machine.node_pid() == node);
    drop(running);
    machine.succeeded(&machine.ahjo(&first, "uninstall", &[]));
    assert!(!machine.unit_file().exists());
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
    // The build it handed out goes with it.
    assert_eq!(
        gone["removed"],
        serde_json::json!([
            machine.installed(),
            machine.apps(),
            machine.apps().parent().unwrap()
        ]),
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
    let apps = machine.apps().join("windows");
    let stale = apps.join("0.0.0+0000000");
    std::fs::create_dir_all(&stale).unwrap();
    std::fs::write(stale.join("manifest.json"), "{}").unwrap();
    // [node] apps may name a folder that holds more than Ahjo's builds.
    let theirs = apps.join("theirs");
    std::fs::create_dir(&theirs).unwrap();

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
    assert!(same_bytes(&machine.installed(), &first));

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
    assert!(theirs.is_dir(), "a folder that is not Ahjo's was removed");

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
    // And opens the Desk app on the desk here, main where there are more.
    assert!(script.contains("$desk = ''"), "{script}");
    let desks = machine.desk_file("main").parent().unwrap().to_owned();
    std::fs::create_dir_all(&desks).unwrap();
    for (name, port) in [("main", 7391), ("other", 7392)] {
        let text = format!("[server]\ndata = \"/nowhere/{name}\"\nlisten = \"127.0.0.1:{port}\"\n");
        std::fs::write(machine.desk_file(name), text).unwrap();
        let script = String::from_utf8(get(&listen, "/install.ps1").1).unwrap();
        assert!(
            script.contains("$desk = 'http://127.0.0.1:7391'"),
            "{script}"
        );
    }
    std::fs::remove_dir_all(&desks).unwrap();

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

    // Uninstall takes them away with the build, and what is not Ahjo's stays.
    machine.succeeded(&machine.ahjo(&machine.installed(), "uninstall", &[]));
    let left: Vec<_> = std::fs::read_dir(&apps).unwrap().collect();
    assert!(left.len() == 1 && theirs.is_dir(), "{left:?}");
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
    // The unit's own node cannot listen and exits; systemd starts it again
    // (Restart=on-failure), so install waits on and hears the silence,
    // however soon the first one exits.
    std::fs::write(
        machine.dir.join(format!("systemd/{UNIT}.service.restarts")),
        "",
    )
    .unwrap();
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

/// The SHA-256 of the file at `path`, read a piece at a time: a build is
/// some 200 MB, and a test holds no copy of one.
fn digest(path: &Path) -> String {
    use sha2::Digest;
    let mut file =
        std::fs::File::open(path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
    let mut hasher = sha2::Sha256::new();
    std::io::copy(&mut file, &mut hasher).unwrap();
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Whether `a` and `b` are one file: hard links to the same bytes.
fn one_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
        _ => false,
    }
}

/// Whether the files at `a` and `b` hold the same bytes, read a piece at a
/// time; false when either cannot be read.
fn same_bytes(a: &Path, b: &Path) -> bool {
    use std::io::Read;
    let (Ok(mut a), Ok(mut b)) = (std::fs::File::open(a), std::fs::File::open(b)) else {
        return false;
    };
    let lengths = (a.metadata().map(|m| m.len()), b.metadata().map(|m| m.len()));
    if !matches!(lengths, (Ok(x), Ok(y)) if x == y) {
        return false;
    }
    let (mut left, mut right) = (vec![0; 1 << 20], vec![0; 1 << 20]);
    loop {
        let Ok(read) = a.read(&mut left) else {
            return false;
        };
        if read == 0 {
            return b.read(&mut right).is_ok_and(|n| n == 0);
        }
        if b.read_exact(&mut right[..read]).is_err() || left[..read] != right[..read] {
            return false;
        }
    }
}

/// Where the build at `path` holds the compiled-in key line, read a piece
/// at a time: each piece goes on from the last one's end less a key's
/// length but one, so a key across two pieces is found.
fn key_slots(path: &Path) -> Vec<u64> {
    use std::io::Read;
    let slot = compiled_key().as_bytes();
    let mut file = std::fs::File::open(path).unwrap();
    let (mut piece, mut kept, mut start) = (vec![0; 1 << 20], 0, 0u64);
    let mut found = Vec::new();
    loop {
        let read = file.read(&mut piece[kept..]).unwrap();
        if read == 0 {
            break;
        }
        let held = kept + read;
        for at in memchr::memmem::find_iter(&piece[..held], slot) {
            found.push(start + at as u64);
        }
        kept = held.min(slot.len() - 1);
        piece.copy_within(held - kept..held, 0);
        start += (held - kept) as u64;
    }
    assert!(
        !found.is_empty(),
        "the compiled-in key is not in {}",
        path.display()
    );
    found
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

    /// This build with `key` written over its compiled-in key line. The
    /// build is copied and the key written in by children, so no fork of
    /// this process holds the executable open for writing, and this
    /// process never holds the build whole: a copy held in memory by each
    /// test at once is what stalled them on a busy machine (ahjo-zr35).
    fn carrying_line(&self, name: &str, key: &str) -> PathBuf {
        let slot = compiled_key();
        assert_eq!(slot.len(), key.len(), "release-key.pub holds a key line");
        let dir = self.dir.join("builds").join(name);
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("ahjo");
        let copied = Command::new("cp").arg(AHJO).arg(&path).status().unwrap();
        assert!(copied.success(), "copying {}", path.display());
        for at in key_slots(&path) {
            let mut dd = Command::new("dd")
                .arg(format!("of={}", path.display()))
                .args(["bs=1", &format!("seek={at}"), "conv=notrunc", "status=none"])
                .stdin(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            use std::io::Write;
            dd.stdin.take().unwrap().write_all(key.as_bytes()).unwrap();
            assert!(
                dd.wait().unwrap().success(),
                "writing the key into {}",
                path.display()
            );
        }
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
        self.publish_with(version, signer, ahjo, app, &[])
    }

    /// [`Machine::publish`], carrying `programs` too, by name.
    fn publish_with(
        &self,
        version: &str,
        signer: &minisign::KeyPair,
        ahjo: &Path,
        app: &[u8],
        programs: &[(&str, &Path)],
    ) -> PathBuf {
        let dir = self.dir.join(format!("releases/download/v{version}"));
        std::fs::create_dir_all(&dir).unwrap();
        let top = format!("ahjo-{version}-{}-linux", std::env::consts::ARCH);
        let archive = format!("{top}.tar.gz");
        // Written to its file as it is made, and hashed from there: a
        // test holds no copy of a build.
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
            std::fs::File::create(dir.join(&archive)).unwrap(),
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
        for (name, program) in programs {
            tar.append_path_with_name(program, format!("{top}/{name}"))
                .unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap();
        std::fs::write(dir.join("install.sh"), "#!/bin/sh\n").unwrap();
        let sums = format!(
            "{}  {archive}\n{}  install.sh\n",
            digest(&dir.join(&archive)),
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
    ///
    /// The installed build is told by its file, not read whole: an upgrade
    /// puts a build in place by renaming a new file over it (`place`), so
    /// one that was replaced is another file, and one written in place has
    /// another length or time.
    ///
    /// Asking systemd how a unit does changes nothing, and an upgrade's report
    /// asks when the node is slow to answer, so only the other calls count.
    fn state(&self) -> (Vec<u64>, Option<u32>, Vec<String>, Vec<String>) {
        use std::os::unix::fs::MetadataExt;
        let mut files: Vec<String> = std::fs::read_dir(self.installed().parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        files.sort();
        let build = std::fs::metadata(self.installed()).unwrap();
        let mut changes = self.calls();
        changes.retain(|call| {
            let asks = ["--user is-active ", "--user show "];
            !asks.iter().any(|ask| call.starts_with(ask))
        });
        (
            vec![
                build.dev(),
                build.ino(),
                build.len(),
                build.mtime() as u64,
                build.mtime_nsec() as u64,
            ],
            self.node_pid(),
            changes,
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

    assert!(same_bytes(&machine.installed(), &shipped));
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
    assert!(same_bytes(&machine.installed(), &shipped));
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

    assert!(same_bytes(&machine.installed(), &client));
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
    assert!(same_bytes(&machine.installed(), &with_new_key));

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

/// The `desk` program of this build, beside `ahjo`.
fn desk_program() -> PathBuf {
    built_beside_ahjo("desk")
}

/// `name`, `desk` or `lamps`, built beside `ahjo` once per test run: one
/// left from an earlier run may be another commit's, which says another
/// version. nextest runs each test in a process of its own, so the first
/// test of the run that asks builds both and the others wait for it on a
/// lock: a cargo build in every test waited in turn on cargo's own lock,
/// 16 to 28 s of a test on a busy machine (ahjo-yjvp). Outside nextest,
/// which names the run, each process builds them once.
fn built_beside_ahjo(name: &str) -> PathBuf {
    static BUILT: std::sync::Once = std::sync::Once::new();
    let dir = Path::new(AHJO).parent().unwrap();
    BUILT.call_once(|| {
        let run = std::env::var("NEXTEST_RUN_ID").ok();
        let lock = std::fs::File::create(dir.join("install-tests.lock")).unwrap();
        lock.lock().unwrap();
        let stamp = dir.join("install-tests.built");
        if run.is_none() || std::fs::read_to_string(&stamp).ok() != run {
            let built = Command::new(env!("CARGO"))
                .args(["build", "-p", "desk", "--bin", "desk"])
                .args(["-p", "ahjo-testkit", "--bin", "lamps", "--target-dir"])
                .arg(dir.parent().unwrap())
                .status()
                .unwrap();
            assert!(built.success(), "building desk and lamps");
            if let Some(run) = &run {
                std::fs::write(&stamp, run).unwrap();
            }
        }
    });
    dir.join(name)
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
        // Linked beside nothing: another test run may have built the app
        // beside the program itself, and install would take it along.
        let alone = self.dir.join("desk-program");
        std::fs::create_dir_all(&alone).unwrap();
        let desk = alone.join("desk");
        if !desk.exists() && std::fs::hard_link(desk_program(), &desk).is_err() {
            let copied = Command::new("cp").arg(desk_program()).arg(&desk).status();
            assert!(copied.unwrap().success());
        }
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
    assert!(same_bytes(&program, &desk_program()));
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

impl Machine {
    /// `builds/<name>/` as a release's archive is laid out for Desk: an
    /// `ahjo` and an `ahjo-desk` that say `name` in their bytes, and `desk`.
    /// Answers its `ahjo`.
    fn desk_build(&self, name: &str) -> PathBuf {
        let dir = self.dir.join("builds").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        for (from, to) in [(PathBuf::from(AHJO), "ahjo"), (desk_program(), "desk")] {
            let copied = Command::new("cp").arg(from).arg(dir.join(to)).status();
            assert!(copied.unwrap().success());
        }
        // A program runs the same with more bytes after its end.
        let ahjo = dir.join("ahjo");
        let more = format!("printf {name} >> '{}'", ahjo.display());
        assert!(
            Command::new("sh")
                .args(["-c", &more])
                .status()
                .unwrap()
                .success()
        );
        write_script(
            &dir.join("ahjo-desk"),
            format!("#!/bin/sh\necho the app of {name}\n"),
        );
        ahjo
    }

    /// `ahjo install desk main` from a [`Machine::desk_build`].
    fn install_desk_build(&self, build: &Path, extra: &[&str]) -> Output {
        let root = self.dir.join("root");
        let mut args = vec!["install", "desk", "main", "--root", root.to_str().unwrap()];
        args.extend(["--timeout", HEALTHY_WITHIN]);
        args.extend(extra);
        self.product(build, &args)
    }

    fn placed(&self, name: &str) -> PathBuf {
        self.dir.join("root/bin").join(name)
    }

    /// Whether `ahjo`, `desk` and `ahjo-desk` in place are those of the
    /// build whose `ahjo` is `build`.
    fn has_all_of(&self, build: &Path) -> [bool; 3] {
        ["ahjo", "desk", "ahjo-desk"]
            .map(|name| same_bytes(&self.placed(name), &build.with_file_name(name)))
    }

    fn desk_app_settings(&self) -> Value {
        let text = std::fs::read_to_string(self.dir.join("xdg/ahjo/desk.json"));
        serde_json::from_str(&text.unwrap()).unwrap()
    }
}

/// On a machine without Swarm, Desk's install brings the app, which opens
/// it, and `ahjo`; an upgrade replaces all three together or none; and the
/// uninstall leaves nothing of them.
#[tokio::test(flavor = "multi_thread")]
async fn desk_alone_brings_its_app_and_ahjo_and_takes_them_away() {
    let Some(tmux) = Server::start_in("ahjo-desk-alone") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let first = machine.desk_build("first");
    let at = another_address();
    let url = format!("http://{at}");
    // What the app already keeps there stays.
    let settings = machine.dir.join("xdg/ahjo/desk.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::fs::write(&settings, "{\"sound\": false, \"desks\": []}").unwrap();
    machine.succeeded(&machine.install_desk_build(&first, &["--listen", &at]));
    assert_eq!(machine.has_all_of(&first), [true; 3]);
    assert_eq!(
        machine.desk_app_settings(),
        serde_json::json!({ "sound": false, "desks": [{ "url": url }] })
    );
    let again = machine.succeeded(&machine.install_desk_build(&first, &[]));
    assert_eq!(again["changed"], false, "{again}");

    // The new server fails: the app and `ahjo` go back with it.
    let second = machine.desk_build("second");
    let fails = machine
        .dir
        .join("systemd/ahjo-desk-main.service.restart-fails");
    std::fs::write(&fails, "").unwrap();
    machine.refused(&machine.ahjo(&second, "upgrade", &[]), "upgrade_failed");
    std::fs::remove_file(&fails).unwrap();
    assert_eq!(machine.has_all_of(&first), [true; 3]);

    machine.succeeded(&machine.ahjo(&second, "upgrade", &[]));
    assert_eq!(machine.has_all_of(&second), [true; 3]);
    assert_eq!(health(&at).await["instance"], "main");

    // The installed `ahjo` itself takes everything away, itself too.
    let gone = machine.product(&machine.placed("ahjo"), &["uninstall", "desk", "main"]);
    machine.succeeded(&gone);
    for name in ["ahjo", "desk", "ahjo-desk"] {
        assert!(!machine.placed(name).exists(), "{name} is left");
    }
    assert_eq!(
        machine.desk_app_settings(),
        serde_json::json!({ "sound": false, "desks": [] })
    );
}

/// An upgrade brings the app to a Desk installed without one, and takes it
/// away again when it fails.
#[tokio::test(flavor = "multi_thread")]
async fn an_upgrade_that_adds_the_desk_app_takes_it_back_when_it_fails() {
    let Some(tmux) = Server::start_in("ahjo-desk-app-added") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let first = machine.desk_build("first");
    std::fs::remove_file(first.with_file_name("ahjo-desk")).unwrap();
    machine.succeeded(&machine.install_desk_build(&first, &["--listen", &another_address()]));
    let app = machine.placed("ahjo-desk");
    assert!(!app.exists());

    let second = machine.desk_build("second");
    let fails = machine
        .dir
        .join("systemd/ahjo-desk-main.service.restart-fails");
    std::fs::write(&fails, "").unwrap();
    machine.refused(&machine.ahjo(&second, "upgrade", &[]), "upgrade_failed");
    std::fs::remove_file(&fails).unwrap();
    assert!(!app.exists());
    assert!(same_bytes(&machine.placed("ahjo"), &first));

    machine.succeeded(&machine.ahjo(&second, "upgrade", &[]));
    assert_eq!(machine.has_all_of(&second), [true; 3]);
}

/// An app, an `ahjo` and desks of the user's own stay as they are through
/// install, upgrade and uninstall, and the install says so.
#[tokio::test(flavor = "multi_thread")]
async fn an_app_and_an_ahjo_of_the_users_own_stay() {
    let Some(tmux) = Server::start_in("ahjo-desk-app-theirs") else {
        return;
    };
    let machine = Machine::new(&tmux);
    std::fs::create_dir_all(machine.dir.join("root/bin")).unwrap();
    let theirs = "#!/bin/sh\necho theirs\n";
    for name in ["ahjo", "ahjo-desk"] {
        write_script(&machine.placed(name), theirs);
    }
    let settings = "{\"desks\": [{\"url\": \"http://elsewhere:7320\"}]}";
    std::fs::create_dir_all(machine.dir.join("xdg/ahjo")).unwrap();
    std::fs::write(machine.dir.join("xdg/ahjo/desk.json"), settings).unwrap();
    let stay = || {
        for name in ["ahjo", "ahjo-desk"] {
            let text = std::fs::read_to_string(machine.placed(name)).unwrap();
            assert_eq!(text, theirs, "{name}");
        }
        let kept = std::fs::read_to_string(machine.dir.join("xdg/ahjo/desk.json"));
        assert_eq!(kept.unwrap(), settings);
    };

    let first = machine.desk_build("first");
    let at = another_address();
    let done = machine.succeeded(&machine.install_desk_build(&first, &["--listen", &at]));
    let summary = done["summary"].as_str().unwrap();
    for name in ["ahjo", "ahjo-desk"] {
        let left = format!("Left {}: ", machine.placed(name).display());
        assert!(summary.contains(&left), "{summary}");
    }
    assert!(
        summary.contains(&format!("add http://{at} in")),
        "{summary}"
    );
    stay();
    let second = machine.desk_build("second");
    machine.succeeded(&machine.ahjo(&second, "upgrade", &[]));
    stay();
    machine.succeeded(&machine.product(&second, &["uninstall", "desk", "main"]));
    stay();
}

/// Where Swarm's node runs, `ahjo` is Swarm's: Desk's upgrade alone leaves
/// it, Swarm's uninstall leaves it to Desk, and Desk's takes it away. The
/// node hands the Desk app to the machines that follow it.
#[tokio::test(flavor = "multi_thread")]
async fn ahjo_is_swarms_while_its_node_is_here_and_desks_after() {
    let Some(tmux) = Server::start_in("ahjo-desk-and-swarm") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let first = machine.desk_build("first");
    // Desk came first, so `ahjo` was its own until Swarm's install.
    machine.succeeded(&machine.install_desk_build(&first, &["--listen", &another_address()]));
    let record = machine.dir.join("xdg/ahjo/installed-ahjo.json");
    assert!(record.exists());
    machine.succeeded(&machine.install(&first));
    assert!(!record.exists());
    assert!(same_bytes(
        &machine.handed_out("ahjo-desk"),
        &first.with_file_name("ahjo-desk")
    ));

    let second = machine.desk_build("second");
    let mut alone = machine.command(&second);
    alone.args(["upgrade", "desk", "--json", "--timeout", HEALTHY_WITHIN]);
    alone.arg("--unit-dir").arg(machine.dir.join("units"));
    machine.succeeded(&alone.output().unwrap());
    assert!(same_bytes(&machine.placed("ahjo"), &first));
    assert!(same_bytes(
        &machine.placed("ahjo-desk"),
        &second.with_file_name("ahjo-desk")
    ));

    // An app the upgrade finds as it should be is still handed out.
    let app = second.with_file_name("ahjo-desk");
    let third = machine.desk_build("third");
    std::fs::copy(&app, third.with_file_name("ahjo-desk")).unwrap();
    machine.succeeded(&machine.ahjo(&third, "upgrade", &[]));
    assert!(same_bytes(&machine.handed_out("ahjo-desk"), &app));

    machine.succeeded(&machine.ahjo(&second, "uninstall", &[]));
    assert!(same_bytes(&machine.placed("ahjo"), &third));
    machine.succeeded(&machine.product(&second, &["uninstall", "desk", "main"]));
    for name in ["ahjo", "desk", "ahjo-desk"] {
        assert!(!machine.placed(name).exists(), "{name} is left");
    }
}

/// With Desk and Brain and no node, the installed `ahjo` upgrades both and
/// itself from the build `--from` names, and nothing is left behind.
#[tokio::test(flavor = "multi_thread")]
async fn two_products_without_a_node_share_one_ahjo() {
    let Some(tmux) = Server::start_in("ahjo-two-products") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let first = machine.builds("first", None, 1);
    let changed = machine.desk_build("changed");
    let second = machine.builds("second", Some(&changed), 2);
    let brain_file = machine.dir.join("xdg/ahjo/brain/main.toml");
    std::fs::create_dir_all(brain_file.parent().unwrap()).unwrap();
    std::fs::write(&brain_file, "[lamps]\nroom = \"hall\"\n").unwrap();
    // The Brain in a folder of its own: `ahjo` stays the one beside Desk.
    let install = |product: &str, program: &Path, root: &str| {
        let (root, at) = (machine.dir.join(root), another_address());
        let mut args = vec!["install", product, "main", "--timeout", HEALTHY_WITHIN];
        args.extend(["--root", root.to_str().unwrap(), "--listen", &at]);
        args.extend(["--from", program.to_str().unwrap()]);
        machine.succeeded(&machine.product(&first.ahjo, &args));
    };
    install("desk", &first.desk, "root");
    install("brain", &first.brain, "root-2");
    assert!(!machine.dir.join("root-2/bin/ahjo").exists());

    let installed = machine.placed("ahjo");
    let from = ["--from", second.ahjo.to_str().unwrap()];
    let upgraded = machine.succeeded(&machine.ahjo(&installed, "upgrade", &from));
    assert_eq!(upgraded["products"].as_array().unwrap().len(), 2);
    let summary = upgraded["summary"].as_str().unwrap();
    assert!(!summary.contains("not all removed"), "{summary}");
    assert!(same_bytes(&installed, &second.ahjo));
    assert_eq!(machine.leftovers(), Vec::<String>::new());

    machine.succeeded(&machine.product(&installed, &["uninstall", "desk", "main"]));
    assert!(installed.exists(), "Brain still needs it");
    machine.succeeded(&machine.product(&installed, &["uninstall", "brain", "main"]));
    assert!(!installed.exists());
}

/// The files of `brain-model` in a build and in place (`install/model.rs`).
const MODEL: &[&str] = &[
    "model.onnx",
    "tokenizer.json",
    "libonnxruntime.so",
    "model-LICENSE",
    "onnxruntime-LICENSE",
    "onnxruntime-ThirdPartyNotices.txt",
];

impl Machine {
    /// As [`Machine::builds`], with the Brain app and a made-up model, whose
    /// files each say `name`.
    fn brain_build(&self, name: &str, release: u8) -> Builds {
        let builds = self.builds(name, None, release);
        let dir = builds.brain.parent().unwrap();
        write_script(&dir.join("ahjo-brain"), format!("#!/bin/sh\necho {name}\n"));
        std::fs::create_dir_all(dir.join("brain-model")).unwrap();
        for file in MODEL {
            std::fs::write(dir.join("brain-model").join(file), name).unwrap();
        }
        builds
    }

    fn install_brain_build(&self, build: &Builds, extra: &[&str]) -> Output {
        // What lamps, standing in for the Brain, reads.
        let file = self.dir.join("xdg/ahjo/brain/main.toml");
        if !file.exists() {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, "[lamps]\nroom = \"hall\"\n").unwrap();
        }
        let root = self.dir.join("root");
        let mut args = vec!["install", "brain", "main", "--timeout", HEALTHY_WITHIN];
        args.extend(["--root", root.to_str().unwrap()]);
        args.extend(extra);
        self.product(&build.ahjo, &args)
    }

    fn model(&self) -> PathBuf {
        self.dir.join("home/.local/share/ahjo/brain-model")
    }

    /// What each file of the model in place says, by name; empty when there
    /// is no folder.
    fn model_says(&self) -> Vec<(String, String)> {
        let Ok(entries) = std::fs::read_dir(self.model()) else {
            return Vec::new();
        };
        let mut all: Vec<_> = (entries.map(|entry| entry.unwrap()))
            .map(|entry| {
                let name = entry.file_name().into_string().unwrap();
                (name, std::fs::read_to_string(entry.path()).unwrap())
            })
            .collect();
        all.sort();
        all
    }

    fn brain_app_settings(&self) -> Value {
        let text = std::fs::read_to_string(self.dir.join("xdg/ahjo/brain.json"));
        serde_json::from_str(&text.unwrap()).unwrap()
    }
}

/// A model whose every file says `word`.
fn model_of(word: &str) -> Vec<(String, String)> {
    let mut all: Vec<_> = (MODEL.iter())
        .map(|file| ((*file).to_owned(), word.to_owned()))
        .collect();
    all.sort();
    all
}

/// Brain alone: its install brings the app, told where the server is, and
/// what it searches by meaning with; an upgrade replaces all of them or
/// none; and the uninstall leaves nothing of them.
#[tokio::test(flavor = "multi_thread")]
async fn brain_alone_brings_its_app_and_model_and_takes_them_away() {
    let Some(tmux) = Server::start_in("ahjo-brain-alone") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let first = machine.brain_build("first", 1);
    let at = another_address();
    let url = format!("http://{at}");
    std::fs::create_dir_all(machine.dir.join("xdg/ahjo")).unwrap();
    let settings = machine.dir.join("xdg/ahjo/brain.json");
    std::fs::write(&settings, "{\"theme\": \"saga\"}").unwrap();
    machine.succeeded(&machine.install_brain_build(&first, &["--listen", &at]));
    assert_eq!(machine.model_says(), model_of("first"));
    assert_eq!(
        machine.brain_app_settings(),
        serde_json::json!({ "theme": "saga", "from": url })
    );
    let app = |build: &Builds| {
        let new = build.brain.with_file_name("ahjo-brain");
        same_bytes(&machine.placed("ahjo-brain"), &new)
    };
    assert!(app(&first));
    let again = machine.succeeded(&machine.install_brain_build(&first, &[]));
    assert_eq!(again["changed"], false, "{again}");

    // The new server fails: the model goes back with it.
    let second = machine.brain_build("second", 2);
    let fails = machine
        .dir
        .join("systemd/ahjo-brain-main.service.restart-fails");
    std::fs::write(&fails, "").unwrap();
    let upgrade = || machine.ahjo(&second.ahjo, "upgrade", &[]);
    machine.refused(&upgrade(), "upgrade_failed");
    std::fs::remove_file(&fails).unwrap();
    assert_eq!(machine.model_says(), model_of("first"));
    assert!(app(&first));

    // A build whose model lacks a file changes nothing.
    let part = second.brain.with_file_name("brain-model/tokenizer.json");
    std::fs::remove_file(&part).unwrap();
    machine.refused(&upgrade(), "no_model");
    assert!(same_bytes(&machine.placed("brain"), &first.brain));
    std::fs::write(&part, "second").unwrap();

    machine.succeeded(&upgrade());
    assert_eq!(machine.model_says(), model_of("second"));
    assert!(app(&second));

    let gone = machine.product(&machine.placed("ahjo"), &["uninstall", "brain", "main"]);
    machine.succeeded(&gone);
    for name in ["ahjo", "brain", "ahjo-brain"] {
        assert!(!machine.placed(name).exists(), "{name} is left");
    }
    assert!(!machine.model().exists());
    assert!(!machine.dir.join("xdg/ahjo/brain/installed-model").exists());
    assert_eq!(
        machine.brain_app_settings(),
        serde_json::json!({ "theme": "saga" })
    );
}

/// A model file of the user's own stays through install, upgrade and
/// uninstall, and a machine that only uses a brain served elsewhere gets no
/// model.
#[tokio::test(flavor = "multi_thread")]
async fn a_model_goes_only_where_a_brain_is_served_and_the_users_own_stays() {
    let Some(tmux) = Server::start_in("ahjo-brain-model-theirs") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let first = machine.brain_build("first", 1);
    std::fs::create_dir_all(machine.model()).unwrap();
    let theirs = machine.model().join("tokenizer.json");
    std::fs::write(&theirs, "theirs").unwrap();
    let at = another_address();
    let done = machine.succeeded(&machine.install_brain_build(&first, &["--listen", &at]));
    let left = format!("Left {}: ", theirs.display());
    let summary = done["summary"].as_str().unwrap();
    assert!(summary.contains(&left), "{summary}");
    let second = machine.brain_build("second", 2);
    machine.succeeded(&machine.ahjo(&second.ahjo, "upgrade", &[]));
    let mut mixed = model_of("second");
    for (name, says) in &mut mixed {
        if name == "tokenizer.json" {
            *says = "theirs".into();
        }
    }
    assert_eq!(machine.model_says(), mixed);

    let client = Machine::new(&tmux);
    let build = client.brain_build("first", 1);
    client.succeeded(&client.install_brain_build(&build, &["--home", &at]));
    assert_eq!(client.model_says(), Vec::new());
    assert_eq!(
        client.brain_app_settings(),
        serde_json::json!({ "from": format!("http://{at}") })
    );
    let build = client.brain_build("second", 2);
    client.succeeded(&client.ahjo(&build.ahjo, "upgrade", &[]));
    assert_eq!(client.model_says(), Vec::new());

    machine.succeeded(&machine.product(&second.ahjo, &["uninstall", "brain", "main"]));
    let left = [("tokenizer.json".to_owned(), "theirs".to_owned())];
    assert_eq!(machine.model_says(), left);
}

/// The model stays where install put it when the upgrade runs with another
/// `XDG_DATA_HOME`, and the server's unit says where that is.
#[tokio::test(flavor = "multi_thread")]
async fn a_brains_model_stays_where_its_server_looks() {
    let Some(tmux) = Server::start_in("ahjo-brain-model-place") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let first = machine.brain_build("first", 1);
    machine.succeeded(&machine.install_brain_build(&first, &["--listen", &another_address()]));
    let unit = machine.dir.join("units/ahjo-brain-main.service");
    let unit = std::fs::read_to_string(unit).unwrap();
    let home = machine.dir.join("home/.local/share");
    let says = format!("XDG_DATA_HOME={}", home.display());
    assert!(unit.contains(&says), "{unit}");

    let second = machine.brain_build("second", 2);
    let elsewhere = machine.dir.join("elsewhere");
    let mut upgrade = machine.command(&second.ahjo);
    upgrade.args(["upgrade", "brain", "--json", "--timeout", HEALTHY_WITHIN]);
    upgrade.arg("--unit-dir").arg(machine.dir.join("units"));
    upgrade.env("XDG_DATA_HOME", &elsewhere);
    machine.succeeded(&upgrade.output().unwrap());
    assert_eq!(machine.model_says(), model_of("second"));
    assert!(!elsewhere.exists());

    let mut uninstall = machine.command(&second.ahjo);
    uninstall.args(["uninstall", "brain", "--json"]);
    uninstall.arg("--unit-dir").arg(machine.dir.join("units"));
    uninstall.env("XDG_DATA_HOME", &elsewhere);
    machine.succeeded(&uninstall.output().unwrap());
    assert!(!home.join("ahjo/brain-model").exists());
}

/// An upgrade killed among the model's files is put back by the next
/// command: the model is whole and of the program's build again.
#[tokio::test(flavor = "multi_thread")]
async fn a_model_half_upgraded_is_put_back_whole() {
    let Some(tmux) = Server::start_in("ahjo-brain-model-halfway") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let first = machine.brain_build("first", 1);
    machine.succeeded(&machine.install_brain_build(&first, &["--listen", &another_address()]));
    let program = digest(&machine.placed("brain"));

    let second = machine.brain_build("second", 2);
    make_other_ahjo(&second.ahjo);
    let args = ["upgrade", "brain", "--timeout", HEALTHY_WITHIN, "--json"];
    let mut upgrade = machine.command(&second.ahjo);
    upgrade.args(args).arg("--unit-dir");
    upgrade.arg(machine.dir.join("units"));
    upgrade.env("AHJO_UPGRADE_STOPS", "placed tokenizer.json=KILL");
    let out = upgrade.output().unwrap();
    assert_eq!(out.status.code(), None, "{out:?}");
    // An ahjo from before Brain had a model reads it: each name is a string.
    let journal = std::fs::read(machine.dir.join("xdg/ahjo/upgrade.json")).unwrap();
    let journal: Value = serde_json::from_slice(&journal).unwrap();
    let swaps = journal["parts"][0]["swaps"].as_array().unwrap();
    assert!(swaps.len() > MODEL.len(), "{journal}");
    assert!(
        swaps.iter().all(|swap| swap["name"].is_string()),
        "{journal}"
    );
    let halfway = machine.model_says();
    assert!(halfway.iter().any(|(_, says)| says == "second"));
    assert!(halfway.iter().any(|(_, says)| says == "first"));

    machine.succeeded(&machine.product(&machine.placed("ahjo"), &["upgrade", "brain"]));
    assert_eq!(machine.model_says(), model_of("first"));
    assert_eq!(digest(&machine.placed("brain")), program);

    let out = machine.product(&second.ahjo, &args[..args.len() - 1]);
    machine.succeeded(&out);
    assert_eq!(machine.model_says(), model_of("second"));
}

/// A second brain leaves the app with the first, and says how to open the
/// new one.
#[tokio::test(flavor = "multi_thread")]
async fn a_second_brain_does_not_take_the_app() {
    let Some(tmux) = Server::start_in("ahjo-two-brains") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let build = machine.brain_build("first", 1);
    // The first is where the app looks by itself, so it is told nothing.
    let folder = machine.dir.join("xdg/ahjo/brain");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("first.toml"),
        "[server]\nhome = \"elsewhere:7330\"\n",
    )
    .unwrap();
    let at = another_address();
    let done = machine.succeeded(&machine.install_brain_build(&build, &["--listen", &at]));
    assert!(!machine.dir.join("xdg/ahjo/brain.json").exists());
    let says = format!("set \"from\" to http://{at} in");
    let summary = done["summary"].as_str().unwrap();
    assert!(summary.contains(&says), "{summary}");
}

/// Beside a Swarm whose `ahjo` is older, the install says to upgrade it.
#[tokio::test(flavor = "multi_thread")]
async fn an_older_ahjo_of_swarms_is_named() {
    let Some(tmux) = Server::start_in("ahjo-older-swarm") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let build = machine.brain_build("first", 1);
    machine.succeeded(&machine.install(&build.ahjo));
    let at = another_address();
    let done = machine.succeeded(&machine.install_brain_build(&build, &["--listen", &at]));
    let summary = done["summary"].as_str().unwrap();
    assert!(!summary.contains("older than"), "{summary}");

    std::fs::remove_file(machine.installed()).unwrap();
    write_script(&machine.installed(), "#!/bin/sh\necho ahjo 0.0.0+0000000\n");
    let done = machine.succeeded(&machine.install_brain_build(&build, &[]));
    let summary = done["summary"].as_str().unwrap();
    assert!(
        summary.contains("is 0.0.0+0000000, older than this Ahjo Brain"),
        "{summary}"
    );
}

/// `--from` that names another program than `ahjo` is refused, with
/// nothing changed.
#[tokio::test(flavor = "multi_thread")]
async fn an_upgrade_never_puts_another_program_in_ahjos_place() {
    let Some(tmux) = Server::start_in("ahjo-from-desk") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let first = machine.desk_build("first");
    machine.succeeded(&machine.install_desk_build(&first, &["--listen", &another_address()]));
    let desk = machine.desk_build("second").with_file_name("desk");
    let out = machine.ahjo(
        &machine.placed("ahjo"),
        "upgrade",
        &["--from", desk.to_str().unwrap()],
    );
    assert!(!out.status.success());
    assert_eq!(machine.has_all_of(&first), [true; 3]);
    assert_eq!(machine.leftovers(), ["ahjo-desk"]);
}

/// A node installed in another folder leaves Desk's `ahjo` where it is, and
/// each goes with its own.
#[tokio::test(flavor = "multi_thread")]
async fn a_node_elsewhere_leaves_desks_ahjo() {
    let Some(tmux) = Server::start_in("ahjo-node-elsewhere") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let build = machine.desk_build("first");
    let other = machine.dir.join("other");
    let root = ["--root", other.to_str().unwrap()];
    let install = |extra: &[&str]| {
        let mut args = vec!["install", "desk", "main", "--timeout", HEALTHY_WITHIN];
        args.extend(extra);
        machine.succeeded(&machine.product(&build, &args));
    };
    let at = another_address();
    install(&[root[0], root[1], "--listen", &at]);
    machine.succeeded(&machine.install(&build));
    let desks = other.join("bin/ahjo");
    assert!(desks.exists() && machine.installed().exists());

    // An upgrade replaces both (ahjo-vud0), and hands out the node's.
    let second = machine.desk_build("second");
    machine.succeeded(&machine.ahjo(&second, "upgrade", &[]));
    assert!(same_bytes(&machine.installed(), &second));
    assert!(same_bytes(&desks, &second));
    assert!(same_bytes(&machine.handed_out("ahjo"), &second));
    assert_eq!(machine.leftovers(), Vec::<String>::new());
    // One the user has changed since stays, and that is said.
    std::fs::write(&desks, "theirs").unwrap();
    let third = machine.desk_build("third");
    let upgraded = machine.succeeded(&machine.ahjo(&third, "upgrade", &[]));
    let summary = upgraded["summary"].as_str().unwrap();
    assert!(
        summary.contains(&format!("Left {}", desks.display())),
        "{summary}"
    );
    assert_eq!(std::fs::read(&desks).unwrap(), b"theirs");
    std::fs::copy(&second, &desks).unwrap();
    machine.succeeded(&machine.product(&build, &["uninstall", "desk", "main"]));
    assert!(!desks.exists());
    assert!(machine.installed().exists());
    machine.succeeded(&machine.ahjo(&build, "uninstall", &[]));

    // One folder under two names holds one `ahjo`: the node's.
    let link = machine.dir.join("link");
    std::fs::create_dir_all(machine.dir.join("root")).unwrap();
    std::os::unix::fs::symlink(machine.dir.join("root"), &link).unwrap();
    install(&["--root", link.to_str().unwrap()]);
    machine.succeeded(&machine.install(&build));
    machine.succeeded(&machine.product(&build, &["uninstall", "desk", "main"]));
    assert!(machine.installed().exists());
}

/// An upgrade killed once its files are in place leaves them known as
/// install's own: the next upgrade replaces them, and uninstall removes
/// them.
#[tokio::test(flavor = "multi_thread")]
async fn an_upgrade_killed_midway_leaves_nothing_the_next_refuses() {
    let Some(tmux) = Server::start_in("ahjo-upgrade-killed") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let first = machine.desk_build("first");
    machine.succeeded(&machine.install_desk_build(&first, &["--listen", &another_address()]));
    // Its server never answers, so the upgrade waits with all in place.
    let second = machine.desk_build("second");
    let version = Command::new(desk_program()).arg("--version").output();
    let version = String::from_utf8(version.unwrap().stdout).unwrap();
    let silent = second.with_file_name("desk");
    std::fs::remove_file(&silent).unwrap();
    write_script(
        &silent,
        format!(
            "#!/bin/sh\n[ \"$1\" = --version ] && echo '{}' && exit\nexec sleep 300\n",
            version.trim()
        ),
    );
    let mut upgrade = machine.command(&second);
    upgrade.args(["upgrade", "desk", "--timeout", "120", "--unit-dir"]);
    upgrade.arg(machine.dir.join("units"));
    upgrade.stdout(std::process::Stdio::null());
    let mut upgrade = upgrade.spawn().unwrap();
    within(60, "the new files to be in place", || {
        (machine.has_all_of(&second) == [true; 3]).then_some(())
    })
    .await;
    upgrade.kill().unwrap();
    upgrade.wait().unwrap();

    let third = machine.desk_build("third");
    machine.succeeded(&machine.ahjo(&third, "upgrade", &[]));
    assert_eq!(machine.has_all_of(&third), [true; 3]);
    machine.succeeded(&machine.product(&third, &["uninstall", "desk", "main"]));
    for name in ["ahjo", "desk", "ahjo-desk"] {
        assert!(!machine.placed(name).exists(), "{name} is left");
    }
}

/// Settings of the Desk app that do not read as its own stop neither an
/// install nor an uninstall, and stay as they are; a link to them is
/// written through.
#[tokio::test(flavor = "multi_thread")]
async fn desk_app_settings_that_do_not_read_stop_nothing() {
    let Some(tmux) = Server::start_in("ahjo-desk-settings") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let build = machine.desk_build("first");
    let settings = machine.dir.join("xdg/ahjo/desk.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    let at = another_address();
    for unread in [
        &b"{\"desks\": {\"url\": \"http://mine:1\"}}"[..],
        b"\xff\xfe",
    ] {
        std::fs::write(&settings, unread).unwrap();
        let done = machine.succeeded(&machine.install_desk_build(&build, &["--listen", &at]));
        let summary = done["summary"].as_str().unwrap();
        assert!(summary.contains("was not told of"), "{summary}");
        machine.succeeded(&machine.product(&build, &["uninstall", "desk", "main"]));
        assert_eq!(std::fs::read(&settings).unwrap(), unread);
        assert_eq!(machine.leftovers(), Vec::<String>::new());
        assert!(!machine.placed("ahjo").exists() && !machine.placed("desk").exists());
    }

    std::fs::remove_file(&settings).unwrap();
    let elsewhere = machine.dir.join("dotfiles-desk.json");
    std::fs::write(&elsewhere, "{}").unwrap();
    std::os::unix::fs::symlink(&elsewhere, &settings).unwrap();
    machine.succeeded(&machine.install_desk_build(&build, &["--listen", &at]));
    assert!(std::fs::symlink_metadata(&settings).unwrap().is_symlink());
    assert!(
        std::fs::read_to_string(&elsewhere).unwrap().contains(&at),
        "the link's file was not written"
    );
}

/// An `--app` that is not there is refused before anything changes, and a
/// server that never answers leaves the `ahjo` that can remove it.
#[tokio::test(flavor = "multi_thread")]
async fn a_desk_that_fails_to_install_changes_nothing_or_can_be_removed() {
    let Some(tmux) = Server::start_in("ahjo-desk-fails") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let build = machine.desk_build("first");
    let refused = machine.install_desk_build(&build, &["--app", "/nowhere/ahjo-desk"]);
    machine.refused(&refused, "no_binary");
    // An ahjo that came with Swarm alone has no Desk beside it, and says
    // where to get one.
    let swarms = machine.desk_build("swarms");
    std::fs::remove_file(swarms.with_file_name("desk")).unwrap();
    let root = machine.dir.join("root");
    let args = ["install", "desk", "--root", root.to_str().unwrap()];
    let said = machine.refused(&machine.product(&swarms, &args), "no_binary");
    assert!(said.contains("install.sh | sh -s -- desk"), "{said}");
    assert!(!machine.desk_file("main").exists());
    assert!(!machine.dir.join("root").exists());

    let broken = machine.dir.join("broken-desk");
    let version = Command::new(desk_program()).arg("--version").output();
    let version = String::from_utf8(version.unwrap().stdout).unwrap();
    write_script(
        &broken,
        format!("#!/bin/sh\n[ \"$1\" = --version ] && echo '{version}' && exit\nexit 3\n"),
    );
    let root = machine.dir.join("root");
    let mut args = vec!["install", "desk", "main", "--timeout", "2"];
    args.extend(["--root", root.to_str().unwrap()]);
    args.extend(["--from", broken.to_str().unwrap()]);
    machine.refused(&machine.product(&build, &args), "install_unhealthy");
    let gone = machine.product(&machine.placed("ahjo"), &["uninstall", "desk", "main"]);
    machine.succeeded(&gone);
    assert!(!machine.placed("ahjo").exists() && !machine.placed("desk").exists());
}

/// A new machine gets the desk of another in one command, and one that
/// cannot be made leaves nothing behind.
#[tokio::test(flavor = "multi_thread")]
async fn a_desk_is_installed_from_a_backup_or_not_at_all() {
    let Some(tmux) = Server::start_in("ahjo-desk-backup") else {
        return;
    };
    let old = Machine::new(&tmux);
    let build = old.build("first");
    old.succeeded(&old.install_desk(&build, "grove", &["--listen", &another_address()]));
    let file = old.desk_file("grove");
    let settings = "\n[desk]\nuser = \"Robin\"\n\n[desk.desks.oak]\nprefix = \"L\"\n";
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, text + settings).unwrap();
    old.succeeded(&old.product(&build, &["uninstall", "desk", "grove"]));
    old.succeeded(&old.install_desk(&build, "grove", &[]));
    let desk = |machine: &Machine, words: &[&str]| {
        let program = machine.dir.join("root/bin/desk");
        let out = machine.command(&program).args(words).output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "desk {words:?}: {said}");
        String::from_utf8(out.stdout).unwrap()
    };
    let picture = old.dir.join("oak.png");
    std::fs::write(&picture, "oak").unwrap();
    let ask = ["ask", "--no-review", "--bead", "oil-1", "--title", "Kept"];
    let shown = ["--media", picture.to_str().unwrap()];
    desk(&old, &[&ask[..], &shown[..]].concat());
    desk(&old, &["answer", "L1", "--comment", "Yes."]);
    let folder = old.dir.join("backup");
    desk(&old, &["backup", folder.to_str().unwrap()]);
    let from = ["--backup", folder.to_str().unwrap()];
    let listed = desk(&old, &["show", "L1", "--json"]);

    let new = Machine::new(&tmux);
    let nothing = |name: &str| {
        let data = new.dir.join(format!("home/.local/share/ahjo/desk/{name}"));
        let unit = new.dir.join(format!("units/ahjo-desk-{name}.service"));
        for path in [
            new.desk_file(name),
            data,
            unit,
            new.dir.join("root/bin/desk"),
        ] {
            assert!(!path.exists(), "{} was left", path.display());
        }
    };
    // A build whose server does not start, and a backup that is damaged.
    let broken = new.dir.join("desk");
    let real = desk_program();
    let script = "case \"$1\" in serve) exit 3 ;; esac";
    let real = real.display();
    write_script(
        &broken,
        format!("#!/bin/sh\n{script}\nexec {real} \"$@\"\n"),
    );
    let root = new.dir.join("root");
    let args = ["install", "desk", "--root", root.to_str().unwrap()];
    let args = [&args[..], &from, &["--timeout", "3"]].concat();
    let args = [&args[..], &["--from", broken.to_str().unwrap()]].concat();
    new.refused(&new.product(&build, &args), "install_unhealthy");
    nothing("grove");
    // An empty data folder that was there stays, itself and empty, also
    // behind a link.
    let mounted = new.dir.join("mounted");
    std::fs::create_dir(&mounted).unwrap();
    let link = new.dir.join("link");
    std::os::unix::fs::symlink(&mounted, &link).unwrap();
    let inode = || std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(&mounted).unwrap());
    let before = inode();
    for data in [&mounted, &link] {
        let there = [&args[..], &["--data", data.to_str().unwrap()]].concat();
        new.refused(&new.product(&build, &there), "install_unhealthy");
        assert_eq!(std::fs::read_dir(&mounted).unwrap().count(), 0);
        assert_eq!(inode(), before, "the folder was made anew");
        assert_eq!(std::fs::read_link(&link).unwrap(), mounted);
    }
    let whole = folder.join("backup.json");
    let sound = std::fs::read_to_string(&whole).unwrap();
    std::fs::write(&whole, sound.replace("\"records\": \"", "\"records\": \"0")).unwrap();
    new.refused(&new.install_desk(&build, "", &from), "restore_failed");
    nothing("grove");
    std::fs::write(&whole, sound).unwrap();

    // It has the backup's name, settings and asks, and an address of its own.
    let at = another_address();
    let made = new.install_desk(&build, "", &[&from[..], &["--listen", &at]].concat());
    let made = new.succeeded(&made);
    assert_eq!(made["instance"], "grove", "{made}");
    let text = std::fs::read_to_string(new.desk_file("grove")).unwrap();
    assert!(text.contains(settings.trim()), "{text}");
    assert!(text.contains(&format!("listen = \"{at}\"")), "{text}");
    assert_eq!(desk(&new, &["show", "L1", "--json"]), listed);
    desk(&new, &[&ask[..], &["--question", "Here too?"]].concat());
    desk(&new, &["answer", "L2", "--comment", "Here too."]);

    // It is never written over, installed or not.
    new.refused(&new.install_desk(&build, "", &from), "desk_exists");
    new.succeeded(&new.product(&build, &["uninstall", "desk", "grove"]));
    new.refused(&new.install_desk(&build, "", &from), "desk_exists");
    new.succeeded(&new.install_desk(&build, "grove", &[]));
    assert!(desk(&new, &["show", "L2"]).contains("Here too."));

    // One that fails with another program leaves the desk here the one it had.
    new.systemctl(&["stop", "ahjo-desk-grove.service"]);
    let program = root.join("bin/desk");
    let had = std::fs::read(&program).unwrap();
    let record = new.desk_file("grove").with_file_name("installed.json");
    let recorded = std::fs::read_to_string(&record).unwrap();
    let failing = [&args[..2], &["second"], &args[2..]].concat();
    let said = new.refused(&new.product(&build, &failing), "install_unhealthy");
    assert!(said.contains("nothing of it was left here"), "{said}");
    assert!(std::fs::read(&program).unwrap() == had, "another program");
    assert_eq!(std::fs::read_to_string(&record).unwrap(), recorded);
    let kept = root.join("bin/.desk.before");
    assert!(!kept.exists());
    // Where the recorded program's file is gone, the failed one's goes too.
    std::fs::rename(&program, root.join("bin/away")).unwrap();
    let said = new.refused(&new.product(&build, &failing), "install_unhealthy");
    assert!(said.contains("nothing of it was left here"), "{said}");
    assert!(!program.exists(), "the failed one's program was left");
    assert_eq!(std::fs::read_to_string(&record).unwrap(), recorded);
    // A link the user put there is theirs, also one that leads nowhere.
    std::os::unix::fs::symlink(root.join("nowhere"), &program).unwrap();
    new.refused(&new.product(&build, &failing), "not_ours");
    assert_eq!(std::fs::read_link(&program).unwrap(), root.join("nowhere"));
    std::fs::remove_file(&program).unwrap();
    std::fs::rename(root.join("bin/away"), &program).unwrap();
    // An install cut off between the program and its record: still its own.
    let sum = |path: &Path| {
        let out = Command::new("sha256sum").arg(path).output().unwrap();
        String::from_utf8(out.stdout).unwrap()[..64].to_owned()
    };
    let cut =
        serde_json::json!({ "program": program, "sha256": "0".repeat(64), "next": sum(&program) });
    std::fs::write(&record, cut.to_string()).unwrap();
    let another = new.dir.join("another/desk");
    std::fs::create_dir_all(another.parent().unwrap()).unwrap();
    let shell = format!("#!/bin/sh\nexec {} \"$@\"\n", desk_program().display());
    write_script(&another, shell);
    let with = ["install", "desk", "grove", "--root", root.to_str().unwrap()];
    let with = [&with[..], &["--from", another.to_str().unwrap()]].concat();
    new.succeeded(&new.product(&build, &with));
    new.systemctl(&["stop", "ahjo-desk-grove.service"]);
    new.succeeded(&new.install_desk(&build, "grove", &[]));
    new.systemctl(&["stop", "ahjo-desk-grove.service"]);
    // One that was cut short left the only copy of another program: it stays.
    std::fs::copy(&broken, &kept).unwrap();
    let before = std::fs::read(&kept).unwrap();
    let said = new.refused(&new.product(&build, &failing), "restore_unfinished");
    assert!(
        said.contains(&format!("--from {}", kept.display())),
        "{said}"
    );
    assert!(std::fs::read(&kept).unwrap() == before);
    std::fs::remove_file(&kept).unwrap();
    new.systemctl(&["start", "ahjo-desk-grove.service"]);
    new.succeeded(&new.install_desk(&build, "grove", &[]));
    assert!(desk(&new, &["show", "L2"]).contains("Here too."));

    // What the backup lacks is said, and the desk is made.
    std::fs::remove_dir_all(folder.join("media")).unwrap();
    let listen = another_address();
    let lacking = [&from[..], &["--listen", &listen]].concat();
    let lacking = new.succeeded(&new.install_desk(&build, "second", &lacking));
    let said = lacking["summary"].as_str().unwrap();
    assert!(said.contains("not in the backup: L1 oak.png"), "{said}");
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

/// `command` on the server at `at`, as its app calls it.
async fn call(at: &str, command: &str, body: Value) -> Value {
    let client = ahjo_node_kit::NodeClient::new(Some(&format!("http://{at}/"))).unwrap();
    let path = format!("/api/call/{command}");
    let (answer, _) = client
        .request(axum::http::Method::POST, &path, Some(body), None)
        .await
        .unwrap();
    answer
}

/// What a server's connections file keeps of `product`: its instance and
/// whether it is on.
fn kept(data: &Path, product: &str) -> Option<(String, bool)> {
    let text = std::fs::read_to_string(data.join("connections.json")).ok()?;
    let kept: Value = serde_json::from_str(&text).unwrap();
    let entry = &kept["connections"][product];
    Some((
        entry["instance"].as_str()?.to_owned(),
        entry["on"].as_bool()?,
    ))
}

impl Machine {
    /// A brain program of this build's release: lamps, standing in for it.
    fn this_brain(&self) -> PathBuf {
        let program = self.dir.join("builds/brain-now");
        write_script(
            &program,
            format!(
                "#!/bin/sh\ncase \"$1\" in --version) echo 'brain {}'; exit 0 ;; esac\n\
                 LAMPS_AS=brain LAMPS_RELEASE=0 exec {} \"$@\"\n",
                ahjo_node_kit::VERSION,
                lamps_program().display()
            ),
        );
        program
    }

    fn install_brain(&self, build: &Path, name: &str, at: &str) -> Output {
        let root = self.dir.join("root");
        let brain = self.this_brain();
        // What lamps, standing in for the Brain, reads besides [server].
        let file = self.dir.join(format!("xdg/ahjo/brain/{name}.toml"));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        if !file.exists() {
            std::fs::write(&file, "[lamps]\nroom = \"hall\"\n").unwrap();
        }
        let args = [
            "install",
            "brain",
            name,
            "--root",
            root.to_str().unwrap(),
            "--timeout",
            HEALTHY_WITHIN,
            "--listen",
            at,
            "--from",
            brain.to_str().unwrap(),
        ];
        self.product(build, &args)
    }

    /// `ahjo connect <args> --json`, and what it printed.
    fn connect(&self, build: &Path, args: &[&str]) -> Output {
        let mut command = self.command(build);
        command.arg("connect").args(args).arg("--json");
        command.output().unwrap()
    }

    fn desk_data(&self, name: &str) -> PathBuf {
        self.dir.join(format!("home/.local/share/ahjo/desk/{name}"))
    }

    fn swarm_data(&self) -> PathBuf {
        self.dir.join("xdg/ahjo")
    }
}

/// Installing Ahjo Brain beside Swarm and a Desk of the same name connects
/// both to it without asking, says so in one line with the undo, and does
/// it once: the undo holds through installing again, through taking the
/// Desk away and back, and through the Brain gone and back. Swarm, stopped
/// then, is said, and its next install connects it. A Desk of another name
/// is never connected to it.
#[tokio::test(flavor = "multi_thread")]
async fn a_second_app_is_connected_once_and_an_undo_holds() {
    let Some(tmux) = Server::start_in("ahjo-connect") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let build = machine.build("first");
    machine.succeeded(&machine.install(&build));
    machine.systemctl(&["stop", &format!("{UNIT}.service")]);
    let (desk_at, brain_at) = (another_address(), another_address());
    let desk = machine.succeeded(&machine.install_desk(&build, "main", &["--listen", &desk_at]));
    assert_eq!(desk["connected"], serde_json::json!([]), "{desk}");
    assert!(!desk["summary"].as_str().unwrap().contains("connected"));

    // The Brain is found by the Desk, and the line names it and its undo;
    // Swarm, stopped, is said.
    let brain = machine.succeeded(&machine.install_brain(&build, "main", &brain_at));
    let summary = brain["summary"].as_str().unwrap();
    let said: Vec<&str> = summary
        .lines()
        .filter(|l| l.contains("connected"))
        .collect();
    assert_eq!(said.len(), 2, "{summary}");
    assert_eq!(
        said[0],
        "Ahjo Brain found and connected. Undo: ahjo connect brain off, or turn it off in settings.",
        "{summary}"
    );
    assert!(
        said[1].starts_with("Ahjo Swarm is not connected to Ahjo Brain \"main\": ")
            && said[1].ends_with(". ahjo upgrade tries again."),
        "{summary}"
    );
    let users = |answer: &Value, key: &str| -> Vec<String> {
        (answer[key].as_array().unwrap().iter())
            .map(|row| row["user"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(users(&brain, "connected"), ["desk"], "{brain}");
    assert_eq!(users(&brain, "not_connected"), ["swarm"], "{brain}");

    // Swarm's next install connects it, and says so naming Swarm.
    let swarm = machine.succeeded(&machine.install(&build));
    let summary = swarm["summary"].as_str().unwrap();
    assert!(
        summary.ends_with("\nAhjo Swarm found and connected. Undo: ahjo connect swarm off, or turn it off in settings."),
        "{summary}"
    );
    assert_eq!(users(&swarm, "connected"), ["swarm"], "{swarm}");
    let on = Some(("main".to_owned(), true));
    assert_eq!(kept(&machine.desk_data("main"), "brain"), on);
    assert_eq!(kept(&machine.swarm_data(), "brain"), on);
    // Each server says it works, the Brain answering.
    for at in [&desk_at, &machine.listen()] {
        let listed = call(at, "connection_list", serde_json::json!({})).await;
        let row = &listed["connections"][0];
        assert_eq!(
            (&row["product"], &row["instance"], &row["working"]),
            (&"brain".into(), &"main".into(), &true.into()),
            "{listed}"
        );
    }

    // `ahjo installed` lists them.
    let list = |state: &str| {
        let listed = machine.product(&build, &["installed", "--unit", UNIT]);
        let listed = machine.succeeded(&listed);
        let summary = listed["summary"].as_str().unwrap();
        let lines = format!(
            "\n\nAhjo Swarm uses Ahjo Brain \"main\": {state}\n\
             Ahjo Desk \"main\" uses Ahjo Brain \"main\": {state}"
        );
        assert!(summary.contains(&lines), "{summary}");
        assert_eq!(users(&listed, "connections"), ["swarm", "desk"], "{listed}");
    };
    list("working");
    // One that cannot say is not left out.
    let file = machine.desk_data("main").join("connections.json");
    let kept_text = std::fs::read(&file).unwrap();
    std::fs::write(&file, "{").unwrap();
    let listed = machine.product(&build, &["installed", "--unit", UNIT]);
    let listed = machine.succeeded(&listed);
    let said = "\nAhjo Desk \"main\": its connections did not read: ";
    assert!(
        listed["summary"].as_str().unwrap().contains(said),
        "{listed}"
    );
    std::fs::write(&file, kept_text).unwrap();

    // Undone, every connection the line named is off, and says so.
    let off = machine.succeeded(&machine.connect(&build, &["brain", "off"]));
    let said = off["summary"].as_str().unwrap();
    assert!(
        said.contains("Disconnected Ahjo Swarm from Ahjo Brain \"main\".")
            && said.contains("Disconnected Ahjo Desk \"main\" from Ahjo Brain \"main\"."),
        "{said}"
    );
    list("off");
    let off = Some(("main".to_owned(), false));
    let listed = call(&desk_at, "connection_list", serde_json::json!({})).await;
    assert_eq!(listed["connections"][0]["working"], false, "{listed}");

    // Installing either again, or the Desk anew, never turns it back on.
    let again = machine.succeeded(&machine.install_brain(&build, "main", &brain_at));
    assert_eq!(again["connected"], serde_json::json!([]), "{again}");
    machine.succeeded(&machine.install_desk(&build, "main", &[]));
    machine.succeeded(&machine.product(&build, &["uninstall", "desk", "main"]));
    let back = machine.succeeded(&machine.install_desk(&build, "main", &[]));
    assert_eq!(back["connected"], serde_json::json!([]), "{back}");
    assert!(
        !back["summary"].as_str().unwrap().contains("connected"),
        "{back}"
    );
    assert_eq!(kept(&machine.desk_data("main"), "brain"), off);
    assert_eq!(kept(&machine.swarm_data(), "brain"), off);

    // By hand it comes back on, for the Desk alone.
    let on_again = machine.succeeded(&machine.connect(&build, &["desk", "on"]));
    let said = on_again["summary"].as_str().unwrap();
    assert_eq!(
        said, "Connected Ahjo Desk \"main\" to Ahjo Brain \"main\".",
        "{on_again}"
    );
    assert_eq!(kept(&machine.desk_data("main"), "brain"), on);
    assert_eq!(kept(&machine.swarm_data(), "brain"), off);

    // With the Brain gone, its undo still reaches the Desk; back, it stays
    // off.
    machine.succeeded(&machine.product(&build, &["uninstall", "brain", "main"]));
    let gone = machine.succeeded(&machine.connect(&build, &["brain", "off"]));
    let said = gone["summary"].as_str().unwrap();
    assert!(
        said.contains("Disconnected Ahjo Desk \"main\" from Ahjo Brain \"main\".")
            && said.contains("Ahjo Swarm was already disconnected from Ahjo Brain \"main\"."),
        "{said}"
    );
    let back = machine.succeeded(&machine.install_brain(&build, "main", &brain_at));
    assert_eq!(back["connected"], serde_json::json!([]), "{back}");
    assert_eq!(kept(&machine.desk_data("main"), "brain"), off);
    assert_eq!(kept(&machine.swarm_data(), "brain"), off);

    // A Desk of another name finds no Brain of its name, and is not given
    // the one there is.
    let grove_at = another_address();
    let grove = machine.install_desk(&build, "grove", &["--listen", &grove_at]);
    let grove = machine.succeeded(&grove);
    assert_eq!(grove["connected"], serde_json::json!([]), "{grove}");
    assert_eq!(kept(&machine.desk_data("grove"), "brain"), None);
    let listed = call(&grove_at, "connection_list", serde_json::json!({})).await;
    assert_eq!(
        listed["connections"][0]["instance"],
        Value::Null,
        "{listed}"
    );
    let refused = machine.connect(&build, &["desk", "grove", "on"]);
    assert_eq!(refused.status.code(), Some(1));
    let error: Value = serde_json::from_slice(&refused.stderr).unwrap();
    assert_eq!(error["error"]["code"], "nothing_to_connect", "{error}");
    assert_eq!(kept(&machine.desk_data("grove"), "brain"), None);
}

/// The `lamps` program of the test kit, a made-up product that stands in
/// for Ahjo Brain here (`LAMPS_AS=brain`) until Brain has a server.
fn lamps_program() -> PathBuf {
    built_beside_ahjo("lamps")
}

/// A brain program standing in for Ahjo Brain's: lamps release `release`
/// (1: version 1.0.0, 2: 1.1.0) under Brain's name.
fn brain_version(release: u8) -> &'static str {
    ["", "1.0.0", "1.1.0"][release as usize]
}

/// The new builds of everything, side by side as a build leaves them.
struct Builds {
    ahjo: PathBuf,
    desk: PathBuf,
    brain: PathBuf,
}

impl Machine {
    /// `builds/<name>/`: ahjo (this one, or `ahjo` given), desk and a brain
    /// of lamps release `brain`.
    fn builds(&self, name: &str, ahjo: Option<&Path>, brain: u8) -> Builds {
        let dir = self.dir.join("builds").join(name);
        let ahjo = match ahjo {
            Some(ahjo) => {
                std::fs::create_dir_all(&dir).unwrap();
                let to = dir.join("ahjo");
                assert!(
                    Command::new("cp")
                        .arg(ahjo)
                        .arg(&to)
                        .status()
                        .unwrap()
                        .success()
                );
                to
            }
            None => self.build(name),
        };
        let desk = dir.join("desk");
        assert!(
            Command::new("cp")
                .arg(desk_program())
                .arg(&desk)
                .status()
                .unwrap()
                .success()
        );
        let brain_program = dir.join("brain");
        write_script(
            &brain_program,
            format!(
                "#!/bin/sh\ncase \"$1\" in --version) echo 'brain {}'; exit 0 ;; esac\n\
                 LAMPS_AS=brain LAMPS_RELEASE={brain} exec {} \"$@\"\n",
                brain_version(brain),
                lamps_program().display()
            ),
        );
        Builds {
            ahjo,
            desk,
            brain: brain_program,
        }
    }

    /// Swarm, a Desk and a Brain, each "main", from `builds`. Answers the
    /// Desk's and the Brain's addresses.
    fn install_all(&self, builds: &Builds) -> (String, String) {
        self.succeeded(&self.install(&builds.ahjo));
        let (desk_at, brain_at) = (another_address(), another_address());
        let root = self.dir.join("root");
        // What lamps, standing in for the Brain, reads besides [server]:
        // install keeps it.
        let brain_file = self.dir.join("xdg/ahjo/brain/main.toml");
        std::fs::create_dir_all(brain_file.parent().unwrap()).unwrap();
        std::fs::write(&brain_file, "[lamps]\nroom = \"hall\"\n").unwrap();
        for (product, program, at) in [
            ("desk", &builds.desk, &desk_at),
            ("brain", &builds.brain, &brain_at),
        ] {
            let args = [
                "install",
                product,
                "main",
                "--root",
                root.to_str().unwrap(),
                "--timeout",
                HEALTHY_WITHIN,
                "--listen",
                at,
                "--from",
                program.to_str().unwrap(),
            ];
            self.succeeded(&self.product(&builds.ahjo, &args));
        }
        (desk_at, brain_at)
    }

    /// `ahjo upgrade <args>` from `build`, with the scratch flags.
    fn upgrade(&self, build: &Path, args: &[&str]) -> Output {
        self.ahjo(build, "upgrade", args)
    }

    /// The Brain's server crashes, and systemd is about to start it again.
    async fn brain_crashes(&self) {
        let service = "ahjo-brain-main.service";
        std::fs::write(self.dir.join(format!("systemd/{service}.restarts")), "").unwrap();
        let pid = self.pid_of(service).unwrap();
        let killed = Command::new("kill").args(["-9", &pid.to_string()]).status();
        assert!(killed.unwrap().success());
        self.brain_ends().await;
    }

    /// Waits until the Brain's process has ended by itself.
    async fn brain_ends(&self) {
        let pid = self.pid_of("ahjo-brain-main.service").unwrap();
        within(30, "the server to be gone", || {
            (!Path::new(&format!("/proc/{pid}")).exists()).then_some(())
        })
        .await;
    }

    /// The bytes of each program in the install root, and the process of
    /// the node, the Desk and the Brain.
    fn programs(&self) -> [String; 3] {
        ["ahjo", "desk", "brain"].map(|name| digest(&self.dir.join("root/bin").join(name)))
    }

    fn pids(&self) -> [Option<u32>; 3] {
        [
            self.node_pid(),
            self.pid_of("ahjo-desk-main.service"),
            self.pid_of("ahjo-brain-main.service"),
        ]
    }

    /// What is in the install root's bin folder besides the programs: no
    /// kept copy or half-written file is left there.
    fn leftovers(&self) -> Vec<String> {
        let mut left: Vec<String> = std::fs::read_dir(self.dir.join("root/bin"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| !["ahjo", "ahjo-swarm", "desk", "brain"].contains(&name.as_str()))
            .collect();
        left.sort();
        left
    }
}

fn read_all(builds: &Builds) -> [String; 3] {
    [&builds.ahjo, &builds.desk, &builds.brain].map(|path| digest(path))
}

/// One upgrade replaces Swarm, Desk and Brain and restarts each; the
/// session lives on; then Desk alone is upgraded and nothing else restarts.
/// A server that crashed and waits for systemd to start it again is one
/// that runs: left out of the upgrade, it would come back as the old build.
#[tokio::test(flavor = "multi_thread")]
async fn an_upgrade_takes_along_a_server_systemd_is_about_to_restart() {
    let Some(tmux) = Server::start_in("ahjo-upgrade-crashed") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let (_, brain_at) = machine.install_all(&machine.builds("first", None, 1));
    machine.brain_crashes().await;
    machine.succeeded(&machine.upgrade(&machine.builds("second", None, 2).ahjo, &[]));
    assert_eq!(health(&brain_at).await["version"], brain_version(2));
}

/// A server that crashes for reasons of its own, before the upgrade and
/// after, holds up nothing: the others are upgraded, and when one of those
/// fails, what went back is not called a failed rollback.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_goes_on_crashing_holds_no_upgrade_up() {
    let Some(tmux) = Server::start_in("ahjo-upgrade-crashing") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let (_, brain_at) = machine.install_all(&machine.builds("first", None, 1));
    machine.brain_crashes().await;
    // Its port is taken by something that never answers.
    let _taken = TcpListener::bind(&brain_at).unwrap();
    let old = machine.programs();
    let second = machine.builds("second", None, 2);
    let quick = ["--timeout", "10"];

    let fails = machine
        .dir
        .join("systemd/ahjo-desk-main.service.restart-fails");
    std::fs::write(&fails, "").unwrap();
    let out = machine.upgrade(&second.ahjo, &quick);
    std::fs::remove_file(&fails).unwrap();
    machine.refused(&out, "upgrade_failed");
    assert!(machine.programs() == old);
    machine.brain_ends().await;
    let broken = machine.dir.join("builds/broken-ahjo");
    let first = machine.dir.join("builds/first/ahjo");
    write_script(
        &broken,
        format!(
            "#!/bin/sh\n[ \"$1\" = serve ] && exit 3\nexec '{}' \"$@\"\n",
            first.display()
        ),
    );
    let third = machine.builds("third", Some(&broken), 2);
    let from = ["--from", third.ahjo.to_str().unwrap()];
    let out = machine.upgrade(&second.ahjo, &[&from[..], &quick].concat());
    let said = machine.refused(&out, "upgrade_failed");
    assert!(said.contains("still does not serve"), "{said}");
    assert!(machine.programs() == old);
    machine.brain_ends().await;

    let upgraded = machine.succeeded(&machine.upgrade(&second.ahjo, &quick));
    let summary = upgraded["summary"].as_str().unwrap();
    assert!(
        summary.contains("Ahjo Brain \"main\" had crashed before the upgrade"),
        "{summary}"
    );
    let down: Vec<&Value> = (upgraded["products"].as_array().unwrap().iter())
        .flat_map(|product| product["not_serving"].as_array().unwrap())
        .collect();
    assert_eq!(down, ["ahjo-brain-main.service"], "{upgraded}");
    assert!(machine.programs() == read_all(&second));
}

#[tokio::test(flavor = "multi_thread")]
async fn one_upgrade_replaces_swarm_desk_and_brain_and_one_can_go_alone() {
    let Some(tmux) = Server::start_in("ahjo-upgrade-all") else {
        return;
    };
    tmux.new_session("alpha", 100, 30);
    let machine = Machine::new(&tmux);
    let first = machine.builds("first", None, 1);
    let (desk_at, brain_at) = machine.install_all(&first);
    let pane = tmux.display("alpha", "#{pane_pid}");
    send(&machine, "alpha", "echo before-$((6*7))").await;
    shows(&machine, "alpha", "before-42").await;
    let before = machine.pids();
    // The Desk's connection turned off, and Swarm's never made, as when
    // its node did not answer the install.
    machine.succeeded(&machine.connect(&first.ahjo, &["desk", "off"]));
    std::fs::remove_file(machine.swarm_data().join("connections.json")).unwrap();

    let second = machine.builds("second", None, 2);
    let upgraded = machine.succeeded(&machine.upgrade(&second.ahjo, &[]));
    assert_eq!(
        upgraded["products"].as_array().unwrap().len(),
        2,
        "{upgraded}"
    );
    // The upgrade connects only what had no connection, and says it.
    let summary = upgraded["summary"].as_str().unwrap();
    assert!(
        summary.ends_with("\nAhjo Brain found and connected. Undo: ahjo connect brain off, or turn it off in settings."),
        "{summary}"
    );
    assert_eq!(upgraded["connected"][0]["user"], "swarm", "{upgraded}");
    assert_eq!(upgraded["connected"].as_array().unwrap().len(), 1);
    let main = |on| Some(("main".to_owned(), on));
    assert_eq!(kept(&machine.desk_data("main"), "brain"), main(false));
    assert_eq!(kept(&machine.swarm_data(), "brain"), main(true));
    assert!(machine.programs() == read_all(&second));
    assert_eq!(health(&brain_at).await["version"], brain_version(2));
    assert_eq!(health(&desk_at).await["instance"], "main");
    let after = machine.pids();
    for (was, now) in before.iter().zip(&after) {
        assert_ne!(was, now, "a server did not restart: {before:?} {after:?}");
    }
    assert_eq!(machine.leftovers(), Vec::<String>::new());
    assert_eq!(tmux.display("alpha", "#{pane_pid}"), pane);
    shows(&machine, "alpha", "before-42").await;
    let listed = machine.installed_list(&second.ahjo);
    let rows: Vec<(&str, &str)> = (listed.iter())
        .map(|row| {
            (
                row["product"].as_str().unwrap(),
                row["health"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(rows, [("swarm", "ok"), ("desk", "ok"), ("brain", "ok")]);

    // Desk alone: only its server restarts.
    let third = machine.dir.join("builds/third-desk");
    assert!(
        Command::new("cp")
            .arg(desk_program())
            .arg(&third)
            .status()
            .unwrap()
            .success()
    );
    let mut alone = machine.command(&second.ahjo);
    alone.args([
        "upgrade",
        "desk",
        "--json",
        "--timeout",
        HEALTHY_WITHIN,
        "--unit-dir",
    ]);
    alone
        .arg(machine.dir.join("units"))
        .arg("--from")
        .arg(&third);
    let alone = alone.output().unwrap();
    let alone = machine.succeeded(&alone);
    assert_eq!(alone["products"][0]["product"], "desk", "{alone}");
    let again = machine.pids();
    assert_eq!((again[0], again[2]), (after[0], after[2]));
    assert_ne!(again[1], after[1], "the desk did not restart");

    // What the upgrade put in place is recorded as install's: the last
    // instance takes the new brain program with it.
    let gone = machine.product(&second.ahjo, &["uninstall", "brain", "main"]);
    let gone = machine.succeeded(&gone);
    assert_eq!(
        gone["removed"],
        machine.dir.join("root/bin/brain").to_str().unwrap(),
        "{gone}"
    );
}

// A failure at any step of an upgrade puts Swarm, Desk and Brain back,
// Swarm's stored relay files too, and the session lives on (ahjo-o0c3).
// Each step fails on a machine of its own: in one test, one after another,
// they took over two minutes on a loaded runner (ahjo-yjvp).

/// A machine with Swarm, a Desk and a Brain installed from `builds/first`,
/// a session that said `kept-42`, and `builds/second` beside them.
struct AllInstalled {
    machine: Machine,
    // Stopped after the machine, as when the test held both.
    _tmux: Server,
    second: Builds,
    /// The programs in place before any upgrade.
    old: [String; 3],
    desk_at: String,
    brain_at: String,
}

async fn all_installed(name: &str) -> Option<AllInstalled> {
    let tmux = Server::start_in(name)?;
    tmux.new_session("alpha", 100, 30);
    let machine = Machine::new(&tmux);
    let first = machine.builds("first", None, 1);
    let (desk_at, brain_at) = machine.install_all(&first);
    send(&machine, "alpha", "echo kept-$((6*7))").await;
    shows(&machine, "alpha", "kept-42").await;
    let old = machine.programs();
    let second = machine.builds("second", None, 2);
    Some(AllInstalled {
        machine,
        _tmux: tmux,
        second,
        old,
        desk_at,
        brain_at,
    })
}

/// An `ahjo` at `to` that runs as this one and differs in its bytes.
fn make_other_ahjo(to: &Path) {
    let made = Command::new("sh")
        .args([
            "-c",
            "cp \"$1\" \"$2.new\" && printf other >> \"$2.new\" && mv \"$2.new\" \"$2\"",
            "sh",
            AHJO,
        ])
        .arg(to)
        .status();
    assert!(made.unwrap().success());
}

/// Swarm, a Desk and a Brain, and a second build of all three whose `ahjo`
/// differs in its bytes from the first.
async fn all_to_stop(name: &str) -> Option<AllInstalled> {
    let mut all = all_installed(name).await?;
    let other = all.machine.dir.join("builds/other-ahjo");
    make_other_ahjo(&other);
    all.second = all.machine.builds("other", Some(&other), 2);
    Some(all)
}

impl AllInstalled {
    /// `ahjo upgrade` to the second build, sent `stops` at its steps
    /// (`<step>=<signal>`).
    fn upgrade_stopped(&self, stops: &str) -> Output {
        eprintln!("{:.1?} into the test: {stops}", begun().elapsed());
        let mut command = self.machine.command(&self.second.ahjo);
        command
            .args(["upgrade", "--json", "--unit", UNIT, "--timeout"])
            .args([HEALTHY_WITHIN, "--unit-dir"])
            .arg(self.machine.dir.join("units"))
            .env("AHJO_UPGRADE_STOPS", stops);
        command.output().unwrap()
    }

    fn journal(&self) -> PathBuf {
        self.machine.dir.join("xdg/ahjo/upgrade.json")
    }

    /// Everything is one build, nothing half-done is left, and each server
    /// runs the program in place and answers.
    async fn is_whole(&self, programs: &[String; 3], brain: u8, at: &str) {
        let machine = &self.machine;
        assert!(machine.programs() == *programs, "{at}: programs are mixed");
        assert_eq!(machine.leftovers(), Vec::<String>::new(), "{at}");
        assert!(!self.journal().exists(), "{at}: the journal is left");
        assert_eq!(health(&self.desk_at).await["status"], "ok", "{at}");
        let answered = health(&self.brain_at).await;
        assert_eq!(answered["version"], brain_version(brain), "{at}");
        assert_eq!(health(&machine.listen()).await["status"], "ok", "{at}");
        // The node that runs is the build in place, also where it was never
        // restarted and its own file has been replaced since.
        let runs = format!("/proc/{}/exe", machine.node_pid().unwrap());
        assert_eq!(digest(Path::new(&runs)), programs[0], "{at}: the node");
        let desk = machine.pid_of("ahjo-desk-main.service").unwrap();
        let runs = format!("/proc/{desk}/exe");
        assert_eq!(digest(Path::new(&runs)), programs[1], "{at}: the desk");
    }
}

/// A stop the upgrade hears, at any step before every server has answered,
/// puts everything back before the command ends; after that it finishes
/// (ahjo-y461).
#[tokio::test(flavor = "multi_thread")]
async fn an_upgrade_asked_to_stop_puts_everything_back_or_finishes() {
    let Some(all) = all_to_stop("ahjo-upgrade-stop").await else {
        return;
    };
    for stops in [
        "kept=TERM",
        "placed desk=HUP",
        "placed ahjo=TERM",
        "restarted ahjo-desk-main.service=INT",
        "answered ahjo-brain-main.service=HUP",
        "restarted ahjo-install-test.service=TERM",
        "answered ahjo-install-test.service=HUP",
    ] {
        let out = all.upgrade_stopped(stops);
        let said = all.machine.refused(&out, "upgrade_failed");
        let signal = stops.split_once('=').unwrap().1;
        assert!(said.contains(&format!("stopped (SIG{signal})")), "{said}");
        all.is_whole(&all.old, 1, stops).await;
    }
    shows(&all.machine, "alpha", "kept-42").await;

    let out = all.upgrade_stopped("held=TERM");
    all.machine.succeeded(&out);
    all.is_whole(&read_all(&all.second), 2, "held").await;
    shows(&all.machine, "alpha", "kept-42").await;
}

/// Kills an upgrade at each of `steps`, and has the next `ahjo upgrade`,
/// from the installed program and naming no build, put it right.
async fn killed_then_put_back(name: &str, steps: &[&str]) {
    let Some(all) = all_to_stop(name).await else {
        return;
    };
    for stops in steps {
        let out = all.upgrade_stopped(stops);
        assert_eq!(out.status.code(), None, "{stops}: {out:?}");
        assert!(all.journal().exists(), "{stops}");
        let listed = all
            .machine
            .product(&all.second.ahjo, &["installed", "--unit", UNIT]);
        let listed = all.machine.succeeded(&listed);
        let told = listed["stopped_upgrade"].as_str().unwrap_or_default();
        assert!(told.contains("stopped halfway"), "{stops}: {listed}");

        let mended = all
            .machine
            .succeeded(&all.machine.upgrade(&all.machine.installed(), &[]));
        let said = mended["summary"].as_str().unwrap();
        assert!(said.contains("was stopped before it was over"), "{said}");
        all.is_whole(&all.old, 1, stops).await;
    }
    shows(&all.machine, "alpha", "kept-42").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upgrade_killed_among_its_files_is_put_back_by_the_next_command() {
    let steps = [
        "noted=KILL",
        "kept=KILL",
        "placing=KILL",
        "placed desk=KILL",
        "placed brain=KILL",
        "placed ahjo=KILL",
    ];
    killed_then_put_back("ahjo-upgrade-kill-files", &steps).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upgrade_killed_among_its_restarts_is_put_back_by_the_next_command() {
    let steps = [
        "restarted ahjo-desk-main.service=KILL",
        "answered ahjo-brain-main.service=KILL",
        "restarted ahjo-install-test.service=KILL",
        "answered ahjo-install-test.service=KILL",
    ];
    killed_then_put_back("ahjo-upgrade-kill-restarts", &steps).await;
}

/// Stopped, and then killed while it puts everything back.
#[tokio::test(flavor = "multi_thread")]
async fn a_rollback_killed_midway_is_ended_by_the_next_command() {
    let steps = [
        "answered ahjo-install-test.service=TERM,stopped=KILL",
        "answered ahjo-install-test.service=TERM,files back=KILL",
        "answered ahjo-install-test.service=TERM,started ahjo-desk-main.service=KILL",
        "answered ahjo-install-test.service=TERM,started ahjo-install-test.service=KILL",
    ];
    killed_then_put_back("ahjo-upgrade-kill-rollback", &steps).await;
}

/// The machine goes down once the new files are in place and comes up on
/// them, and the command that puts the old ones back is killed too: the
/// next still starts every server on its old build.
#[tokio::test(flavor = "multi_thread")]
async fn a_repair_killed_too_is_ended_by_the_next_command() {
    let Some(all) = all_to_stop("ahjo-upgrade-kill-repair").await else {
        return;
    };
    for stops in ["read=KILL", "stopped=KILL", "files back=KILL"] {
        let out = all.upgrade_stopped("placed ahjo=KILL");
        assert_eq!(out.status.code(), None, "{out:?}");
        for service in [
            "ahjo-desk-main.service",
            "ahjo-brain-main.service",
            "ahjo-install-test.service",
        ] {
            all.machine.systemctl(&["restart", service]);
        }
        let out = all.upgrade_stopped(stops);
        assert_eq!(out.status.code(), None, "{stops}: {out:?}");
        let upgraded = all.machine.upgrade(&all.machine.installed(), &[]);
        all.machine.succeeded(&upgraded);
        all.is_whole(&all.old, 1, stops).await;
    }
}

/// While systemd does not answer, an upgrade that was killed is left as it
/// is, for the next command; a command line that does not read touches
/// nothing either.
#[tokio::test(flavor = "multi_thread")]
async fn a_repair_waits_for_systemd_and_for_a_command_that_reads() {
    let Some(all) = all_to_stop("ahjo-upgrade-kill-offline").await else {
        return;
    };
    let machine = &all.machine;
    let out = all.upgrade_stopped("placed brain=KILL");
    assert_eq!(out.status.code(), None, "{out:?}");
    let halfway = machine.programs();
    for wrong in [&["upgrade", "nosuch"][..], &["upgrade", "desk", "--watch"]] {
        let out = machine.product(&machine.installed(), wrong);
        assert_eq!(out.status.code(), Some(2), "{out:?}");
    }
    let offline = machine.dir.join("systemd/offline");
    std::fs::write(&offline, "").unwrap();
    let out = machine.upgrade(&machine.installed(), &[]);
    std::fs::remove_file(&offline).unwrap();
    let said = machine.refused(&out, "systemctl_failed");
    assert!(said.contains("tries again"), "{said}");
    assert!(machine.programs() == halfway, "it was touched");
    machine.succeeded(&machine.upgrade(&machine.installed(), &[]));
    all.is_whole(&all.old, 1, "offline").await;
}

/// An upgrade by hand is killed on a machine whose watch waits for its
/// node: the watch does not build on what that left, but puts it right,
/// and then takes the node's next build.
#[tokio::test(flavor = "multi_thread")]
async fn a_followers_watch_puts_a_killed_upgrade_right_before_it_updates() {
    let Some(home_tmux) = Server::start_in("ahjo-home-halfway") else {
        return;
    };
    let Some(tmux) = Server::start_in("ahjo-follower-halfway") else {
        return;
    };
    let (home, one, _) = a_home(&home_tmux);
    let follower = Machine::new(&tmux);
    follower.sees(&home, HOME_PEER);
    follower.succeeded(&follower.enroll(&home));
    assert!(follower.runs(&one));
    let mine = follower.deployable("mine");
    // Refused as busy while the watch is still at its first check.
    within(60, "the upgrade by hand to be killed", || {
        let mut command = follower.command(&mine);
        command
            .args(["upgrade", "--json", "--unit", UNIT, "--from"])
            .arg(&mine)
            .arg("--unit-dir")
            .arg(follower.dir.join("units"))
            .env("AHJO_UPGRADE_STOPS", "placed ahjo=KILL");
        let killed = command.output().unwrap().status.code().is_none();
        killed.then_some(())
    })
    .await;
    assert!(follower.runs(&mine));

    let (two, app_two) = (home.deployable("two"), home.app("app-two"));
    home.deploy(&two, &app_two);
    within(90, "the watch to update", || {
        (follower.runs(&two) && follower.follows()["last"]["outcome"] == "updated").then_some(())
    })
    .await;
    assert!(!follower.dir.join("xdg/ahjo/upgrade.json").exists());
    let log = follower
        .dir
        .join(format!("systemd/{UNIT}-follow.service.log"));
    let log = std::fs::read_to_string(log).unwrap();
    assert!(log.contains("was stopped before it was over"), "{log}");
    assert_eq!(follower.leftovers(), Vec::<String>::new());
    assert_eq!(health(&follower.listen()).await["status"], "ok");
}

/// Killed once everything had answered, the upgrade is finished by the next
/// command, which then does its own work and tells both.
#[tokio::test(flavor = "multi_thread")]
async fn an_upgrade_killed_once_it_held_is_finished_by_the_next_command() {
    let Some(all) = all_to_stop("ahjo-upgrade-kill-held").await else {
        return;
    };
    let machine = &all.machine;
    let out = all.upgrade_stopped("held=KILL");
    assert_eq!(out.status.code(), None, "{out:?}");
    let new = read_all(&all.second);
    let out = machine.product(&all.second.ahjo, &["uninstall", "desk", "main"]);
    let said = machine.succeeded(&out);
    let summary = said["summary"].as_str().unwrap();
    assert!(summary.contains("it stays, and is finished"), "{summary}");
    assert!(summary.contains("ahjo-desk-main.service"), "{summary}");
    assert!(!machine.placed("desk").exists());
    assert_eq!(digest(&machine.placed("ahjo")), new[0]);
    assert_eq!(digest(&machine.placed("brain")), new[2]);
    assert_eq!(machine.leftovers(), Vec::<String>::new());
    assert!(!all.journal().exists());
    assert_eq!(digest(&machine.handed_out("ahjo")), new[0]);
}

/// A program put in place since the upgrade was killed is of neither build:
/// it stays, and the rest goes back.
#[tokio::test(flavor = "multi_thread")]
async fn a_program_replaced_since_the_upgrade_was_killed_stays() {
    let Some(all) = all_to_stop("ahjo-upgrade-kill-replaced").await else {
        return;
    };
    let machine = &all.machine;
    let out = all.upgrade_stopped("placed ahjo=KILL");
    assert_eq!(out.status.code(), None, "{out:?}");
    let desk = machine.placed("desk");
    let mine = machine.dir.join("builds/mine");
    write_script(&mine, "#!/bin/sh\necho mine\n");
    std::fs::rename(&mine, &desk).unwrap();
    let said = machine.succeeded(&machine.upgrade(&machine.installed(), &[]));
    let summary = said["summary"].as_str().unwrap();
    assert!(summary.contains("is of neither build"), "{summary}");
    assert_eq!(std::fs::read(&desk).unwrap(), b"#!/bin/sh\necho mine\n");
    let now = machine.programs();
    assert_eq!((&now[0], &now[2]), (&all.old[0], &all.old[2]));
    assert_eq!(health(&machine.listen()).await["status"], "ok");
    assert_eq!(health(&all.brain_at).await["version"], brain_version(1));
}

/// The second of Swarm's files cannot go in after the Desk's, the Brain's
/// and ahjo did: nothing restarted, all three files back.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_cannot_go_in_puts_swarm_desk_and_brain_back() {
    let Some(all) = all_installed("ahjo-upgrade-back-file").await else {
        return;
    };
    let (machine, second, old) = (&all.machine, &all.second, &all.old);
    let pids = machine.pids();
    let not_a_file = machine.dir.join("builds/not-a-file");
    std::fs::create_dir(&not_a_file).unwrap();
    let out = machine.upgrade(&second.ahjo, &["--app", not_a_file.to_str().unwrap()]);
    let said = machine.refused(&out, "upgrade_failed");
    assert!(said.contains("in place failed"), "{said}");
    assert!(machine.programs() == *old);
    assert!(!machine.dir.join("root/bin/ahjo-swarm").exists());
    assert_eq!(machine.leftovers(), Vec::<String>::new());
    assert_eq!(machine.pids(), pids);
}

/// The Brain's restart fails after the Desk's new server answered: all
/// three are back, and Swarm's node never restarted.
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_that_fails_puts_swarm_desk_and_brain_back() {
    let Some(all) = all_installed("ahjo-upgrade-back-restart").await else {
        return;
    };
    let (machine, second, old) = (&all.machine, &all.second, &all.old);
    let pids = machine.pids();
    let fails = machine
        .dir
        .join("systemd/ahjo-brain-main.service.restart-fails");
    std::fs::write(&fails, "").unwrap();
    let out = machine.upgrade(&second.ahjo, &[]);
    std::fs::remove_file(&fails).unwrap();
    let said = machine.refused(&out, "upgrade_failed");
    assert!(said.contains("Ahjo Brain \"main\" 1.1.0 failed"), "{said}");
    assert!(machine.programs() == *old);
    assert_eq!(machine.leftovers(), Vec::<String>::new());
    assert_eq!(machine.node_pid(), pids[0], "the node restarted");
    assert_eq!(health(&all.brain_at).await["version"], brain_version(1));
    assert_eq!(health(&all.desk_at).await["status"], "ok");
}

/// Swarm's new build upgrades a stored relay file, then fails its health
/// check after the Desk's and the Brain's new servers answered: all three
/// are back, the relay file as the old build wrote it, and the session
/// lives on.
#[tokio::test(flavor = "multi_thread")]
async fn a_health_check_that_fails_puts_swarm_desk_brain_and_relay_files_back() {
    let Some(all) = all_installed("ahjo-upgrade-back-health").await else {
        return;
    };
    let (machine, second, old) = (&all.machine, &all.second, &all.old);
    let relays = machine.dir.join("xdg/ahjo/relays/relays");
    let d = relays.display();
    let broken = machine.dir.join("builds/broken-ahjo");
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
    let third = machine.builds("third", Some(&broken), 2);
    let out = machine.upgrade(
        &second.ahjo,
        // Long enough for the new Desk and Brain, which answer, on a
        // loaded runner; the broken node is waited out for all of it.
        &["--from", third.ahjo.to_str().unwrap(), "--timeout", "20"],
    );
    let said = machine.refused(&out, "upgrade_failed");
    assert!(said.contains("no healthy node"), "{said}");
    assert!(said.contains("with the 1 stored relay files"), "{said}");
    assert_eq!(
        std::fs::read_to_string(relays.join("x.relay.toml")).unwrap(),
        "old"
    );
    assert!(machine.programs() == *old);
    assert_eq!(machine.leftovers(), Vec::<String>::new());
    assert_eq!(health(&all.brain_at).await["version"], brain_version(1));
    assert_eq!(health(&all.desk_at).await["status"], "ok");
    assert_eq!(health(&machine.listen()).await["status"], "ok");
    shows(machine, "alpha", "kept-42").await;
}

/// The Brain's restart fails, and the Desk's new server will not stop:
/// the Desk is left on its new build, kept copy and all, and said so; the
/// others are back.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_will_not_stop_is_left_on_its_new_build_and_the_others_go_back() {
    let Some(all) = all_installed("ahjo-upgrade-back-stop").await else {
        return;
    };
    let (machine, second) = (&all.machine, &all.second);
    let fails = machine
        .dir
        .join("systemd/ahjo-brain-main.service.restart-fails");
    let desk_stop = machine
        .dir
        .join("systemd/ahjo-desk-main.service.stop-fails");
    std::fs::write(&fails, "").unwrap();
    std::fs::write(&desk_stop, "").unwrap();
    let out = machine.upgrade(&second.ahjo, &[]);
    std::fs::remove_file(&fails).unwrap();
    std::fs::remove_file(&desk_stop).unwrap();
    let said = machine.refused(&out, "upgrade_rollback_failed");
    assert!(said.contains("could not be stopped"), "{said}");
    assert!(said.contains("Ahjo Brain: Put 1.0.0 back"), "{said}");
    assert_eq!(machine.leftovers(), ["desk.previous"]);
    assert_eq!(health(&all.brain_at).await["version"], brain_version(1));
    assert_eq!(health(&all.desk_at).await["status"], "ok");
    shows(machine, "alpha", "kept-42").await;
}

/// A rollback that cannot bring a server back says what state each part
/// is in. Here the Desk's old build meets data the new one wrote in a newer
/// format: it refuses it, the data is left as it is, and the error says so
/// and names the build that reads it.
#[tokio::test(flavor = "multi_thread")]
async fn a_rollback_that_fails_says_what_each_is_and_leaves_newer_data_alone() {
    let Some(tmux) = Server::start_in("ahjo-upgrade-newer") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let first = machine.builds("first", None, 1);
    let (desk_at, brain_at) = machine.install_all(&first);
    let old = machine.programs();
    let second = machine.builds("second", None, 2);

    // The new Desk writes its records in a format no build here knows (PRAGMA
    // user_version, at byte 60 of the file) as it stops; the Brain's restart
    // fails.
    let records = machine
        .dir
        .join("home/.local/share/ahjo/desk/main/desk.sqlite");
    std::fs::write(
        machine.dir.join("systemd/ahjo-desk-main.service.on-stop"),
        format!(
            "printf '\\001\\000\\000\\000' | dd of='{}' bs=1 seek=60 count=4 conv=notrunc 2>/dev/null\n",
            records.display()
        ),
    )
    .unwrap();
    std::fs::write(
        machine
            .dir
            .join("systemd/ahjo-brain-main.service.restart-fails"),
        "",
    )
    .unwrap();
    // The old Desk, which never answers, is waited for this long.
    let out = machine.upgrade(&second.ahjo, &["--timeout", "20"]);
    let said = machine.refused(&out, "upgrade_rollback_failed");
    assert!(said.contains("Ahjo Brain \"main\" 1.1.0 failed"), "{said}");
    assert!(said.contains("(newer_data)"), "{said}");
    assert!(said.contains("the data is left as it is"), "{said}");
    assert!(said.contains("Ahjo Brain: Put 1.0.0 back"), "{said}");
    assert!(said.contains("\"main\" serves again"), "{said}");

    // The old programs are back; the Desk's server refused its data and
    // said so, and the data is as the new build left it.
    assert!(machine.programs() == old);
    let log =
        std::fs::read_to_string(machine.dir.join("systemd/ahjo-desk-main.service.log")).unwrap();
    assert!(log.contains("(newer_data)"), "{log}");
    let bytes = std::fs::read(&records).unwrap();
    assert_eq!(bytes[60..64], [1, 0, 0, 0]);
    let desk = ahjo_node_kit::NodeClient::new(Some(&format!("http://{desk_at}/"))).unwrap();
    let asked = desk.request(axum::http::Method::GET, "/api/health", None, None);
    assert!(asked.await.is_err(), "the old desk serves the newer data");
    assert_eq!(health(&brain_at).await["version"], brain_version(1));
    assert_eq!(health(&machine.listen()).await["status"], "ok");
}

/// A machine two releases behind catches up in one run, its Desk with it;
/// a release that carries no desk while one is installed changes nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_machine_two_releases_behind_catches_up_in_one_run() {
    let Some(tmux) = Server::start_in("ahjo-release-all") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let signer = key();
    let client = machine.carrying("client", &signer.pk);
    machine.succeeded(&machine.install(&client));
    let root = machine.dir.join("root");
    let at = another_address();
    let desk = desk_program();
    let args = [
        "install",
        "desk",
        "main",
        "--root",
        root.to_str().unwrap(),
        "--timeout",
        HEALTHY_WITHIN,
        "--listen",
        &at,
        "--from",
        desk.to_str().unwrap(),
    ];
    machine.succeeded(&machine.product(&client, &args));
    let desk_pid = machine.pid_of("ahjo-desk-main.service");

    // Without a desk in it, the release is refused before anything changes.
    let bare = later(1);
    machine.publish(&bare, &signer, &machine.never_run(), b"app");
    let before = machine.state();
    let said = machine.refused(&machine.upgrade_to(&bare), "no_binary");
    assert!(said.contains("Ahjo Desk is installed here"), "{said}");
    assert_eq!(machine.state(), before);

    let shipped = machine.carrying("shipped", &signer.pk);
    let newest = later(2);
    machine.publish_with(&newest, &signer, &shipped, b"the app", &[("desk", &desk)]);
    machine.make_latest(&newest);
    let upgraded = machine.succeeded(&machine.upgrade_to("latest"));
    assert_eq!(upgraded["release"], newest.as_str());
    assert!(same_bytes(&machine.installed(), &shipped));
    assert_ne!(machine.pid_of("ahjo-desk-main.service"), desk_pid);
    assert_eq!(health(&at).await["product"], "desk");
}

// Machines that follow a node (ahjo-ssz1.15). The home and the follower are
// two scratch machines, each with its own HOME, units, node and tmux, on
// loopback. `tailscale whois` is a fake that names the peer holding an
// address from the follower's `peers` file, so which machine is taken for
// the node is the test's to say.

/// `tailscale whois --json <ip>`: the peer `$FAKE_PEERS` names for `ip` on
/// a line `<ip> <name>`, or no peer.
const FAKE_TAILSCALE: &str = r#"#!/bin/sh
[ "$1" = whois ] || { echo "fake tailscale: only whois" >&2; exit 2; }
ip=$3
name=$(awk -v ip="$ip" '$1 == ip { print $2 }' "$FAKE_PEERS" 2>/dev/null)
[ -n "$name" ] || { echo "no match for IP:port" >&2; exit 1; }
printf '{"Node":{"ID":1,"Name":"%s","Addresses":["%s/32"]},"UserProfile":{"LoginName":"user@example.com"}}\n' "$name" "$ip"
"#;

/// The home's name on the fake tailnet.
const HOME_PEER: &str = "home.tail.ts.net";

/// Waits up to `seconds` for `check`: a follower's update fetches and puts
/// in several copies of a debug build, which a busy runner takes a while
/// over.
async fn within<T>(seconds: u64, what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
}

impl Machine {
    /// A build of ahjo at `builds/<name>/ahjo` whose bytes differ from every
    /// other build by `name`, as another commit's do: this ahjo with `name`
    /// after its end, which an ELF loader does not read.
    fn deployable(&self, name: &str) -> PathBuf {
        let dir = self.dir.join("builds").join(name);
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("ahjo");
        let made = Command::new("sh")
            .arg("-c")
            .arg(r#"cp "$1" "$2" && printf '\n%s\n' "$3" >> "$2""#)
            .args(["sh", AHJO])
            .arg(&path)
            .arg(name)
            .status()
            .unwrap();
        assert!(made.success(), "making {}", path.display());
        path
    }

    /// An ahjo-swarm at `builds/<name>/ahjo-swarm`: a program that runs a
    /// while, saying `name`, as an app open on the desktop does.
    fn app(&self, name: &str) -> PathBuf {
        let path = self.dir.join("builds").join(name).join("ahjo-swarm");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        write_script(&path, format!("#!/bin/sh\n# {name}\nexec sleep 600\n"));
        path
    }

    fn url(&self) -> String {
        format!("http://{}", self.listen())
    }

    /// The fake tailnet, as this machine sees it: `node`'s address is held
    /// by the peer `name`.
    fn sees(&self, node: &Machine, name: &str) {
        std::fs::write(
            self.dir.join("peers"),
            format!("{} {name}.\n", node.listen.ip()),
        )
        .unwrap();
    }

    /// `ahjo install --follow <node>` from this test's ahjo, with the
    /// scratch flags.
    fn enroll(&self, node: &Machine) -> Output {
        let root = self.dir.join("root");
        let config = self.dir.join("config.toml");
        self.ahjo(
            Path::new(AHJO),
            "install",
            &[
                "--follow",
                &node.url(),
                "--root",
                root.to_str().unwrap(),
                "--listen",
                &self.listen(),
                "--config",
                config.to_str().unwrap(),
            ],
        )
    }

    /// The node puts in `build` and `app`, as a deploy does.
    fn deploy(&self, build: &Path, app: &Path) {
        self.succeeded(&self.ahjo(build, "upgrade", &["--app", app.to_str().unwrap()]));
    }

    fn follows(&self) -> Value {
        let text = std::fs::read(self.dir.join("xdg/ahjo/follow.json")).unwrap();
        serde_json::from_slice(&text).unwrap()
    }

    fn watch_pid(&self) -> Option<u32> {
        self.pid_of(&format!("{UNIT}-follow.service"))
    }

    fn runs(&self, build: &Path) -> bool {
        same_bytes(&self.installed(), build)
    }

    /// The machines that install from this one, as its `ahjo installed`
    /// lists them.
    fn machines(&self) -> Vec<Value> {
        let listed =
            self.succeeded(&self.product(&self.installed(), &["installed", "--unit", UNIT]));
        listed["machines"].as_array().cloned().unwrap_or_default()
    }

    /// `systemctl --user <args>` through this machine's fake systemd.
    fn systemctl(&self, args: &[&str]) {
        let mut command = self.command(Path::new("systemctl"));
        assert!(command.arg("--user").args(args).status().unwrap().success());
    }
}

/// A node that has put in a build of its own hands out its Linux build and
/// the script that installs it.
fn a_home(tmux: &Server) -> (Machine, PathBuf, PathBuf) {
    let home = Machine::new(tmux);
    home.succeeded(&home.install(&home.build("first")));
    let (build, app) = (home.deployable("one"), home.app("app-one"));
    home.deploy(&build, &app);
    (home, build, app)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_machine_installs_from_its_node_with_one_line_and_then_updates_by_itself() {
    let Some(home_tmux) = Server::start_in("ahjo-home") else {
        return;
    };
    let Some(tmux) = Server::start_in("ahjo-follower") else {
        return;
    };
    tmux.new_session("alpha", 100, 30);
    let (home, one, app_one) = a_home(&home_tmux);

    // The node hands out what it put in, and waits on a request for
    // another manifest while it has none.
    let (status, body) = get(&home.listen(), "/apps/linux");
    assert_eq!(status, 200);
    let manifest: Value = serde_json::from_slice(&body).unwrap();
    let names: Vec<&str> = (manifest["files"].as_array().unwrap().iter())
        .map(|file| file["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["ahjo", "ahjo-swarm"], "{manifest}");
    let client =
        ahjo_node_kit::NodeClient::new(Some(&format!("http://{}/", home.listen()))).unwrap();
    let (_, tag) = (client.request(axum::http::Method::GET, "/apps/linux", None, None))
        .await
        .unwrap();
    let asked = std::time::Instant::now();
    let path = format!("/apps/linux?unless={}&wait=1", tag.trim_matches('"'));
    let (_, again) = (client.request(axum::http::Method::GET, &path, None, None))
        .await
        .unwrap();
    assert_eq!(again, tag);
    assert!(asked.elapsed() >= std::time::Duration::from_secs(1));

    // One line on the other machine, with its real curl.
    let follower = Machine::new(&tmux);
    std::fs::remove_file(follower.dir.join("fakebin/curl")).unwrap();
    follower.sees(&home, HOME_PEER);
    let root = follower.dir.join("root");
    let config = follower.dir.join("config.toml");
    let units = follower.dir.join("units");
    let line = format!(
        "curl -fsS {}/install.sh | sh -s -- --root '{}' --listen {} --config '{}' --unit {UNIT} \
         --unit-dir '{}' --timeout {HEALTHY_WITHIN} --json",
        home.url(),
        root.display(),
        follower.listen(),
        config.display(),
        units.display()
    );
    let installed = follower.succeeded(
        &follower
            .command(Path::new("sh"))
            .args(["-c", &line])
            .output()
            .unwrap(),
    );
    assert_eq!(installed["follows"], home.url(), "{installed}");
    assert!(
        follower.runs(&one),
        "the follower does not run the node's build"
    );
    let app = follower.installed().with_file_name("ahjo-swarm");
    assert_eq!(
        std::fs::read(&app).unwrap(),
        std::fs::read(&app_one).unwrap()
    );
    let record = follower.follows();
    assert_eq!(record["peer"], HOME_PEER, "{record}");
    assert_eq!(record["automatic"], true);
    let watch = follower.watch_pid().expect("the watch unit runs");
    // A machine that follows a node hands out no build of its own.
    assert!(!follower.apps().join("linux").exists());

    send(&follower, "alpha", "echo before-$((6*7))").await;
    shows(&follower, "alpha", "before-42").await;
    let pane = tmux.display("alpha", "#{pane_pid}");
    let node = follower.node_pid().unwrap();
    // The app is open while the update comes.
    let mut open = Stopped(
        Command::new(&app)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );

    // A deploy on the node: the follower takes it by itself.
    let (two, app_two) = (home.deployable("two"), home.app("app-two"));
    home.deploy(&two, &app_two);
    within(90, "the follower to run the node's new build", || {
        (follower.runs(&two) && follower.follows()["last"]["outcome"] == "updated").then_some(())
    })
    .await;
    assert_eq!(
        std::fs::read(&app).unwrap(),
        std::fs::read(&app_two).unwrap()
    );
    assert_ne!(follower.node_pid(), Some(node), "the node did not restart");
    assert_eq!(health(&follower.listen()).await["status"], "ok");
    // The open app runs on as it was, and starts as the new one next time.
    assert!(
        open.0.try_wait().unwrap().is_none(),
        "the update stopped the app"
    );
    open.0.kill().unwrap();
    // The session, its process and its screen, through the new node.
    assert_eq!(tmux.display("alpha", "#{pane_pid}"), pane);
    shows(&follower, "alpha", "before-42").await;
    send(&follower, "alpha", "echo after-$((6*7))").await;
    shows(&follower, "alpha", "after-42").await;
    // The watch goes on, as the new build, in the same process.
    assert_eq!(follower.watch_pid(), Some(watch));
    // The node lists the machine as it reported after the update: current,
    // updating by itself, with its products.
    let reported = within(30, "the follower's report on its node", || {
        (home.machines().into_iter()).find(|m| m["last"]["outcome"] == "updated")
    })
    .await;
    assert_eq!(reported["state"], "current", "{reported}");
    assert_eq!(reported["automatic"], true, "{reported}");
    assert!(
        (reported["products"].as_array().unwrap().iter())
            .any(|p| p["product"] == "swarm" && p["version"] == ahjo_node_kit::VERSION),
        "{reported}"
    );

    let listed = follower
        .succeeded(&follower.product(&follower.installed(), &["installed", "--unit", UNIT]));
    let summary = listed["summary"].as_str().unwrap();
    assert!(
        summary.contains(&format!(
            "Follows {} ({HOME_PEER}), updating by itself.",
            home.url()
        )),
        "{summary}"
    );
    // Uninstall takes the following away with the rest, once the watch has
    // let go of a look at its node.
    within(60, "the watch to let go", || {
        let out = follower.ahjo(&follower.installed(), "uninstall", &[]);
        let busy = String::from_utf8_lossy(&out.stderr).contains("upgrade_busy");
        (!busy).then(|| follower.succeeded(&out))
    })
    .await;
    assert!(follower.watch_pid().is_none());
    assert!(!follower.dir.join("xdg/ahjo/follow.json").exists());
    assert!(!units.join(format!("{UNIT}-follow.service")).exists());
}

/// `sh -c "curl -fsS <node>/install.sh | sh -s -- <the scratch flags>"` on
/// `machine`, with its real curl.
fn the_line(machine: &Machine, node: &Machine) -> Output {
    let _ = std::fs::remove_file(machine.dir.join("fakebin/curl"));
    let line = format!(
        "curl -fsS {}/install.sh | sh -s -- --root '{}' --listen {} --config '{}' --unit {UNIT} \
         --unit-dir '{}' --timeout {HEALTHY_WITHIN} --json",
        node.url(),
        machine.dir.join("root").display(),
        machine.listen(),
        machine.dir.join("config.toml").display(),
        machine.dir.join("units").display()
    );
    (machine.command(Path::new("sh")).args(["-c", &line]))
        .output()
        .unwrap()
}

/// A node just installed, with no upgrade since, hands out the build it
/// runs, so the one line follows it at once; a node that follows another
/// hands out none, and the line against it fails with the node's words
/// (ahjo-p1nq).
#[tokio::test(flavor = "multi_thread")]
async fn a_node_just_installed_can_be_followed_and_one_that_follows_says_why_not() {
    let Some(home_tmux) = Server::start_in("ahjo-home-fresh") else {
        return;
    };
    let Some(tmux) = Server::start_in("ahjo-follower-fresh") else {
        return;
    };
    let home = Machine::new(&home_tmux);
    let first = home.build("first");
    let app = home.app("app-first");
    let installed = home.succeeded(&home.install_with(&first, &["--app", app.to_str().unwrap()]));
    let summary = installed["summary"].as_str().unwrap();
    assert!(summary.contains("hands out this build"), "{summary}");
    let (status, body) = get(&home.listen(), "/apps/linux");
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    let manifest: Value = serde_json::from_slice(&body).unwrap();
    let names: Vec<&str> = (manifest["files"].as_array().unwrap().iter())
        .map(|file| file["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["ahjo", "ahjo-swarm"], "{manifest}");
    assert_eq!(manifest["files"][0]["sha256"], digest(&first), "{manifest}");
    // Installing again changes nothing, the handout included.
    let again = home.succeeded(&home.install(&home.installed()));
    assert_eq!(again["changed"], false, "{again}");

    let follower = Machine::new(&tmux);
    follower.sees(&home, HOME_PEER);
    let followed = follower.succeeded(&the_line(&follower, &home));
    assert_eq!(followed["follows"], home.url(), "{followed}");
    assert!(follower.runs(&first));
    assert!(!follower.apps().join("linux").exists());

    // The follower hands out nothing: the line against it says so and
    // fails, and installs nothing.
    let third = Machine::new(&home_tmux);
    third.sees(&follower, "follower.tail.ts.net");
    let out = the_line(&third, &follower);
    let said = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(6), "{said}");
    assert!(
        said.contains(&format!(
            "install.sh: error: nothing was installed: {} answers: the Ahjo node here",
            follower.url()
        )) && said.contains("keeps no linux apps")
            && said.contains("ahjo install puts the build it runs in place"),
        "{said}"
    );
    assert!(!third.installed().exists());
}

/// An upgrade that could not hand out its build says how to, and ahjo
/// install then hands it out, so the machines that follow take it
/// (ahjo-x6hj).
#[tokio::test(flavor = "multi_thread")]
async fn a_build_an_upgrade_could_not_hand_out_is_handed_out_by_install_again() {
    let Some(tmux) = Server::start_in("ahjo-handout-again") else {
        return;
    };
    let home = Machine::new(&tmux);
    home.succeeded(&home.install(&home.build("first")));
    let before = get(&home.listen(), "/apps/linux");
    assert_eq!(before.0, 200);

    // The handout's folder cannot be written to.
    let linux = home.apps().join("linux");
    let mode = |m| {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&linux, std::fs::Permissions::from_mode(m)).unwrap();
    };
    mode(0o555);
    let two = home.deployable("two");
    let upgraded = home.ahjo(&two, "upgrade", &[]);
    mode(0o755);
    let upgraded = home.succeeded(&upgraded);
    let summary = upgraded["summary"].as_str().unwrap();
    assert!(
        summary.contains("It does not hand out this build")
            && summary.contains("ahjo install hands this one out"),
        "{summary}"
    );
    assert_eq!(get(&home.listen(), "/apps/linux"), before);

    let installed = home.succeeded(&home.install(&home.installed()));
    assert_eq!(installed["changed"], true, "{installed}");
    let (status, body) = get(&home.listen(), "/apps/linux");
    assert_eq!(status, 200);
    let manifest: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(manifest["files"][0]["name"], "ahjo", "{manifest}");
    assert_eq!(manifest["files"][0]["sha256"], digest(&two), "{manifest}");

    // A copy handed out that is not what its manifest says is handed out
    // again too.
    let kept = home.handed_out("ahjo");
    // Replaced, not written into: the copy handed out is the installed
    // program's own file.
    std::fs::remove_file(&kept).unwrap();
    std::fs::write(&kept, "damaged").unwrap();
    let installed = home.succeeded(&home.install(&home.installed()));
    assert_eq!(installed["changed"], true, "{installed}");
    assert_eq!(digest(&kept), digest(&two));
}

/// The build a node hands out is in its data folder, and is the installed
/// programs' own files, not a second copy of some 150 MB: install and each
/// upgrade link them there (ahjo-pwj6).
#[tokio::test(flavor = "multi_thread")]
async fn a_node_hands_out_its_programs_from_its_data_folder_without_a_second_copy() {
    let Some(tmux) = Server::start_in("ahjo-handout-links") else {
        return;
    };
    let home = Machine::new(&tmux);
    let app = home.app("app-first");
    home.succeeded(&home.install_with(&home.build("first"), &["--app", app.to_str().unwrap()]));
    let installed_app = home.installed().with_file_name("ahjo-swarm");
    let linked = || {
        assert!(one_file(&home.handed_out("ahjo"), &home.installed()));
        assert!(one_file(&home.handed_out("ahjo-swarm"), &installed_app));
    };
    linked();
    assert!(
        !home.dir.join("root/apps").exists(),
        "handed out beside the binaries"
    );
    let manifest = |listen: &str| -> Value {
        let (status, body) = get(listen, "/apps/linux");
        assert_eq!(status, 200);
        serde_json::from_slice(&body).unwrap()
    };
    let shown = manifest(&home.listen());
    assert_eq!(
        shown["files"][0]["sha256"],
        digest(&home.installed()),
        "{shown}"
    );

    // An upgrade links its build in turn, and only that one is kept.
    let (two, app_two) = (home.deployable("two"), home.app("app-two"));
    home.deploy(&two, &app_two);
    linked();
    let shown = manifest(&home.listen());
    assert_eq!(shown["files"][0]["sha256"], digest(&two), "{shown}");
    let versions: Vec<_> = std::fs::read_dir(home.apps().join("linux"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(versions, [ahjo_node_kit::VERSION], "{versions:?}");
}

/// A node whose `[node] apps` names a folder hands out its build from
/// there: install and upgrade put it where the node looks, and uninstall
/// takes it away (ahjo-ytfy).
#[tokio::test(flavor = "multi_thread")]
async fn a_node_hands_out_its_build_from_the_folder_its_config_names() {
    let Some(tmux) = Server::start_in("ahjo-handout-named") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let config = machine.dir.join("config.toml");
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(
        &config,
        text.replace("[node]\n", "[node]\napps = \"handout\"\n"),
    )
    .unwrap();
    let folder = machine.dir.join("handout");
    machine.succeeded(&machine.install(&machine.build("first")));
    assert_eq!(get(&machine.listen(), "/apps/linux").0, 200);
    let ahjo = folder.join(format!("linux/{}/ahjo", ahjo_node_kit::VERSION));
    assert!(one_file(&ahjo, &machine.installed()));
    assert!(!machine.apps().exists());

    let two = machine.deployable("two");
    machine.succeeded(&machine.ahjo(&two, "upgrade", &[]));
    let (status, body) = get(&machine.listen(), "/apps/linux");
    assert_eq!(status, 200);
    let manifest: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(manifest["files"][0]["sha256"], digest(&two), "{manifest}");
    assert!(one_file(&ahjo, &machine.installed()));

    machine.succeeded(&machine.ahjo(&machine.installed(), "uninstall", &[]));
    assert!(!folder.exists(), "uninstall left what the node handed out");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_follower_turned_off_stays_put_and_catches_up_when_turned_on() {
    let Some(home_tmux) = Server::start_in("ahjo-home-off") else {
        return;
    };
    let Some(tmux) = Server::start_in("ahjo-follower-off") else {
        return;
    };
    let (home, one, _) = a_home(&home_tmux);
    let follower = Machine::new(&tmux);
    follower.sees(&home, HOME_PEER);
    follower.succeeded(&follower.enroll(&home));
    assert!(follower.runs(&one));

    // Turned off here: nothing watches the node, so a deploy leaves the
    // machine as it is.
    let off = follower.succeeded(&follower.ahjo(
        &follower.installed(),
        "upgrade",
        &["--automatic", "off"],
    ));
    assert_eq!(off["automatic"], false, "{off}");
    assert!(follower.watch_pid().is_none(), "the watch still runs");
    assert_eq!(follower.follows()["automatic"], false);
    // A watch that read it first ends by itself, and systemd would start it
    // again each minute: turning updates off stops that too.
    let watch = format!("{UNIT}-follow.service");
    follower.systemctl(&["start", &watch]);
    let pid = follower.watch_pid().unwrap();
    within(30, "the watch to end by itself", || {
        (!Path::new(&format!("/proc/{pid}")).exists()).then_some(())
    })
    .await;
    follower.succeeded(&follower.ahjo(&follower.installed(), "upgrade", &["--automatic", "off"]));
    assert!(
        follower.watch_pid().is_none(),
        "systemd still starts the watch again"
    );
    let (two, app_two) = (home.deployable("two"), home.app("app-two"));
    home.deploy(&two, &app_two);
    assert!(follower.runs(&one), "a follower turned off updated");

    // On again, it catches up at once.
    follower.succeeded(&follower.ahjo(&follower.installed(), "upgrade", &["--automatic", "on"]));
    within(90, "the follower to catch up when turned on", || {
        (follower.runs(&two) && follower.follows()["last"]["outcome"] == "updated").then_some(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_follower_that_was_off_catches_up_when_it_starts() {
    let Some(home_tmux) = Server::start_in("ahjo-home-was-off") else {
        return;
    };
    let Some(tmux) = Server::start_in("ahjo-follower-was-off") else {
        return;
    };
    let (home, one, _) = a_home(&home_tmux);
    let follower = Machine::new(&tmux);
    follower.sees(&home, HOME_PEER);
    follower.succeeded(&follower.enroll(&home));
    assert!(follower.runs(&one));

    // The machine is off: its watch does not run while the node moves on.
    let watch = format!("{UNIT}-follow.service");
    follower.systemctl(&["stop", &watch]);
    let (two, app_two) = (home.deployable("two"), home.app("app-two"));
    home.deploy(&two, &app_two);
    assert!(follower.runs(&one));
    // It starts again, and catches up.
    follower.systemctl(&["start", &watch]);
    within(90, "the follower that was off to catch up", || {
        (follower.runs(&two) && follower.follows()["last"]["outcome"] == "updated").then_some(())
    })
    .await;
    // By hand, nothing is left to do, once the watch has let go of the
    // update: till then one by hand is refused as busy.
    let current = within(60, "the watch to let go", || {
        let out = follower.ahjo(&follower.installed(), "upgrade", &[]);
        let busy = String::from_utf8_lossy(&out.stderr).contains("upgrade_busy");
        (!busy).then(|| follower.succeeded(&out))
    })
    .await;
    assert_eq!(current["changed"], false, "{current}");
}

/// ahjo-g8x0: a follower that serves a brain takes the model its node
/// searches with, whole, and only where a brain is served.
#[tokio::test(flavor = "multi_thread")]
async fn a_follower_that_serves_a_brain_takes_its_nodes_model() {
    let Some(home_tmux) = Server::start_in("ahjo-home-model") else {
        return;
    };
    let Some(tmux) = Server::start_in("ahjo-follower-model") else {
        return;
    };
    let (home, follower) = (Machine::new(&home_tmux), Machine::new(&tmux));
    let first = home.brain_build("first", 1);
    home.succeeded(&home.install_brain_build(&first, &["--listen", &another_address()]));
    home.succeeded(&home.install(&first.ahjo));
    // An older follower refuses a build whose `files` name one it does not
    // know, and reads past what else the manifest says.
    let manifest = std::fs::read(home.handed_out("manifest.json")).unwrap();
    let manifest: Value = serde_json::from_slice(&manifest).unwrap();
    let names = |list: &str| -> Vec<&str> {
        let files = manifest[list].as_array().unwrap();
        files.iter().map(|f| f["name"].as_str().unwrap()).collect()
    };
    assert_eq!(names("model"), MODEL);
    let known = ahjo_core::apps::LINUX;
    assert!(names("files").iter().all(|name| known.contains(name)));

    follower.sees(&home, HOME_PEER);
    follower.succeeded(&follower.enroll(&home));
    let off = ["--automatic", "off"];
    follower.succeeded(&follower.ahjo(&follower.installed(), "upgrade", &off));
    assert_eq!(follower.model_says(), vec![], "no brain is served there");
    let old = follower.brain_build("old", 1);
    let at = another_address();
    follower.succeeded(&follower.install_brain_build(&old, &["--listen", &at]));
    assert_eq!(follower.model_says(), model_of("old"));

    // A new model, but for one file that the follower has already.
    let kept = follower.model().join("tokenizer.json");
    let second = home.brain_build("second", 2);
    std::fs::write(
        second.brain.with_file_name("brain-model/tokenizer.json"),
        "old",
    )
    .unwrap();
    home.succeeded(&home.ahjo(&second.ahjo, "upgrade", &[]));
    let upgraded = follower.succeeded(&follower.ahjo(&follower.installed(), "upgrade", &[]));
    assert_eq!(upgraded["changed"], true, "{upgraded}");
    assert_eq!(follower.model_says(), home.model_says());
    assert_eq!(std::fs::read(&kept).unwrap(), b"old");
    let model = follower.model().join("model.onnx");
    assert_eq!(std::fs::read(&model).unwrap(), b"second");
    let again = follower.succeeded(&follower.ahjo(&follower.installed(), "upgrade", &[]));
    assert_eq!(again["changed"], false, "{again}");

    // One of the user's own stays, and is no reason to upgrade again.
    std::fs::write(&model, "theirs").unwrap();
    let again = follower.succeeded(&follower.ahjo(&follower.installed(), "upgrade", &[]));
    assert_eq!(again["changed"], false, "{again}");
    assert_eq!(std::fs::read(&model).unwrap(), b"theirs");
    let said = |upgraded: &Value, what: &str| {
        let summary = upgraded["summary"].as_str().unwrap();
        assert!(summary.contains(what), "{summary}");
    };
    said(&again, &format!("{} is not replaced", model.display()));

    // Nor is one whose files this ahjo does not know, while the programs are.
    std::fs::write(&model, "second").unwrap();
    let third = home.brain_build("third", 2);
    home.succeeded(&home.ahjo(&third.ahjo, "upgrade", &[]));
    let manifest = home.handed_out("manifest.json");
    let known = std::fs::read_to_string(&manifest).unwrap();
    let other = known.replace("\"model.onnx\"", "\"model-3.onnx\"");
    std::fs::write(&manifest, other).unwrap();
    let upgraded = follower.succeeded(&follower.ahjo(&follower.installed(), "upgrade", &[]));
    assert_eq!(upgraded["changed"], true, "{upgraded}");
    said(&upgraded, "of other files than this ahjo knows");
    assert_eq!(std::fs::read(&model).unwrap(), b"second");

    // The node's model written into is not what it hands out: its manifest
    // would be wrong, and no follower would take its programs.
    std::fs::write(home.model().join("model.onnx"), "edited").unwrap();
    assert_eq!(
        std::fs::read(home.handed_out("model.onnx")).unwrap(),
        b"third"
    );
}

/// `upgrade brain --from` a program with no `ahjo` of its build at hand
/// leaves the one the products have, which may be newer than the one running.
#[tokio::test(flavor = "multi_thread")]
async fn a_products_upgrade_leaves_ahjo_when_none_of_its_build_is_there() {
    let Some(tmux) = Server::start_in("ahjo-none-beside") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let first = machine.brain_build("first", 1);
    machine.succeeded(&machine.install_brain_build(&first, &["--listen", &another_address()]));
    let second = machine.brain_build("second", 2);
    std::fs::remove_file(&second.ahjo).unwrap();
    let running = machine.build("running");
    let from = ["upgrade", "brain", "--timeout", HEALTHY_WITHIN, "--from"];
    let from = [&from[..], &[second.brain.to_str().unwrap()]].concat();
    let upgraded = machine.succeeded(&machine.product(&running, &from));
    assert!(same_bytes(&machine.placed("brain"), &second.brain));
    let ahjo = machine.placed("ahjo");
    assert!(same_bytes(&ahjo, &first.ahjo));
    let summary = upgraded["summary"].as_str().unwrap();
    let left = format!("Left {} as it was", ahjo.display());
    assert!(summary.contains(&left), "{summary}");

    // Where none is there, that is what it says.
    std::fs::remove_file(&ahjo).unwrap();
    let third = machine.brain_build("third", 1);
    std::fs::remove_file(&third.ahjo).unwrap();
    let from = [&from[..5], &[third.brain.to_str().unwrap()]].concat();
    let upgraded = machine.succeeded(&machine.product(&running, &from));
    let summary = upgraded["summary"].as_str().unwrap();
    assert!(summary.contains("No ahjo was installed"), "{summary}");
    assert!(!ahjo.exists());
}

/// The one `ahjo` of the products stays the one install recorded when the
/// user changed it, whatever folder the first product is in.
#[tokio::test(flavor = "multi_thread")]
async fn a_changed_ahjo_is_left_and_no_other_is_put_elsewhere() {
    let Some(tmux) = Server::start_in("ahjo-changed-elsewhere") else {
        return;
    };
    let machine = Machine::new(&tmux);
    let first = machine.brain_build("first", 1);
    let brain_file = machine.dir.join("xdg/ahjo/brain/main.toml");
    std::fs::create_dir_all(brain_file.parent().unwrap()).unwrap();
    std::fs::write(&brain_file, "[lamps]\nroom = \"hall\"\n").unwrap();
    let install = |product: &str, program: &Path, root: &str| {
        let (root, at) = (machine.dir.join(root), another_address());
        let mut args = vec!["install", product, "main", "--timeout", HEALTHY_WITHIN];
        args.extend(["--root", root.to_str().unwrap(), "--listen", &at]);
        args.extend(["--from", program.to_str().unwrap()]);
        machine.succeeded(&machine.product(&first.ahjo, &args))
    };
    // The product an upgrade takes first is the one apart from `ahjo`.
    let mut programs = [("brain", &first.brain), ("desk", &first.desk)];
    if ahjo_node_kit::product::PRODUCTS[0].name == "brain" {
        programs.reverse();
    }
    install(programs[0].0, programs[0].1, "root");
    let ahjo = machine.placed("ahjo");
    std::fs::write(&ahjo, "theirs").unwrap();
    install(programs[1].0, programs[1].1, "root-2");
    let elsewhere = machine.dir.join("root-2/bin/ahjo");
    assert!(!elsewhere.exists(), "install put another");

    let second = machine.brain_build("second", 2);
    let upgraded = machine.succeeded(&machine.ahjo(&second.ahjo, "upgrade", &[]));
    let summary = upgraded["summary"].as_str().unwrap();
    let left = format!("Left {}: it changed since", ahjo.display());
    assert!(summary.contains(&left), "{summary}");
    assert!(!elsewhere.exists(), "the upgrade put another");
    assert_eq!(std::fs::read(&ahjo).unwrap(), b"theirs");
    let record = std::fs::read_to_string(machine.dir.join("xdg/ahjo/installed-ahjo.json"));
    assert!(record.unwrap().contains(ahjo.to_str().unwrap()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_follower_takes_nothing_its_node_did_not_send() {
    let Some(home_tmux) = Server::start_in("ahjo-home-refuse") else {
        return;
    };
    let Some(tmux) = Server::start_in("ahjo-follower-refuse") else {
        return;
    };
    let (home, _, _) = a_home(&home_tmux);
    let follower = Machine::new(&tmux);

    // An address no tailnet peer holds is no node to follow.
    let refused = follower.refused(&follower.enroll(&home), "not_a_peer");
    assert!(refused.contains("not a node on the tailnet"), "{refused}");
    assert!(!follower.installed().exists());
    assert!(!follower.unit_file().exists());

    follower.sees(&home, HOME_PEER);
    follower.succeeded(&follower.enroll(&home));
    follower.succeeded(&follower.ahjo(&follower.installed(), "upgrade", &["--automatic", "off"]));
    let before = follower.state();

    // A changed file: the manifest check refuses it before anything moves.
    let (two, app_two) = (home.deployable("two"), home.app("app-two"));
    home.deploy(&two, &app_two);
    let kept = home.handed_out("ahjo");
    let mut bytes = std::fs::read(&kept).unwrap();
    bytes.extend_from_slice(b"changed");
    std::fs::remove_file(&kept).unwrap();
    std::fs::write(&kept, bytes).unwrap();
    let out = follower.ahjo(&follower.installed(), "upgrade", &[]);
    let said = follower.refused(&out, "follow_file_bad");
    assert!(
        said.contains("does not match the node's manifest"),
        "{said}"
    );
    assert_eq!(follower.state(), before);
    assert_eq!(
        follower.follows()["last"]["error"]["code"],
        "follow_file_bad"
    );

    // Another peer answering on the node's address is not the node.
    follower.sees(&home, "impostor.tail.ts.net");
    let out = follower.ahjo(&follower.installed(), "upgrade", &[]);
    let said = follower.refused(&out, "not_the_node");
    assert!(said.contains("impostor.tail.ts.net"), "{said}");
    assert_eq!(follower.state(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_follower_puts_back_a_build_of_its_node_that_fails_here_and_keeps_its_sessions() {
    let Some(home_tmux) = Server::start_in("ahjo-home-broken") else {
        return;
    };
    let Some(tmux) = Server::start_in("ahjo-follower-broken") else {
        return;
    };
    tmux.new_session("alpha", 100, 30);
    let (home, one, _) = a_home(&home_tmux);
    let follower = Machine::new(&tmux);
    follower.sees(&home, HOME_PEER);
    follower.succeeded(&follower.enroll(&home));
    follower.succeeded(&follower.ahjo(&follower.installed(), "upgrade", &["--automatic", "off"]));
    send(&follower, "alpha", "echo kept-$((6*7))").await;
    shows(&follower, "alpha", "kept-42").await;
    let kept = home.handed_out("ahjo");

    // A build that does not start here, offered by the node: the follower
    // takes it by itself, puts the old one back and keeps its session.
    let broken = home.dir.join("builds/broken");
    std::fs::create_dir(&broken).unwrap();
    let broken = broken.join("ahjo");
    write_script(
        &broken,
        format!(
            "#!/bin/sh\ncase \"$1\" in serve) echo 'broken build' >&2; exit 3 ;; esac\nexec {AHJO} \"$@\"\n"
        ),
    );
    let folder = kept.parent().unwrap();
    std::fs::remove_file(&kept).unwrap();
    std::fs::copy(&broken, &kept).unwrap();
    let bytes = std::fs::read(&broken).unwrap();
    let manifest = serde_json::json!({
        "version": ahjo_node_kit::VERSION,
        "files": [{"name": "ahjo", "size": bytes.len(), "sha256": sha256_hex(&bytes)}],
    });
    std::fs::write(folder.join("manifest.json"), manifest.to_string()).unwrap();
    follower.succeeded(&follower.ahjo(
        &follower.installed(),
        "upgrade",
        &["--automatic", "on", "--timeout", "15"],
    ));
    let last = within(90, "the follower's failed update", || {
        let last = follower.follows()["last"].clone();
        (last["outcome"] == "failed").then_some(last)
    })
    .await;
    assert_eq!(last["error"]["code"], "upgrade_failed", "{last}");
    // The node hears of the failure, and why.
    let reported = within(30, "the failed update's report on the node", || {
        (home.machines().into_iter()).find(|m| m["last"]["outcome"] == "failed")
    })
    .await;
    assert_eq!(
        reported["last"]["error"]["code"], "upgrade_failed",
        "{reported}"
    );
    assert!(follower.runs(&one), "the old build is not back");
    assert_eq!(health(&follower.listen()).await["status"], "ok");
    shows(&follower, "alpha", "kept-42").await;
    // The watch waits for another build rather than trying this one again.
    assert!(follower.watch_pid().is_some());
}

/// A machine's report reaches the node as the Windows apps send it; the
/// node lists it behind when it runs another build, and offline once it has
/// not heard from it for over a day, with when it last did (ahjo-ssz1.16).
#[tokio::test(flavor = "multi_thread")]
async fn a_node_lists_a_machine_behind_and_then_offline_with_when_it_was_last_seen() {
    let Some(tmux) = Server::start_in("ahjo-machines") else {
        return;
    };
    let home = Machine::new(&tmux);
    home.succeeded(&home.install(&home.build("first")));
    let client =
        ahjo_node_kit::NodeClient::new(Some(&format!("http://{}/", home.listen()))).unwrap();
    let report = serde_json::json!({
        "device": "Laptop",
        "user": "perttu",
        "environment": "windows",
        "products": [
            {"product": "ahjo-swarm.exe", "version": "0.0.1+older"},
            {"product": "ahjo.exe", "version": "0.0.1+older"},
        ],
        "last": {"at": 1, "outcome": "failed", "version": ahjo_node_kit::VERSION,
                 "error": {"code": "update_failed", "message": "disk full"}},
    });
    let (said, _) = (client.request(axum::http::Method::POST, "/apps/report", Some(report), None))
        .await
        .unwrap();
    assert_eq!(said["machine"], "perttu@laptop+windows", "{said}");
    let refused = (client.request(
        axum::http::Method::POST,
        "/apps/report",
        Some(
            serde_json::json!({"device": "", "user": "u", "environment": "linux", "products": []}),
        ),
        None,
    ))
    .await
    .unwrap_err();
    let refused = refused.downcast_ref::<ahjo_node_kit::NodeError>().unwrap();
    assert_eq!(refused.code, "bad_report");

    let listed = home.machines();
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["state"], "behind", "{listed:?}");
    assert_eq!(listed[0]["last"]["error"]["message"], "disk full");
    let summary = |home: &Machine| {
        let out = home.succeeded(&home.product(&home.installed(), &["installed", "--unit", UNIT]));
        out["summary"].as_str().unwrap().to_owned()
    };
    let text = summary(&home);
    assert!(
        text.contains("perttu@Laptop (windows)")
            && text.contains("ahjo-swarm.exe, ahjo.exe 0.0.1+older")
            && text.contains("behind")
            && text.contains("disk full (update_failed)"),
        "{text}"
    );

    // Two days without a word from it.
    let kept = home
        .dir
        .join("xdg/ahjo/followers/perttu@laptop+windows.json");
    let mut stored: Value = serde_json::from_slice(&std::fs::read(&kept).unwrap()).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    stored["seen_at"] = (now - 2 * 86400 - 60).into();
    std::fs::write(&kept, stored.to_string()).unwrap();
    assert_eq!(home.machines()[0]["state"], "offline");
    let text = summary(&home);
    assert!(
        text.contains("offline, last seen 2 days ago, behind"),
        "{text}"
    );
}
