//! `skills/change-ahjo/deploy`, which puts a commit of main on the user's
//! machine, run on scratch repositories: an origin, the deploy worktree and
//! the Windows clone, each the trial's own. The script names the last two by
//! absolute path, so the trial runs a copy with those lines replaced, and
//! fails if one is not there to replace. Its `PATH` holds only basic tools,
//! `git` and stand-ins: `heavy` builds nothing and leaves an `ahjo` whose
//! `upgrade` moves the trial's node, a file naming the build it runs, or
//! rolls back. Nothing here reaches the user's node, checkouts or GitHub.
#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};
use std::process::Command;

use ahjo_testkit::tmux::write_script;
use ahjo_testkit::{fresh_dir, git};

const SCRIPT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../skills/change-ahjo/deploy"
);

/// The system tools the script and the stand-ins use.
const TOOLS: &[&str] = &[
    "sh", "cat", "cp", "cut", "git", "grep", "head", "mkdir", "realpath", "sed", "sort", "tail",
];

/// The build: the checkout's commit, in an `ahjo` that upgrades to it.
const HEAVY: &str = r#"#!/bin/sh
mkdir -p target/release
git rev-parse HEAD | cut -c1-7 > target/release/built
cp "$TRIAL/built-ahjo" target/release/ahjo
"#;

/// The checkout's own `scripts/brain-model`, which fetches nothing here.
const BRAIN_MODEL: &str = "#!/bin/sh\nmkdir -p \"$1\"\n";

/// `ahjo upgrade` of a build: the node runs it, unless `unhealthy` names it;
/// then the node is left on the build before, as a rollback leaves it.
/// What Brain searches by meaning with must lie beside it by then.
/// Asked for Host's room, it knows the ledger unless `other-ledger` is there.
const BUILT_AHJO: &str = r#"#!/bin/sh
[ "$1 $2 $3 $4" != "host room --state $TRIAL/host" ] || { [ ! -e "$TRIAL/other-ledger" ]; exit; }
[ "$1" = upgrade ] || exit 64
[ -d target/release/brain-model ] || exit 65
built=$(cat target/release/built)
if [ "$built" = "$(cat "$TRIAL/unhealthy")" ]; then
  echo "upgrade_failed: $built was not healthy in time" >&2
  exit 1
fi
echo "$built" > "$TRIAL/node"
"#;

/// The installed `ahjo`, asking the node; no `node` file, no answer.
const AHJO: &str = r#"#!/bin/sh
[ "$*" = "version --json" ] || exit 64
node=$(cat "$TRIAL/node") || exit 1
echo "{\"node\":{\"version\":\"0.0.1+$node\"}}"
"#;

/// `jq -er .node.version` of that answer.
const JQ: &str = r#"#!/bin/sh
[ "$*" = "-er .node.version" ] || exit 64
sed 's/.*"version":"\([^"]*\)".*/\1/'
"#;

struct Trial {
    dir: PathBuf,
    /// Main's commits, oldest first; the node starts on the first, Ahjo 1.
    main: Vec<String>,
}

struct Ran {
    is_ok: bool,
    out: String,
    err: String,
}

impl Trial {
    fn new(commits: usize) -> Trial {
        let dir = fresh_dir("ahjo-deploy-script");
        for made in ["tools", "home", "work"] {
            std::fs::create_dir(dir.join(made)).unwrap();
        }
        let path = std::env::var_os("PATH").unwrap();
        for tool in TOOLS {
            let real = std::env::split_paths(&path)
                .map(|dir| dir.join(tool))
                .find(|file| file.is_file())
                .unwrap_or_else(|| panic!("{tool} is not on PATH"));
            std::os::unix::fs::symlink(real, dir.join("tools").join(tool)).unwrap();
        }
        for (name, text) in [("heavy", HEAVY), ("ahjo", AHJO), ("jq", JQ)] {
            write_script(&dir.join("tools").join(name), text);
        }
        write_script(&dir.join("built-ahjo"), BUILT_AHJO);
        std::fs::write(dir.join("unhealthy"), "").unwrap();
        std::fs::write(dir.join("notes"), "Desk: a change\n").unwrap();

        let mut script = std::fs::read_to_string(SCRIPT).unwrap();
        for (name, value) in [
            ("DEPLOY", dir.join("deploy")),
            ("WIN", dir.join("win")),
            ("CARGO_EXE", dir.join("no-cargo.exe")),
            ("HOST_STATE_DIR", dir.join("host")),
        ] {
            let lines: Vec<&str> = (script.lines())
                .filter(|line| line.starts_with(&format!("{name}=")))
                .collect();
            let [line] = lines[..] else {
                panic!("the script sets {name} on one line of its own: {lines:?}")
            };
            script = script.replace(line, &format!("{name}='{}'", value.display()));
        }
        assert!(
            !["=/home/", "=/mnt/", "=/srv/"]
                .iter()
                .any(|own| script.contains(own))
        );
        write_script(&dir.join("deploy-script"), script);

        let mut trial = Trial {
            dir,
            main: Vec::new(),
        };
        trial.git("work", &["init", "-q", "-b", "main"]);
        std::fs::create_dir(trial.dir.join("work/scripts")).unwrap();
        write_script(&trial.dir.join("work/scripts/brain-model"), BRAIN_MODEL);
        trial.git("work", &["add", "scripts"]);
        for n in 1..=commits {
            let subject = format!("commit {n}");
            trial.git("work", &["commit", "-q", "--allow-empty", "-m", &subject]);
            trial.main.push(trial.git("work", &["rev-parse", "HEAD"]));
        }
        trial.git("work", &["tag", "-a", "v1", "-m", "one", &trial.main[0]]);
        trial.git(".", &["clone", "-q", "--bare", "work", "origin"]);
        trial.git(".", &["clone", "-q", "origin", "deploy"]);
        trial.node_runs(0);
        trial
    }

    fn git(&self, repository: &str, args: &[&str]) -> String {
        let out = git()
            .arg("-C")
            .arg(self.dir.join(repository))
            .args(args)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "git {args:?}: {err}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    /// The node runs main's commit `n` from now on, put there by hand.
    fn node_runs(&self, n: usize) {
        std::fs::write(self.dir.join("node"), &self.main[n][..7]).unwrap();
    }

    /// The commit of main the node runs.
    fn node(&self) -> usize {
        let build = std::fs::read_to_string(self.dir.join("node")).unwrap();
        (self.main.iter())
            .position(|commit| commit.starts_with(build.trim()))
            .unwrap()
    }

    /// The commit of main tagged `version` in `repository`.
    fn tagged(&self, repository: &str, version: &str) -> Option<usize> {
        let tags = self.git(repository, &["tag", "-l", version]);
        (!tags.is_empty()).then(|| {
            let commit = self.git(
                repository,
                &["rev-parse", &format!("refs/tags/{version}^{{commit}}")],
            );
            self.main.iter().position(|c| *c == commit).unwrap()
        })
    }

    /// Deploys main's commit `n` with `--commit`.
    fn deploy(&self, n: usize) -> Ran {
        let tools = self.dir.join("tools");
        let out = Command::new(real_bash())
            .arg(self.dir.join("deploy-script"))
            .arg("--notes")
            .arg(self.dir.join("notes"))
            .args(["--commit", &self.main[n]])
            .current_dir(&self.dir)
            .env_clear()
            .env("PATH", tools)
            .env("HOME", self.dir.join("home"))
            .env("TRIAL", &self.dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .envs([
                ("GIT_AUTHOR_NAME", "Test"),
                ("GIT_AUTHOR_EMAIL", "test@example.invalid"),
                ("GIT_COMMITTER_NAME", "Test"),
                ("GIT_COMMITTER_EMAIL", "test@example.invalid"),
            ])
            .output()
            .unwrap();
        Ran {
            is_ok: out.status.success(),
            out: String::from_utf8_lossy(&out.stdout).into_owned(),
            err: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    /// Deploys main's commit `n`, which must end as Ahjo `version`.
    #[track_caller]
    fn deploys(&self, n: usize, version: u32) {
        let ran = self.deploy(n);
        assert!(ran.is_ok, "{}{}", ran.out, ran.err);
        let done = format!("deployed 0.0.1+{} as Ahjo {version}", &self.main[n][..7]);
        assert_eq!(ran.out.lines().last(), Some(done.as_str()));
        assert_eq!(self.node(), n);
    }

    /// Deploys main's commit `n`, whose upgrade must roll back.
    #[track_caller]
    fn rolls_back(&self, n: usize) {
        let before = self.node();
        std::fs::write(self.dir.join("unhealthy"), &self.main[n][..7]).unwrap();
        let ran = self.deploy(n);
        std::fs::write(self.dir.join("unhealthy"), "").unwrap();
        assert!(!ran.is_ok, "{}", ran.out);
        assert!(ran.err.contains("the upgrade failed"), "{}", ran.err);
        assert_eq!(self.node(), before);
    }

    /// Tries to deploy main's commit `n`, which must be refused as older
    /// than Ahjo `version`, with nothing tagged and the node left alone.
    #[track_caller]
    fn refuses(&self, n: usize, version: u32) {
        let node = std::fs::read(self.dir.join("node")).ok();
        let tags = self.git("deploy", &["tag", "-l"]);
        let ran = self.deploy(n);
        assert!(!ran.is_ok, "{}", ran.out);
        let older = format!("is older than Ahjo {version}\n");
        assert!(ran.err.ends_with(&older), "{}", ran.err);
        assert_eq!(self.git("deploy", &["tag", "-l"]), tags);
        assert_eq!(std::fs::read(self.dir.join("node")).ok(), node);
    }
}

impl Drop for Trial {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

fn real_bash() -> &'static Path {
    ["/bin/bash", "/usr/bin/bash"]
        .map(Path::new)
        .into_iter()
        .find(|bash| bash.is_file())
        .expect("bash is in /bin or /usr/bin")
}

/// ahjo-db34: the version whose upgrade rolled back keeps its tag, and an
/// earlier commit, newer than what the node runs, goes in all the same,
/// under a number of its own.
#[test]
fn after_a_rolled_back_deploy_an_earlier_commit_goes_in() {
    let trial = Trial::new(4);
    trial.rolls_back(2);
    assert_eq!(trial.tagged("deploy", "v2"), Some(2));

    trial.deploys(1, 3);
    assert_eq!(trial.tagged("origin", "v3"), Some(1));
    assert_eq!(trial.tagged("deploy", "v2"), Some(2));
    assert_eq!(trial.tagged("origin", "v2"), None);

    // Main goes on from there, and what it leaves behind is older again.
    trial.deploys(3, 4);
    trial.refuses(1, 4);
}

/// The build the node went back to is itself such a commit.
#[test]
fn after_a_rolled_back_deploy_the_version_before_goes_in_again() {
    let trial = Trial::new(2);
    trial.rolls_back(1);
    trial.deploys(0, 1);
}

#[test]
fn a_commit_older_than_the_last_version_is_refused() {
    let trial = Trial::new(3);
    trial.deploys(2, 2);
    trial.refuses(1, 2);
    trial.refuses(0, 2);
    // Going back by hand is no rolled-back deploy.
    trial.node_runs(0);
    trial.refuses(1, 2);
}

#[test]
fn a_rolled_back_deploy_lets_in_nothing_older_than_what_the_node_runs() {
    let trial = Trial::new(5);
    trial.deploys(2, 2);
    trial.rolls_back(4);
    trial.refuses(1, 3);
    // The node runs the version after all, or does not say what it runs.
    trial.node_runs(4);
    trial.refuses(3, 3);
    std::fs::remove_file(trial.dir.join("node")).unwrap();
    trial.refuses(3, 3);
    trial.node_runs(2);
    trial.deploys(3, 4);
}

#[test]
fn a_version_that_went_in_on_a_second_try_is_no_longer_rolled_back() {
    let trial = Trial::new(3);
    trial.rolls_back(2);
    trial.deploys(1, 3);
    trial.deploys(2, 2);
    // Ahjo 3 has the higher number, and is the older commit.
    trial.refuses(1, 2);
    trial.node_runs(0);
    trial.refuses(1, 2);
}

/// Heavy jobs would have no room from the upgrade on: every one is refused by
/// an ahjo that does not know the ledger.
#[test]
fn a_build_that_does_not_know_hosts_ledger_goes_in_only_where_host_is_not_in_charge() {
    let trial = Trial::new(3);
    std::fs::write(trial.dir.join("other-ledger"), "").unwrap();
    trial.deploys(1, 2);

    std::fs::create_dir(trial.dir.join("host")).unwrap();
    std::fs::write(trial.dir.join("host/settings.toml"), "").unwrap();
    let ran = trial.deploy(2);
    assert!(!ran.is_ok, "{}", ran.out);
    assert!(ran.err.contains("cannot read Host's ledger"), "{}", ran.err);
    assert_eq!(trial.node(), 1);
    assert_eq!(trial.tagged("deploy", "v3"), None);

    std::fs::remove_file(trial.dir.join("other-ledger")).unwrap();
    trial.deploys(2, 3);
}
