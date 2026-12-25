//! `skills/change-ahjo/deploy`, which puts a commit of main on the user's
//! machine, run on scratch repositories: an origin, the deploy worktree and
//! the Windows clone, each the trial's own. The script names the last two by
//! absolute path, so the trial runs a copy with those lines replaced, and
//! fails if one is not there to replace. Its `PATH` holds only basic tools,
//! `git` and stand-ins: `heavy` builds nothing and leaves an `ahjo` whose
//! `upgrade` moves the trial's node, a file naming the build it runs, or
//! rolls back; `tmux` names the session `deployer`. Nothing here reaches the
//! user's node, checkouts, sessions or GitHub.
#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use ahjo_testkit::tmux::write_script;
use ahjo_testkit::{fresh_dir, git};

const SCRIPT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../skills/change-ahjo/deploy"
);

/// The system tools the script and the stand-ins use.
const TOOLS: &[&str] = &[
    "sh", "cat", "cp", "cut", "date", "flock", "git", "grep", "head", "mkdir", "realpath", "sed",
    "sleep", "sort", "tail",
];

/// The build: the checkout's commit, in an `ahjo` that upgrades to it. While
/// `held` is there it waits, having said so in `building`; where `lingers` is,
/// it leaves a program running, as a build leaves its compiler cache.
const HEAVY: &str = r#"#!/bin/sh
echo building > "$TRIAL/building"
while [ -e "$TRIAL/held" ]; do sleep 0.02; done
[ ! -e "$TRIAL/lingers" ] || { sleep 60 >/dev/null 2>&1 & echo $! > "$TRIAL/lingering"; }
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

/// `tmux display` of the pane the deploy runs in.
const TMUX: &str = r#"#!/bin/sh
[ "$1 $2 $3 $4 $5 $6" = "-S $TRIAL/tmux.sock display -p -t %7" ] || exit 64
case $7 in
  '#S') echo deployer ;;
  '#{session_path}:#S') echo "$(cat "$TRIAL/session-path"):deployer" ;;
  *) exit 64 ;;
esac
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
        for (name, text) in [("heavy", HEAVY), ("ahjo", AHJO), ("jq", JQ), ("tmux", TMUX)] {
            write_script(&dir.join("tools").join(name), text);
        }
        write_script(&dir.join("built-ahjo"), BUILT_AHJO);
        std::fs::write(dir.join("unhealthy"), "").unwrap();
        std::fs::write(dir.join("notes"), "Desk: a change\n").unwrap();
        std::fs::write(dir.join("session-path"), "/srv/ahjo\n").unwrap();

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
            std::fs::write(trial.dir.join("work/code"), &subject).unwrap();
            trial.git("work", &["add", "code"]);
            trial.git("work", &["commit", "-q", "-m", &subject]);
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
        self.ran(self.deploying(n).output().unwrap())
    }

    /// The commits `--draft` lists, by their subjects, oldest first, after the
    /// version it says they are since.
    #[track_caller]
    fn drafts(&self, args: &[&str]) -> Vec<String> {
        let ran = self.ran(self.script().arg("--draft").args(args).output().unwrap());
        assert!(ran.is_ok, "{}{}", ran.out, ran.err);
        let (since, commits) = ran.out.split_once('\n').unwrap();
        let subjects = commits.lines().rev();
        let subjects = subjects.map(|line| line.split_once("  ").unwrap().1);
        let since = since.strip_prefix("# since ").unwrap();
        [since]
            .into_iter()
            .chain(subjects)
            .map(str::to_owned)
            .collect()
    }

    fn deploying(&self, n: usize) -> Command {
        let mut command = self.script();
        command.arg("--notes").arg(self.dir.join("notes"));
        command.args(["--commit", &self.main[n]]);
        command
    }

    /// The script, in a pane of the session `deployer`.
    fn script(&self) -> Command {
        let mut command = Command::new(real_bash());
        command
            .arg(self.dir.join("deploy-script"))
            .current_dir(&self.dir)
            .env_clear()
            .env("PATH", self.dir.join("tools"))
            .env("TMUX", self.dir.join("tmux.sock,1,0"))
            .env("TMUX_PANE", "%7")
            .env("HOME", self.dir.join("home"))
            .env("TRIAL", &self.dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .envs([
                ("GIT_AUTHOR_NAME", "Test"),
                ("GIT_AUTHOR_EMAIL", "test@example.invalid"),
                ("GIT_COMMITTER_NAME", "Test"),
                ("GIT_COMMITTER_EMAIL", "test@example.invalid"),
            ]);
        command
    }

    fn ran(&self, out: std::process::Output) -> Ran {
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

/// ahjo-bnmc: the tag a rolled-back deploy kept reaches origin once a second
/// try goes in.
#[test]
fn a_version_that_goes_in_on_a_second_try_has_its_tag_on_origin() {
    let trial = Trial::new(2);
    trial.rolls_back(1);
    assert_eq!(trial.tagged("origin", "v2"), None);
    trial.deploys(1, 2);
    assert_eq!(trial.tagged("origin", "v2"), Some(1));
    // One already there is deployed again as before.
    trial.deploys(1, 2);
}

/// ahjo-fp53: the rolled-back version starts no draft of an earlier commit,
/// which holds none of it.
#[test]
fn after_a_rolled_back_deploy_an_earlier_commits_draft_lists_what_it_brings_in() {
    let trial = Trial::new(5);
    trial.rolls_back(3);
    let earlier = ["--commit", trial.main[2].as_str()];
    assert_eq!(trial.drafts(&earlier), ["Ahjo 1", "commit 2", "commit 3"]);
    // Main's newest holds the rolled-back version, whose notes stand.
    assert_eq!(trial.drafts(&[]), ["Ahjo 2", "commit 5"]);

    // Two went in, the older commit under the higher number: neither is news.
    trial.deploys(1, 3);
    trial.deploys(3, 2);
    assert_eq!(trial.drafts(&[]), ["Ahjo 3", "commit 5"]);

    let named = trial
        .script()
        .args(["--draft", "--commit", "HEAD"])
        .output();
    assert_eq!(named.unwrap().status.code(), Some(2));
}

/// ahjo-71uv: a deploy started while one runs changes nothing and names the
/// session that runs it.
#[test]
fn a_second_deploy_stops_and_names_the_first() {
    let trial = Trial::new(3);
    std::fs::write(trial.dir.join("held"), "").unwrap();
    std::fs::write(trial.dir.join("lingers"), "").unwrap();
    let mut command = trial.deploying(2);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut first = command.spawn().unwrap();
    let limit = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(60));
    while !trial.dir.join("building").exists() {
        assert!(first.try_wait().unwrap().is_none(), "the first ended");
        assert!(Instant::now() < limit, "the first never built");
        std::thread::sleep(Duration::from_millis(20));
    }
    let second = trial.deploy(1);
    std::fs::remove_file(trial.dir.join("held")).unwrap();
    let first = trial.ran(first.wait_with_output().unwrap());

    assert!(!second.is_ok, "{}", second.out);
    let named = format!("deploy: deployer is deploying {}", trial.main[2]);
    assert!(second.err.starts_with(&named), "{}", second.err);
    assert!(first.is_ok, "{}{}", first.out, first.err);
    assert_eq!(trial.node(), 2);
    assert_eq!(trial.tagged("deploy", "v3"), None);
    // The lock ended with the first, though its build left a program running.
    std::fs::remove_file(trial.dir.join("lingers")).unwrap();
    let lingering = std::fs::read_to_string(trial.dir.join("lingering")).unwrap();
    let is_running = || Path::new("/proc").join(lingering.trim()).exists();
    assert!(is_running());
    trial.deploys(2, 2);
    assert!(is_running(), "it ended before the next deploy did");
    let killed = Command::new("kill").arg(lingering.trim()).status();
    assert!(killed.unwrap().success());
}

/// ahjo-71uv: a version's tag says which session made it, and its notes, which
/// the apps show, do not. The tag is public, so a session started outside
/// Ahjo's folders goes unnamed.
#[test]
fn a_versions_tag_names_the_session_that_made_it() {
    let trial = Trial::new(4);
    let tagger = |version: &str| {
        let tag = format!("refs/tags/{version}");
        trial.git("origin", &["for-each-ref", "--format=%(taggername)", &tag])
    };
    trial.deploys(1, 2);
    assert_eq!(tagger("v2"), "deployer");
    let notes = trial.git("origin", &["tag", "-l", "--format=%(contents)", "v2"]);
    assert_eq!(notes, "Desk: a change");

    let started_in = |folder: &str| std::fs::write(trial.dir.join("session-path"), folder).unwrap();
    started_in("/home/user/secret\n");
    trial.deploys(2, 3);
    assert_eq!(tagger("v3"), "a session outside Ahjo");
    started_in("/srv/ahjo/../secret\n");
    trial.deploys(3, 4);
    assert_eq!(tagger("v4"), "a session outside Ahjo");
}

/// ahjo-okfy: a fetch's upkeep replaces the pack files of the Windows clone,
/// so it ends before the checkout reads them.
#[test]
fn the_windows_clone_is_tidied_before_it_is_checked_out() {
    let trial = Trial::new(3);
    trial.deploys(1, 2);
    // From here on every fetch brings a pack, one more than Git keeps untidied.
    trial.git("win", &["repack", "-adq"]);
    // Which of its ways to tidy Git takes by default differs by version.
    for (name, value) in [
        ("fetch.unpackLimit", "1"),
        ("gc.autoPackLimit", "1"),
        ("maintenance.gc.enabled", "true"),
        ("maintenance.geometric-repack.enabled", "false"),
    ] {
        trial.git("win", &["config", name, value]);
    }
    let hook = |name: &str, does: &str| {
        let hooks = trial.dir.join("win/.git/hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        write_script(&hooks.join(name), format!("#!/bin/sh\n{does}\n"));
    };
    let log = trial.dir.join("clone-log");
    let says = |word: &str| format!("echo {word} >> '{}'", log.display());
    hook(
        "pre-auto-gc",
        &format!("{}; sleep 1; {}", says("tidies"), says("tidied")),
    );
    hook("post-checkout", &says("checked-out"));

    // The clone was made with all of main: what it lacks is a new commit.
    std::fs::write(trial.dir.join("work/code"), "more").unwrap();
    trial.git("work", &["commit", "-qam", "more"]);
    let origin = trial.dir.join("origin").display().to_string();
    trial.git("work", &["push", "-q", &origin, "main"]);
    trial.deploys(2, 3);

    let log = std::fs::read_to_string(&log).unwrap();
    let mut steps: Vec<&str> = log.lines().collect();
    assert_eq!(steps.pop(), Some("checked-out"), "{log}");
    assert!(!steps.is_empty(), "the clone was not tidied");
    assert!(
        steps.chunks(2).all(|pair| pair == ["tidies", "tidied"]),
        "{log}"
    );
}
