//! `skills/change-ahjo/try-windows`, up to its builds: tries take turns. Run
//! as a copy with its Windows folders replaced by the trial's own and with
//! stand-ins for `git`, `heavy` and `wslpath`, so that nothing here reaches
//! Windows, the user's apps or the real try checkouts. The stand-in builds
//! fail, which ends a try before it starts any app.
#![cfg(target_os = "linux")]

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use ahjo_testkit::tmux::write_script;
use ahjo_testkit::{fresh_dir, timeout};

const SCRIPT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../skills/change-ahjo/try-windows"
);

/// Every commit is one of the shared checkout's, but for what is asked in the
/// trial's folder where that is a worktree of it.
const GIT: &str = r#"#!/bin/sh
case "$*" in
  *git-common-dir*) [ ! -e "$TRIAL/worktree" ] || echo /srv/ahjo/.git ;;
  "-C $TRIAL rev-parse"*) echo 89abcdef0123456789abcdef0123456789abcdef ;;
  *rev-parse*) echo 0123456789abcdef0123456789abcdef01234567 ;;
esac
"#;

/// A build that leaves a server running, as cargo may leave sccache's, has a
/// compiler at work below it, waits for the trial's word and then fails; the
/// node's can be told to end well before that. The server is no child of the
/// build, as sccache's is none of cargo's. The node's build fails first, so the
/// try stops the apps' while it still runs.
const HEAVY: &str = r#"#!/bin/sh
sh -c 'sleep 60 & echo $! >> "$TRIAL/compilers"; wait' > /dev/null 2>&1 &
echo $$ >> "$TRIAL/builds"
case "$*" in *"try-windows node"*) echo $$ > "$TRIAL/node-build"; node=1 ;; esac
(sleep 60 > /dev/null 2>&1 & echo $! >> "$TRIAL/servers")
while [ ! -e "$TRIAL/go" ]; do
  [ -z "$node" ] || [ ! -e "$TRIAL/node-ends" ] || exit 0
  sleep 0.05
done
[ -n "$node" ] || sleep 1
exit 1
"#;

/// Windows' PowerShell, which notes what it is asked.
const POWERSHELL: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$TRIAL/asked-windows"
"#;

struct Trial {
    dir: PathBuf,
}

impl Trial {
    fn new() -> Trial {
        let dir = fresh_dir("ahjo-try-windows-script");
        // The WSL checkout too, which the stand-in `git` does not make.
        for made in ["tools", "home/.cache/ahjo-dev/try", "win", "run"] {
            std::fs::create_dir_all(dir.join(made)).unwrap();
        }
        let wslpath = "#!/bin/sh\necho \"$2\"\n";
        for (name, text) in [("git", GIT), ("heavy", HEAVY), ("wslpath", wslpath)] {
            write_script(&dir.join("tools").join(name), text);
        }
        let powershell = dir.join("windows/WindowsPowerShell/v1.0");
        std::fs::create_dir_all(&powershell).unwrap();
        write_script(&powershell.join("powershell.exe"), POWERSHELL);
        let mut script = std::fs::read_to_string(SCRIPT).unwrap();
        for (name, value) in [("WIN", "win"), ("RUN", "run/$$"), ("W", "windows")] {
            let lines: Vec<&str> = (script.lines())
                .filter(|line| line.starts_with(&format!("{name}=")))
                .collect();
            let [line] = lines[..] else {
                panic!("the script sets {name} on one line of its own: {lines:?}")
            };
            let own = format!("{name}=\"{}/{value}\"", dir.display());
            script = script.replace(line, &own);
        }
        write_script(&dir.join("try-windows"), script);
        Trial { dir }
    }

    fn start(&self, commit: &str) -> Child {
        let tools = self.dir.join("tools");
        Command::new("/bin/bash")
            .arg(self.dir.join("try-windows"))
            .args([commit, "--app", "swarm"])
            .current_dir(&self.dir)
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", tools.display()))
            .env("HOME", self.dir.join("home"))
            .env("AHJO_TMUX", "true")
            .env("TRIAL", &self.dir)
            // What a test has the script's shell read first, if anything.
            .env("BASH_ENV", self.dir.join("shell"))
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    }

    /// Starts a try and waits until both its builds run.
    fn start_building(&self, commit: &str) -> Child {
        let child = self.start(commit);
        let until = Instant::now() + timeout(Duration::from_secs(20));
        while self.pids("servers").len() < 2 {
            assert!(Instant::now() < until, "the try never came to build");
            std::thread::sleep(Duration::from_millis(20));
        }
        child
    }

    /// The `builds` that ran, the `compilers` below them, or the `servers`
    /// they left running.
    fn pids(&self, kind: &str) -> Vec<String> {
        let pids = std::fs::read_to_string(self.dir.join(kind)).unwrap_or_default();
        pids.lines().map(str::to_owned).collect()
    }
}

impl Drop for Trial {
    fn drop(&mut self) {
        // Lets every stand-in build end, on a failed test too.
        let _ = std::fs::write(self.dir.join("go"), "");
        for pid in [self.pids("servers"), self.pids("compilers")].concat() {
            let _ = Command::new("kill").arg(pid).stderr(Stdio::null()).status();
        }
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

fn is_running(pid: &str) -> bool {
    Path::new("/proc").join(pid).exists()
}

/// ahjo-upx1: a second try waits, says once whose try it waits for, and has
/// its turn when that one ends, whatever its builds left running.
#[test]
fn a_second_try_waits_its_turn_and_says_whose_it_waits_for() {
    let trial = Trial::new();
    let mut first = trial.start_building("first-commit");

    let mut second = trial.start("second-commit");
    let mut said = BufReader::new(second.stderr.take().unwrap());
    let mut waits = String::new();
    said.read_line(&mut waits).unwrap();
    let whose = format!(
        "first-commit, pid {} in {}",
        first.id(),
        trial.dir.display()
    );
    assert!(
        waits.contains("waiting for another try to end: "),
        "{waits}"
    );
    assert!(waits.contains(&whose), "{waits}");
    assert_eq!(
        trial.pids("servers").len(),
        2,
        "the second try did not wait"
    );

    std::fs::write(trial.dir.join("go"), "").unwrap();
    let mut rest = String::new();
    said.read_to_string(&mut rest).unwrap();
    first.wait().unwrap();
    second.wait().unwrap();
    assert!(!rest.contains("waiting"), "{rest}");
    assert!(rest.contains("build failed"), "{rest}");
    // The first try's builds left servers that run on: none held its turn.
    for pid in &trial.pids("servers")[..2] {
        assert!(
            is_running(pid),
            "the second try waited for what the first one's build left running"
        );
    }
}

/// ahjo-2hrt: HEAD, asked for in a worktree, was the shared checkout's.
#[test]
fn a_commit_is_looked_up_in_the_worktree_the_try_is_started_in() {
    let trial = Trial::new();
    std::fs::write(trial.dir.join("go"), "").unwrap();
    let builds = || {
        let out = trial.start("HEAD").wait_with_output().unwrap();
        String::from_utf8(out.stderr).unwrap()
    };
    let said = builds();
    assert!(said.contains("building 0123456"), "{said}");
    std::fs::write(trial.dir.join("worktree"), "").unwrap();
    let said = builds();
    assert!(said.contains("building 89abcde"), "{said}");
}

/// The next try uses the same checkouts, so a stopped one leaves no build at
/// work in them, nor queued for its turn there.
#[test]
fn a_stopped_try_stops_its_builds() {
    let trial = Trial::new();
    let mut stopped = trial.start_building("a-commit");
    let pid = stopped.id().to_string();
    assert!(Command::new("kill").arg(&pid).status().unwrap().success());
    stopped.wait().unwrap();
    for build in trial.pids("builds") {
        assert!(!is_running(&build), "build {build} runs on");
    }
    // The next try has its turn at once.
    let lock = trial.dir.join("home/.cache/ahjo-dev/try.lock");
    let free = Command::new("flock")
        .arg("-n")
        .arg(lock)
        .arg("true")
        .status();
    assert!(free.unwrap().success(), "the lock is held");
}

/// ahjo-5ob6: a compiler outlives the cargo that started it, and would write
/// into the next try's build. Windows is asked to end its own.
#[test]
fn a_stopped_try_stops_the_compilers_below_its_builds() {
    let trial = Trial::new();
    let mut stopped = trial.start_building("a-commit");
    let until = Instant::now() + timeout(Duration::from_secs(20));
    while trial.pids("compilers").len() < 2 {
        assert!(Instant::now() < until, "no compiler started");
        std::thread::sleep(Duration::from_millis(20));
    }
    let pid = stopped.id().to_string();
    assert!(Command::new("kill").arg(&pid).status().unwrap().success());
    stopped.wait().unwrap();
    for compiler in trial.pids("compilers") {
        while is_running(&compiler) {
            assert!(Instant::now() < until, "compiler {compiler} runs on");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let asked = std::fs::read_to_string(trial.dir.join("asked-windows")).unwrap();
    let folder = format!("{}/win\\target\\", trial.dir.display());
    assert!(asked.contains(&folder), "{asked}");
}

/// The id of a build that has ended may be another program's by now, so a
/// stopped try signals only what still runs of its own. The shell's `kill`
/// here notes what it is given and says every id is there, as a reused one is.
#[test]
fn a_stopped_try_signals_no_build_that_has_ended() {
    let trial = Trial::new();
    let kill = "kill() {\n  echo \"$*\" >> \"$TRIAL/signalled\"\n  \
                [ \"$1\" = -0 ] || builtin kill \"$@\"\n}\n";
    std::fs::write(trial.dir.join("shell"), kill).unwrap();
    let mut stopped = trial.start_building("a-commit");
    std::fs::write(trial.dir.join("node-ends"), "").unwrap();
    let ended = trial.pids("node-build").remove(0);
    let until = Instant::now() + timeout(Duration::from_secs(20));
    while is_running(&ended) {
        assert!(Instant::now() < until, "the node's build runs on");
        std::thread::sleep(Duration::from_millis(20));
    }
    let pid = stopped.id().to_string();
    assert!(Command::new("kill").arg(&pid).status().unwrap().success());
    stopped.wait().unwrap();
    let signalled = std::fs::read_to_string(trial.dir.join("signalled")).unwrap();
    let signalled: Vec<&str> = signalled.split_whitespace().collect();
    let builds = trial.pids("builds");
    let apps = builds.iter().find(|build| **build != ended).unwrap();
    assert!(signalled.contains(&apps.as_str()), "{signalled:?}");
    assert!(!signalled.contains(&ended.as_str()), "{signalled:?}");
}
