//! `bin/ahjo/install.sh`, the one install command, run by `/bin/sh` against
//! releases this test makes in the release format (ahjo-ssz1.2.1): per
//! version an archive and the SHA256SUMS over it, in a folder laid out as
//! GitHub's release downloads. The script runs with a `PATH` of the test's
//! own: the system's basic tools linked by name, and stand-ins for
//! everything it checks or calls (`uname`, `systemctl`, `loginctl`, `gh`,
//! `bd`, `git`, `tmux`, and `curl`, which serves the github.com addresses
//! from that folder and insists on HTTPS only). Removing a stand-in is how a
//! test makes a program missing. The archive's `ahjo` is a script noting how
//! it was run, except in the last test, where it is this build and the node
//! it installs answers. Nothing here reaches the network, the real systemd,
//! the user's home or tmux. Linux only.
#![cfg(target_os = "linux")]

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use ahjo_testkit::fresh_dir;
use ahjo_testkit::tmux::{Server, write_script};
use sha2::{Digest, Sha256};

mod fake_systemd;
use ahjo_testkit::warden::Warden;
use fake_systemd::{FAKE_SYSTEMCTL, own_address, warden};

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/install.sh");
const AHJO: &str = env!("CARGO_BIN_EXE_ahjo");

/// The system tools (POSIX utilities, tar, gzip, sha256sum, setsid) the script and the stand-ins use, linked by name into
/// the trial's PATH. Everything else the script looks for is a stand-in.
const TOOLS: &[&str] = &[
    "sh",
    "cat",
    "awk",
    "grep",
    "sed",
    "cut",
    "wc",
    "tr",
    "mktemp",
    "rm",
    "mkdir",
    "tar",
    "gzip",
    "sha256sum",
    "touch",
    "sleep",
    "setsid",
    "kill",
    "cp",
    "chmod",
];

/// The repository the script installs from: its `repo=` line.
fn repo() -> String {
    let script = std::fs::read_to_string(SCRIPT).unwrap();
    let line = script.lines().find(|l| l.starts_with("repo=")).unwrap();
    line["repo=".len()..].to_owned()
}

/// `bytes`' SHA-256 in hex, as sha256sum writes it.
fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .fold(String::new(), |mut hex, byte| {
            write!(hex, "{byte:02x}").unwrap();
            hex
        })
}

/// Where `name` is on the test's own PATH.
fn real(name: &str) -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|file| file.is_file())
        .unwrap_or_else(|| panic!("{name} is not on PATH"))
}

/// `curl` for github.com, or for the `file://` folder AHJO_RELEASES names:
/// the protocol the script allows checked (HTTPS only for github.com), the
/// release file copied from the trial's `releases` folder, and a missing
/// one failing as `curl -f` does.
fn fake_curl(github: &str) -> String {
    format!(
        r#"#!/bin/sh
echo "curl $*" >> "$TRIAL/calls"
proto= out= url=
while [ $# -gt 0 ]; do
  case $1 in
    --proto) proto=$2; shift 2 ;;
    -o) out=$2; shift 2 ;;
    *) url=$1; shift ;;
  esac
done
case $url in
  {github}/*) path=${{url#{github}/}} only="=https" ;;
  "file://$TRIAL/releases/"*) path=${{url#"file://$TRIAL/releases/"}} only="=file" ;;
  *) echo "fake curl: not this repository's releases: $url" >&2; exit 6 ;;
esac
[ "$proto" = "$only" ] || {{ echo "fake curl: --proto $proto, not $only, for $url" >&2; exit 2; }}
[ -f "$TRIAL/releases/$path" ] || exit 22
cp "$TRIAL/releases/$path" "$out"
"#
    )
}

/// `wget` for github.com, insisting on --https-only, copying from `releases`.
fn fake_wget(github: &str) -> String {
    format!(
        r#"#!/bin/sh
echo "wget $*" >> "$TRIAL/calls"
https= out= url=
while [ $# -gt 0 ]; do
  case $1 in
    --https-only) https=yes; shift ;;
    -O) out=$2; shift 2 ;;
    -*) shift ;;
    *) url=$1; shift ;;
  esac
done
[ "$https" = yes ] || {{ echo "fake wget: not HTTPS only" >&2; exit 2; }}
file="$TRIAL/releases/${{url#{github}/}}"
[ -f "$file" ] || exit 8
cp "$file" "$out"
"#
    )
}

/// `uname`: Linux, with the machine and kernel the trial's files name.
const FAKE_UNAME: &str = r#"#!/bin/sh
case $1 in
  -s) echo Linux ;;
  -m) cat "$TRIAL/machine" ;;
  -r) cat "$TRIAL/kernel" ;;
  *) echo "fake uname: no $1" >&2; exit 1 ;;
esac
"#;

/// `loginctl show-user <user> --property=Linger --value`: the `linger` file.
const FAKE_LOGINCTL: &str = r#"#!/bin/sh
echo "loginctl $*" >> "$TRIAL/calls"
cat "$TRIAL/linger"
"#;

/// `gh`: signed in unless `gh-signed-out`; the attestation passes unless
/// `gh-refuses`.
const FAKE_GH: &str = r#"#!/bin/sh
echo "gh $*" >> "$TRIAL/calls"
case $1 in
  auth) [ ! -e "$TRIAL/gh-signed-out" ] ;;
  attestation)
    [ -e "$TRIAL/gh-refuses" ] && { echo "verification failed: no attestation matched" >&2; exit 1; }
    exit 0 ;;
  *) exit 1 ;;
esac
"#;

/// A program that is only looked for.
const PRESENT: &str = "#!/bin/sh\nexit 0\n";

/// The archive's `ahjo` in most tests: notes its arguments and PATH, and
/// fails as `ahjo install` does when the trial has `ahjo-fails`.
const FAKE_AHJO: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$TRIAL/ahjo-args"
printf '%s\n' "$PATH" >> "$TRIAL/ahjo-path"
[ -e "$TRIAL/ahjo-fails" ] && { echo "ahjo install: ahjo.service is running another build" >&2; exit 1; }
echo "Ahjo serves as ahjo.service"
"#;

struct Ran {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Ran {
    fn said(&self) -> String {
        format!("{}{}", self.stdout, self.stderr)
    }

    fn exits(&self, code: i32) -> &Ran {
        assert_eq!(
            self.code, code,
            "exit code\nstdout:\n{}\nstderr:\n{}",
            self.stdout, self.stderr
        );
        self
    }

    fn says(&self, words: &str) -> &Ran {
        assert!(
            self.said().contains(words),
            "no {words:?} in:\n{}",
            self.said()
        );
        self
    }
}

/// One machine's worth of scratch for the script: its PATH (`tools`,
/// `fakes`), HOME, the fake systemd, and `releases`.
struct Trial {
    dir: PathBuf,
    /// Ends what the trial's install started, and removes `dir`.
    _warden: Warden,
}

impl Trial {
    fn new() -> Trial {
        let dir = fresh_dir("ahjo-install-script");
        for sub in ["tools", "fakes", "home", "systemd", "releases", "tmp"] {
            std::fs::create_dir(dir.join(sub)).unwrap();
        }
        for tool in TOOLS {
            std::os::unix::fs::symlink(real(tool), dir.join("tools").join(tool)).unwrap();
        }
        let github = format!("https://github.com/{}/releases", repo());
        let trial = Trial {
            _warden: warden(&dir),
            dir,
        };
        trial.fake("curl", &fake_curl(&github));
        trial.fake("uname", FAKE_UNAME);
        trial.fake("systemctl", FAKE_SYSTEMCTL);
        trial.fake("loginctl", FAKE_LOGINCTL);
        trial.fake("gh", FAKE_GH);
        // Not root, whoever runs the tests.
        trial.fake(
            "id",
            "#!/bin/sh\ncase $1 in -u) echo 1000 ;; *) echo trial ;; esac\n",
        );
        for program in ["bd", "git", "tmux", "claude", "codex"] {
            trial.fake(program, PRESENT);
        }
        trial.set("machine", "x86_64");
        trial.set("kernel", "6.8.0-49-generic");
        trial.set("linger", "yes");
        trial
    }

    fn fake(&self, name: &str, text: &str) {
        write_script(&self.dir.join("fakes").join(name), text);
    }

    fn remove(&self, name: &str) {
        std::fs::remove_file(self.dir.join("fakes").join(name)).unwrap();
    }

    fn set(&self, file: &str, text: &str) {
        std::fs::write(self.dir.join(file), text).unwrap();
    }

    fn home(&self) -> PathBuf {
        self.dir.join("home")
    }

    fn release_dir(&self, version: &str) -> PathBuf {
        self.dir.join(format!("releases/download/v{version}"))
    }

    /// Release `version` with `ahjo` (a script, or a build when `ahjo` is
    /// set) and an `ahjo-swarm`, and its SHA256SUMS. `latest` makes it the
    /// one GitHub's latest/download names.
    fn release(&self, version: &str, ahjo: Option<&Path>, latest: bool) {
        let stem = format!("ahjo-{version}-x86_64-linux");
        let build = self.dir.join("build").join(version);
        let inside = build.join(&stem);
        std::fs::create_dir_all(&inside).unwrap();
        match ahjo {
            Some(binary) => assert!(
                Command::new("cp")
                    .arg(binary)
                    .arg(inside.join("ahjo"))
                    .status()
                    .unwrap()
                    .success()
            ),
            None => write_script(&inside.join("ahjo"), FAKE_AHJO),
        }
        for program in ["ahjo-swarm", "desk", "ahjo-desk", "brain", "ahjo-brain"] {
            write_script(&inside.join(program), PRESENT);
        }
        std::fs::create_dir_all(inside.join("brain-model")).unwrap();
        std::fs::write(inside.join("brain-model/model.onnx"), "a model").unwrap();
        let out = self.release_dir(version);
        std::fs::create_dir_all(&out).unwrap();
        let archive = format!("{stem}.tar.gz");
        let packed = Command::new("tar")
            .arg("-czf")
            .arg(out.join(&archive))
            .arg("-C")
            .arg(&build)
            .arg(&stem)
            .status()
            .unwrap();
        assert!(packed.success());
        std::fs::copy(SCRIPT, out.join("install.sh")).unwrap();
        let mut sums = String::new();
        for file in [archive.as_str(), "install.sh"] {
            let hex = sha256(&std::fs::read(out.join(file)).unwrap());
            writeln!(sums, "{hex}  {file}").unwrap();
        }
        std::fs::write(out.join("SHA256SUMS"), sums).unwrap();
        if latest {
            let latest = self.dir.join("releases/latest/download");
            let _ = std::fs::remove_dir_all(&latest);
            std::fs::create_dir_all(&latest).unwrap();
            for file in [archive.as_str(), "install.sh", "SHA256SUMS"] {
                std::fs::copy(out.join(file), latest.join(file)).unwrap();
            }
        }
    }

    /// Runs `sh install.sh <args>` with only the trial's PATH and HOME.
    fn run(&self, args: &[&str]) -> Ran {
        self.run_with(args, &[])
    }

    fn run_with(&self, args: &[&str], env: &[(&str, &str)]) -> Ran {
        self.run_script(Path::new(SCRIPT), args, env)
    }

    /// Runs `sh <script> <args>` with only the trial's PATH and HOME.
    fn run_script(&self, script: &Path, args: &[&str], env: &[(&str, &str)]) -> Ran {
        let path = format!(
            "{}:{}",
            self.dir.join("fakes").display(),
            self.dir.join("tools").display()
        );
        let out = Command::new(real("sh"))
            .arg(script)
            .args(args)
            .env_clear()
            .env("PATH", path)
            .env("HOME", self.home())
            .env("TMPDIR", self.dir.join("tmp"))
            .env("TRIAL", &self.dir)
            .env("FAKE_SYSTEMD", self.dir.join("systemd"))
            .env(
                "FAKE_SYSTEMD_UNITS",
                self.home().join(".config/systemd/user"),
            )
            .envs(env.iter().copied())
            .output()
            .unwrap();
        Ran {
            code: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.dir.join(file)).unwrap_or_default()
    }

    /// How the archive's `ahjo` was run, one line per run; empty if never.
    fn ahjo_runs(&self) -> String {
        self.read("ahjo-args")
    }

    /// Two releases, 0.2.0 the latest.
    fn with_releases(self) -> Trial {
        self.release("0.1.0", None, false);
        self.release("0.2.0", None, true);
        self
    }
}

#[test]
fn it_installs_the_latest_release_and_says_what_it_checked() {
    let trial = Trial::new().with_releases();
    let ran = trial.run(&[]);
    ran.exits(0)
        .says("release: Ahjo 0.2.0 (ahjo-0.2.0-x86_64-linux.tar.gz)")
        .says("matches the SHA256SUMS of release v0.2.0")
        .says(&format!("over HTTPS from github.com/{}", repo()))
        .says("this first install trusts HTTPS and GitHub");
    // ahjo install, from the unpacked release, with its app beside it.
    let runs = trial.ahjo_runs();
    assert_eq!(runs.lines().count(), 1, "{runs}");
    assert!(runs.starts_with("install --app "), "{runs}");
    assert!(
        runs.trim_end()
            .ends_with("/ahjo-0.2.0-x86_64-linux/ahjo-swarm"),
        "{runs}"
    );
    // The unit keeps this PATH: ~/.local/bin first, then where bd and the
    // agent programs were found.
    let path = trial.read("ahjo-path");
    let fakes = trial.dir.join("fakes").display().to_string();
    let local = trial.home().join(".local/bin").display().to_string();
    assert!(path.starts_with(&format!("{local}:")), "{path}");
    assert!(path.split(':').any(|dir| dir.trim() == fakes), "{path}");
    ran.says(&format!("add {local} to your shell's PATH"));
    // Codex is on PATH, so the closing lines say how its sandbox lets it
    // reach the node.
    ran.says("Codex in its workspace-write sandbox")
        .says("[sandbox_workspace_write]")
        .says("network_access = true");
    // Over HTTPS only (the stand-in refuses anything else), and nothing is left in TMPDIR.
    assert!(trial.read("calls").contains("--proto =https"));
    assert_eq!(std::fs::read_dir(trial.dir.join("tmp")).unwrap().count(), 0);
}

#[test]
fn it_installs_a_named_version_with_or_without_its_v() {
    for named in ["0.1.0", "v0.1.0", "--version=0.1.0"] {
        let trial = Trial::new().with_releases();
        let args: Vec<&str> = match named.strip_prefix("--version=") {
            Some(_) => vec![named],
            None => vec!["--version", named],
        };
        trial.run(&args).exits(0).says("release: Ahjo 0.1.0");
        assert!(
            trial
                .ahjo_runs()
                .contains("/ahjo-0.1.0-x86_64-linux/ahjo-swarm")
        );
    }
}

#[test]
fn a_version_with_no_release_stops_as_a_failed_download() {
    let trial = Trial::new().with_releases();
    trial
        .run(&["--version", "9.9.9"])
        .exits(6)
        .says("release v9.9.9 exists");
    assert_eq!(trial.ahjo_runs(), "");
}

#[test]
fn it_downloads_with_wget_when_there_is_no_curl() {
    let trial = Trial::new().with_releases();
    trial.remove("curl");
    trial.fake(
        "wget",
        &fake_wget(&format!("https://github.com/{}/releases", repo())),
    );
    trial
        .run(&[])
        .exits(0)
        .says("wget found")
        .says("release: Ahjo 0.2.0");
    assert!(trial.read("calls").contains("wget -q --https-only"));
}

#[test]
fn a_release_folder_of_ones_own_is_named_as_what_was_trusted() {
    let trial = Trial::new().with_releases();
    // As a trial release for a fresh machine is run (ahjo-ssz1.2.5).
    let releases = format!("file://{}", trial.dir.join("releases").display());
    let ran = trial.run_with(&[], &[("AHJO_RELEASES", &releases)]);
    ran.exits(0)
        .says(&format!("fetched from {releases} (AHJO_RELEASES)"));
    assert!(trial.read("calls").contains("--proto =file"));
    assert!(!ran.said().contains("over HTTPS"), "{}", ran.said());
    trial
        .run_with(&[], &[("AHJO_RELEASES", "http://example.invalid/releases")])
        .exits(2)
        .says("https:// or file://");
}

#[test]
fn a_changed_archive_is_refused_and_nothing_is_installed() {
    let trial = Trial::new().with_releases();
    let archive = trial
        .dir
        .join("releases/latest/download/ahjo-0.2.0-x86_64-linux.tar.gz");
    let mut bytes = std::fs::read(&archive).unwrap();
    bytes.extend_from_slice(b"tampered");
    std::fs::write(&archive, bytes).unwrap();
    std::fs::copy(
        &archive,
        trial
            .release_dir("0.2.0")
            .join("ahjo-0.2.0-x86_64-linux.tar.gz"),
    )
    .unwrap();
    trial
        .run(&[])
        .exits(7)
        .says("does not match the release's SHA256SUMS")
        .says("nothing was installed");
    assert_eq!(trial.ahjo_runs(), "");
}

#[test]
fn a_changed_sums_file_is_refused_and_nothing_is_installed() {
    let trial = Trial::new().with_releases();
    for dir in [
        trial.dir.join("releases/latest/download"),
        trial.release_dir("0.2.0"),
    ] {
        let sums = std::fs::read_to_string(dir.join("SHA256SUMS")).unwrap();
        let first = sums.chars().next().unwrap();
        let other = if first == '0' { "1" } else { "0" };
        std::fs::write(dir.join("SHA256SUMS"), format!("{other}{}", &sums[1..])).unwrap();
    }
    trial
        .run(&[])
        .exits(7)
        .says("does not match the release's SHA256SUMS");
    assert_eq!(trial.ahjo_runs(), "");

    // Sums that name no Linux archive at all.
    let trial = Trial::new().with_releases();
    std::fs::write(
        trial.dir.join("releases/latest/download/SHA256SUMS"),
        "not sums\n",
    )
    .unwrap();
    trial
        .run(&[])
        .exits(7)
        .says("does not name one Linux archive");
    assert_eq!(trial.ahjo_runs(), "");
}

#[test]
fn an_archive_without_a_program_it_installs_is_refused() {
    for (lacking, args) in [
        ("ahjo-swarm", &[][..]),
        ("desk", &["desk"][..]),
        ("ahjo-desk", &["desk"][..]),
        ("brain", &["brain"][..]),
        ("ahjo-brain", &["brain"][..]),
    ] {
        let trial = Trial::new();
        trial.release("0.2.0", None, true);
        let stem = "ahjo-0.2.0-x86_64-linux";
        let inside = trial.dir.join("build/0.2.0").join(stem);
        std::fs::remove_file(inside.join(lacking)).unwrap();
        // Packed again without it, with sums that match.
        let latest = trial.dir.join("releases/latest/download");
        let archive = trial.release_dir("0.2.0").join(format!("{stem}.tar.gz"));
        let packed = Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(trial.dir.join("build/0.2.0"))
            .arg(stem)
            .status()
            .unwrap();
        assert!(packed.success());
        let bytes = std::fs::read(&archive).unwrap();
        std::fs::write(latest.join(format!("{stem}.tar.gz")), &bytes).unwrap();
        let hex = sha256(&bytes);
        std::fs::write(latest.join("SHA256SUMS"), format!("{hex}  {stem}.tar.gz\n")).unwrap();
        trial
            .run(args)
            .exits(7)
            .says(&format!("holds no ahjo-0.2.0-x86_64-linux/{lacking};"));
        assert_eq!(trial.ahjo_runs(), "");
    }
}

/// `install.sh desk` needs nothing of Swarm's, and runs `ahjo install desk`
/// with the release's app.
#[test]
fn desk_alone_installs_without_what_only_swarm_needs() {
    let trial = Trial::new().with_releases();
    for program in ["tmux", "git", "bd", "claude", "codex"] {
        trial.remove(program);
    }
    let ran = trial.run(&["desk"]);
    ran.exits(0)
        .says("required programs: tar, sha256sum and curl found")
        .says("warning: ffmpeg is not on PATH")
        .says("done: Ahjo Desk 0.2.0 is installed");
    assert!(!ran.said().contains("Ahjo Swarm"), "{}", ran.said());
    let runs = trial.ahjo_runs();
    assert_eq!(runs.lines().count(), 1, "{runs}");
    assert!(runs.starts_with("install desk --app "), "{runs}");
    assert!(runs.trim_end().ends_with("/ahjo-desk"), "{runs}");

    let trial = Trial::new().with_releases();
    trial.set("ahjo-fails", "");
    trial
        .run(&["desk", "--version", "0.1.0"])
        .exits(8)
        .says("ahjo install desk failed")
        .says("ahjo upgrade --release 0.1.0 replaces it");
}

/// `install.sh brain` needs Git but nothing else of Swarm's, and runs
/// `ahjo install brain` with its app beside it.
#[test]
fn brain_alone_installs_with_git_and_not_what_only_swarm_needs() {
    let trial = Trial::new().with_releases();
    for program in ["tmux", "bd", "claude", "codex"] {
        trial.remove(program);
    }
    let ran = trial.run(&["brain"]);
    ran.exits(0)
        .says("done: Ahjo Brain 0.2.0 is installed")
        .says("brain ask needs one to answer");
    // The stand-in for Git knows a name.
    assert!(!ran.said().contains("has no name and address set"));
    let runs = trial.ahjo_runs();
    assert!(runs.starts_with("install brain --app "), "{runs}");
    assert!(runs.trim_end().ends_with("/ahjo-brain"), "{runs}");
    trial.run(&["brain", "grove"]).exits(0);
    assert!(trial.ahjo_runs().contains("\ninstall brain grove --app "));
    trial
        .run(&["brain", "--backup", "/tmp"])
        .exits(2)
        .says("--backup goes with desk");

    trial.fake("git", "#!/bin/sh\nexit 1\n");
    trial
        .run(&["brain"])
        .exits(0)
        .says("Git has no name and address set for you");
    trial.remove("git");
    trial.run(&["brain"]).exits(4).says("git is missing");
}

/// `install.sh desk --backup FOLDER` hands the folder on as it was given,
/// and a wrong one stops it before anything is fetched.
#[test]
fn a_desk_is_installed_from_the_backup_named() {
    let trial = Trial::new().with_releases();
    let folder = trial.home().join("my desk");
    std::fs::create_dir_all(&folder).unwrap();
    let folder = folder.to_str().unwrap();
    trial.run(&["desk", "--backup", folder]).exits(0);
    trial
        .run(&[&format!("--backup={folder}"), "desk"])
        .exits(0)
        .says("done: Ahjo Desk 0.2.0 is installed");
    trial.run(&["desk", "grove", "--backup", folder]).exits(0);
    let runs = trial.ahjo_runs();
    assert_eq!(runs.lines().count(), 3, "{runs}");
    for run in runs.lines() {
        assert!(run.ends_with(&format!(" --backup {folder}")), "{runs}");
    }
    let named = runs.lines().last().unwrap();
    assert!(named.starts_with("install desk grove --app "), "{runs}");

    let trial = Trial::new().with_releases();
    for (args, why) in [
        (&["desk", "--backup"][..], "--backup needs the folder"),
        (&["desk", "--backup", ""], "--backup needs the folder"),
        (&["desk", "--backup="], "--backup needs the folder"),
        (&["desk", "grove", "oak"], "unknown argument: oak"),
        (&["desk", "--backup", "/no/such"], "is not a folder here"),
        (&["--backup", folder], "--backup goes with desk"),
    ] {
        let ran = trial.run(args);
        ran.exits(2).says(why);
        assert!(!ran.said().contains("release: "), "{}", ran.said());
    }
    assert_eq!(trial.ahjo_runs(), "");

    // A desk that is there stays; an upgrade would not help.
    trial.set("ahjo-fails", "");
    let ran = trial.run(&["desk", "--backup", folder]);
    ran.exits(8)
        .says("give the new one another: install.sh desk NAME --backup");
    assert!(!ran.said().contains("replaces it"), "{}", ran.said());
}

#[test]
fn the_attestation_is_checked_with_gh_and_a_failing_one_stops_it() {
    let trial = Trial::new().with_releases();
    trial.run(&[]).exits(0).says("attestation: gh confirms");
    let calls = trial.read("calls");
    let repo = repo();
    let verify = calls
        .lines()
        .find(|l| l.starts_with("gh attestation verify"))
        .unwrap();
    for part in [
        "/ahjo-0.2.0-x86_64-linux.tar.gz",
        &format!("--repo {repo}"),
        &format!("--signer-workflow {repo}/.github/workflows/release.yml"),
        "--source-ref refs/tags/v0.2.0",
    ] {
        assert!(verify.contains(part), "no {part} in {verify}");
    }

    let trial = Trial::new().with_releases();
    trial.set("gh-refuses", "");
    trial
        .run(&[])
        .exits(7)
        .says("gh attestation verify refused")
        .says("gh: verification failed");
    assert_eq!(trial.ahjo_runs(), "");

    // gh signed out cannot check: it says so and installs.
    let trial = Trial::new().with_releases();
    trial.set("gh-signed-out", "");
    trial.run(&[]).exits(0).says("gh is not signed in");
    assert!(!trial.read("calls").contains("gh attestation"));
}

#[test]
fn missing_required_programs_stop_it_with_the_fix() {
    let trial = Trial::new().with_releases();
    trial.remove("bd");
    trial
        .run(&[])
        .exits(4)
        .says("error: bd is missing")
        .says("https://github.com/gastownhall/beads")
        .says(r#"run export PATH="$HOME/.local/bin:$PATH""#);

    let trial = Trial::new().with_releases();
    trial.remove("git");
    trial.remove("tmux");
    trial
        .run(&[])
        .exits(4)
        .says("error: git is missing")
        .says("sudo apt-get install -y git")
        .says("error: tmux is missing");
    assert_eq!(trial.ahjo_runs(), "");
    assert_eq!(trial.read("calls"), "", "it downloaded before stopping");
}

#[test]
fn missing_optional_programs_only_warn() {
    let trial = Trial::new().with_releases();
    for program in ["gh", "claude", "codex"] {
        trial.remove(program);
    }
    let ran = trial.run(&[]);
    ran.exits(0)
        .says("warning: gh is not on PATH")
        .says("warning: claude is not on PATH")
        .says("warning: codex is not on PATH")
        .says("attestation: not checked, gh is not installed");
    assert!(!ran.said().contains("network_access"), "{}", ran.said());

    // The app's missing libraries are named; the node installs anyway.
    let trial = Trial::new().with_releases();
    trial.fake(
        "ldd",
        "#!/bin/sh\necho '\tlibxkbcommon-x11.so.0 => not found'\necho '\tlibc.so.6 => /lib/libc.so.6'\n",
    );
    trial
        .run(&[])
        .exits(0)
        .says("lacks libxkbcommon-x11.so.0 to open a window");
}

#[test]
fn an_arm_machine_is_refused_wsl_or_not() {
    for kernel in ["6.8.0-49-generic", "6.6.36.6-microsoft-standard-WSL2"] {
        let trial = Trial::new().with_releases();
        trial.set("machine", "aarch64");
        trial.set("kernel", kernel);
        trial
            .run(&[])
            .exits(3)
            .says("built for x86_64 only")
            .says("is aarch64");
        assert_eq!(trial.ahjo_runs(), "");
    }
}

#[test]
fn root_is_refused() {
    let trial = Trial::new().with_releases();
    trial.fake(
        "id",
        "#!/bin/sh\ncase $1 in -u) echo 0 ;; *) echo root ;; esac\n",
    );
    trial.run(&[]).exits(3).says("runs as root");
}

#[test]
fn wsl_without_systemd_stops_with_the_steps_to_turn_it_on() {
    let trial = Trial::new().with_releases();
    trial.set("kernel", "6.6.36.6-microsoft-standard-WSL2");
    trial.set("systemd/offline", "");
    trial
        .run(&[])
        .exits(5)
        .says("systemd is off in this WSL distribution")
        .says("/etc/wsl.conf")
        .says("systemd=true")
        .says("wsl --shutdown");
    assert_eq!(trial.ahjo_runs(), "");

    // With systemd on, WSL installs and lingering is not asked for.
    let trial = Trial::new().with_releases();
    trial.set("kernel", "6.6.36.6-microsoft-standard-WSL2");
    trial.set("linger", "no");
    trial
        .run(&[])
        .exits(0)
        .says("machine: Linux (WSL)")
        .says("the node and every session in it with it")
        .says("instanceIdleTimeout=-1");
    assert!(!trial.read("calls").contains("loginctl"));

    // Desk's own words, and elsewhere nothing is said of it.
    let trial = Trial::new().with_releases();
    trial.set("kernel", "6.6.36.6-microsoft-standard-WSL2");
    let ran = trial.run(&["desk"]);
    ran.exits(0).says("and Ahjo Desk's server with it");
    let trial = Trial::new().with_releases();
    let ran = trial.run(&[]);
    ran.exits(0);
    assert!(
        !ran.said().contains("instanceIdleTimeout"),
        "{}",
        ran.said()
    );
}

#[test]
fn off_wsl_the_user_manager_must_answer_and_linger() {
    let trial = Trial::new().with_releases();
    trial.set("linger", "no");
    trial
        .run(&[])
        .exits(5)
        .says("lingering is off")
        .says("loginctl enable-linger");
    assert_eq!(trial.ahjo_runs(), "");

    let trial = Trial::new().with_releases();
    trial.set("systemd/no-user-manager", "");
    trial
        .run(&[])
        .exits(5)
        .says("systemctl --user does not reach");
    assert_eq!(trial.ahjo_runs(), "");
}

// The node's own install.sh (kit/node-kit/src/serve/install.sh), which a
// machine that follows a node runs: `curl -fsS <node>/install.sh | sh`.

/// The node the node's script is written for.
const NODE: &str = "http://node.test:7300";

/// `curl` for the node: the file under the trial's `node` folder, over
/// plain HTTP only, failing as `curl -f` does when there is none.
const FAKE_NODE_CURL: &str = r#"#!/bin/sh
echo "curl $*" >> "$TRIAL/calls"
proto= out= url=
while [ $# -gt 0 ]; do
  case $1 in
    --proto) proto=$2; shift 2 ;;
    --max-redirs) shift 2 ;;
    -o) out=$2; shift 2 ;;
    -*) shift ;;
    *) url=$1; shift ;;
  esac
done
[ "$proto" = =http ] || { echo "fake curl: --proto $proto" >&2; exit 2; }
case $url in
  http://node.test:7300/*) path=${url#http://node.test:7300/} ;;
  *) echo "fake curl: not the node: $url" >&2; exit 6 ;;
esac
[ -f "$TRIAL/node/$path" ] || exit 22
cp "$TRIAL/node/$path" "$out"
"#;

impl Trial {
    /// The node hands out `ahjo`; answers the script it gives for it, as
    /// `GET /install.sh` does, written to a file.
    fn node_script(&self, ahjo: &[u8]) -> PathBuf {
        let apps = self.dir.join("node/apps/linux");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::write(apps.join("ahjo"), ahjo).unwrap();
        self.fake("curl", FAKE_NODE_CURL);
        let script = self.dir.join("node/install.sh");
        let text = ahjo_node_kit::serve::apps::linux_install_script(NODE, &sha256(ahjo));
        std::fs::write(&script, text).unwrap();
        script
    }
}

/// The `install.sh: fix:` line `ran` printed.
fn fix_line(ran: &Ran) -> String {
    (ran.stderr.lines())
        .find(|line| line.starts_with("install.sh: fix:"))
        .unwrap_or_else(|| panic!("no fix line in:\n{}", ran.said()))
        .to_owned()
}

/// Outside WSL the node's line asks for lingering with the release
/// script's exit code and fix, before it fetches anything, so a follower
/// does not stop serving and updating at logout (ahjo-nzr1).
#[test]
fn the_nodes_line_asks_for_lingering_as_the_release_script_does() {
    let trial = Trial::new();
    let script = trial.node_script(FAKE_AHJO.as_bytes());
    trial.set("linger", "no");
    let refused = trial.run_script(&script, &[], &[]);
    refused.exits(5).says(
        "install.sh: error: lingering is off for trial, so the node would stop when trial logs out",
    );
    assert!(
        !trial.read("calls").contains("curl"),
        "{}",
        trial.read("calls")
    );
    assert_eq!(trial.ahjo_runs(), "");
    let release = Trial::new().with_releases();
    release.set("linger", "no");
    assert_eq!(fix_line(&refused), fix_line(release.run(&[]).exits(5)));

    // Lingering on, it fetches ahjo and follows the node, the flags after
    // `sh -s --` passed on.
    trial.set("linger", "yes");
    trial.run_script(&script, &["--unit", "x"], &[]).exits(0);
    assert_eq!(
        trial.ahjo_runs(),
        format!("install --follow {NODE} --unit x\n")
    );

    // On WSL lingering is not asked for.
    let trial = Trial::new();
    let script = trial.node_script(FAKE_AHJO.as_bytes());
    trial.set("kernel", "6.6.36.6-microsoft-standard-WSL2");
    trial.set("linger", "no");
    trial.run_script(&script, &[], &[]).exits(0);
    assert!(!trial.read("calls").contains("loginctl"));
}

/// The node's line stops loudly, with a code of its own, when the node
/// sends nothing, sends something else, or hands out no build (ahjo-p1nq).
#[test]
fn the_nodes_line_fails_loudly_when_it_gets_no_build() {
    let trial = Trial::new();
    let script = trial.node_script(FAKE_AHJO.as_bytes());
    std::fs::write(trial.dir.join("node/apps/linux/ahjo"), "something else").unwrap();
    trial
        .run_script(&script, &[], &[])
        .exits(7)
        .says("ahjo arrived damaged");
    std::fs::remove_file(trial.dir.join("node/apps/linux/ahjo")).unwrap();
    trial
        .run_script(&script, &[], &[])
        .exits(6)
        .says("could not download ahjo from http://node.test:7300");
    assert_eq!(trial.ahjo_runs(), "");

    // What the node answers when it hands out no Linux build.
    let refusal = trial.dir.join("node/refusal.sh");
    let why = "the Ahjo node here keeps no linux apps of its build; on it, do this";
    std::fs::write(
        &refusal,
        ahjo_node_kit::serve::apps::linux_refusal_script(NODE, why),
    )
    .unwrap();
    trial.run_script(&refusal, &[], &[]).exits(6).says(&format!(
        "install.sh: error: nothing was installed: {NODE} answers: {why}"
    ));
    assert_eq!(trial.ahjo_runs(), "");
}

#[test]
fn a_failing_ahjo_install_and_a_wrong_command_line_have_their_codes() {
    let trial = Trial::new().with_releases();
    trial.set("ahjo-fails", "");
    trial
        .run(&[])
        .exits(8)
        .says("ahjo install failed")
        .says("ahjo upgrade --release 0.2.0 replaces it");

    let trial = Trial::new().with_releases();
    trial
        .run(&["--latest"])
        .exits(2)
        .says("unknown argument: --latest");
    trial.run(&["--version"]).exits(2);
    trial
        .run(&["--version", "0.1.0;rm"])
        .exits(2)
        .says("not a version");
    trial.run(&["--help"]).exits(0).says("Exit codes:");
    assert_eq!(trial.ahjo_runs(), "");
}

/// The whole way: a release holding this build, installed by the script
/// through the stand-in systemd, and its node answering on the address in
/// the config, as this build.
#[test]
fn a_release_of_this_build_installs_a_node_that_answers() {
    let Some(tmux) = Server::start_in("ahjo-install-script") else {
        return;
    };
    let trial = Trial::new();
    trial.release("0.3.0", Some(Path::new(AHJO)), true);
    let tmux_program = std::env::var("AHJO_TMUX").unwrap_or_else(|_| "tmux".into());
    let tmux_program = if tmux_program.contains('/') {
        PathBuf::from(tmux_program)
    } else {
        real(&tmux_program)
    };
    trial.remove("tmux");
    std::os::unix::fs::symlink(&tmux_program, trial.dir.join("tools/tmux")).unwrap();
    let listen = own_address().to_string();
    let config = trial.home().join(".config/ahjo");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("config.toml"),
        format!(
            "[node]\ndevice = \"install-script-test\"\nlisten = \"{listen}\"\n[terminals]\nsocket = {:?}\n",
            tmux.socket_path()
        ),
    )
    .unwrap();

    let ran = trial.run(&[]);
    let log = trial.read("systemd/ahjo.service.log");
    assert_eq!(ran.code, 0, "{}\nthe node's log:\n{log}", ran.said());
    ran.says(&format!("serves on {listen}"));
    let installed = trial.home().join(".local/bin/ahjo");
    let version = Command::new(&installed)
        .args(["version", "--node", &format!("http://{listen}")])
        .output()
        .unwrap();
    assert!(
        version.status.success(),
        "{}",
        String::from_utf8_lossy(&version.stderr)
    );
    assert!(trial.home().join(".local/bin/ahjo-swarm").exists());
    let unit =
        std::fs::read_to_string(trial.home().join(".config/systemd/user/ahjo.service")).unwrap();
    let local = trial.home().join(".local/bin").display().to_string();
    assert!(unit.contains(&format!("PATH={local}:")), "{unit}");
}
