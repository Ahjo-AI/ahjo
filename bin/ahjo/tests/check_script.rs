//! `skills/change-ahjo/check`, the local set of checks, run in a scratch
//! repository with stand-ins for `cargo` and `heavy`, so nothing is built and
//! no slot is taken: what each part runs, and that a part that fails, or is
//! killed, fails the whole and is named in the last lines.
#![cfg(target_os = "linux")]

use std::path::PathBuf;
use std::process::Command;

use ahjo_testkit::tmux::write_script;
use ahjo_testkit::{fresh_dir, git};

const SCRIPT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../skills/change-ahjo/check"
);

/// Logs what it was asked, and fails as the real one does where `format`,
/// `lint`, `test` or `guard` is there.
const CARGO: &str = r#"#!/bin/sh
echo "cargo $* (jobs $CARGO_BUILD_JOBS, tmux $AHJO_REQUIRE_TMUX)" >> "$TRIAL/calls"
[ "$TMPDIR" = "$TRIAL/tmp" ] || exit 65
case "$*" in
  fmt*)
    [ ! -e "$TRIAL/format" ] || {
      echo 'Diff in /lamp/src/lib.rs:7:'
      exit 1
    } ;;
  *'--test layout'*)
    [ ! -e "$TRIAL/guard" ] || {
      echo '        FAIL [   0.020s] ( 3/90) ahjo::layout every_interaction_is_the_kits'
      exit 100
    } ;;
  clippy*)
    [ ! -e "$TRIAL/lint" ] || {
      echo 'error: this `if` can be collapsed'
      echo '  --> areas/lamp/src/lib.rs:7:5'
      exit 101
    } ;;
  nextest*)
    [ ! -e "$TRIAL/killed" ] || kill -9 $PPID
    [ ! -e "$TRIAL/test" ] || {
      echo '        FAIL [   1.120s] ahjo-lamp::page it_lights'
      exit 100
    } ;;
esac
"#;

/// Says so if it is given the caller's TMPDIR, which the compile cache it
/// starts would keep (ahjo-mdbz); the job itself has it.
const HEAVY: &str = r#"#!/bin/sh
[ "$1 $2 $4" = "run --memory --" ] || exit 64
echo "heavy $3${TMPDIR:+ in $TMPDIR}" >> "$TRIAL/calls"
shift 4
"$@"
"#;

struct Trial {
    dir: PathBuf,
}

impl Trial {
    fn new() -> Trial {
        let dir = fresh_dir("ahjo-check-script");
        for made in ["tools", "tmp", "repository/deep"] {
            std::fs::create_dir_all(dir.join(made)).unwrap();
        }
        write_script(&dir.join("tools/cargo"), CARGO);
        write_script(&dir.join("tools/heavy"), HEAVY);
        let made = git()
            .args(["init", "-q"])
            .arg(dir.join("repository"))
            .status();
        assert!(made.unwrap().success());
        Trial { dir }
    }

    /// Checks `crates`: whether it passed, its last lines, one for each part
    /// with what failed under it, and what it ran.
    fn run(&self, crates: &[&str]) -> std::process::Output {
        let _ = std::fs::remove_file(self.dir.join("calls"));
        let path = std::env::var("PATH").unwrap();
        Command::new(SCRIPT)
            .args(crates)
            .current_dir(self.dir.join("repository/deep"))
            .env(
                "PATH",
                format!("{}:{path}", self.dir.join("tools").display()),
            )
            .env("TMPDIR", self.dir.join("tmp"))
            .env("TRIAL", &self.dir)
            .output()
            .unwrap()
    }

    fn check(&self, crates: &[&str]) -> (bool, Vec<String>, Vec<String>) {
        let out = self.run(crates);
        let said = String::from_utf8(out.stdout).unwrap();
        let (_, last) = said.rsplit_once("\n== ").unwrap();
        // How long a part took is the machine's.
        let last = (last.lines().skip(1))
            .map(|line| line.split(" in ").next().unwrap().to_owned())
            .collect();
        let calls = std::fs::read_to_string(self.dir.join("calls")).unwrap();
        let calls = calls.lines().map(str::to_owned).collect();
        (out.status.success(), last, calls)
    }

    fn plant(&self, fault: &str) {
        std::fs::write(self.dir.join(fault), "").unwrap();
    }

    fn mend(&self, fault: &str) {
        std::fs::remove_file(self.dir.join(fault)).unwrap();
    }
}

impl Drop for Trial {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

const PASSED: [&str; 4] = [
    "fmt: passed",
    "guards: passed",
    "clippy: passed",
    "tests: passed",
];

#[test]
fn the_guards_run_first_in_one_job_of_the_size_the_crates_need() {
    let trial = Trial::new();
    let (passed, last, calls) = trial.check(&["ahjo-lamp", "ahjo-lamp-contract"]);
    assert!(passed);
    assert_eq!(last, PASSED);
    let with = "(jobs 6, tmux 1)";
    let crates = "-p ahjo-lamp -p ahjo-lamp-contract";
    assert_eq!(
        calls,
        [
            format!("cargo fmt --check {with}"),
            "heavy 4".into(),
            format!(
                "cargo nextest run --no-fail-fast -p ahjo --test layout --test areas \
                 --test mcp_quality --test mcp {with}"
            ),
            format!("cargo clippy --keep-going {crates} --all-targets -- -D warnings {with}"),
            format!("cargo nextest run --no-fail-fast --no-tests=pass {crates} {with}"),
        ]
    );

    // The full app set is explicit.
    let (_, _, calls) = trial.check(&["ahjo-lamp", "ahjo-lamp-app"]);
    assert_eq!(calls[1], "heavy 9");
    let (_, _, calls) = trial.check(&["--apps"]);
    assert_eq!(calls[1], "heavy 9");
    assert!(
        calls[3].contains("-p ahjo-app* -p ahjo-*-app "),
        "{calls:?}"
    );
}

#[test]
fn no_crates_does_not_start_a_build() {
    let trial = Trial::new();
    let out = trial.run(&[]);
    assert_eq!(out.status.code(), Some(2));
    assert!(!trial.dir.join("calls").exists());
}

#[test]
fn a_part_that_fails_is_named_and_the_others_still_run() {
    let trial = Trial::new();
    for (fault, part, says) in [
        (
            "format",
            0,
            ["fmt: FAILED (exit 1)", "  /lamp/src/lib.rs:7"],
        ),
        (
            "guard",
            1,
            [
                "guards: FAILED (exit 100)",
                "  FAIL ahjo::layout every_interaction_is_the_kits",
            ],
        ),
        (
            "lint",
            2,
            [
                "clippy: FAILED (exit 101)",
                "  error: this `if` can be collapsed (areas/lamp/src/lib.rs:7:5)",
            ],
        ),
        (
            "test",
            3,
            [
                "tests: FAILED (exit 100)",
                "  FAIL ahjo-lamp::page it_lights",
            ],
        ),
    ] {
        trial.plant(fault);
        let (passed, last, _) = trial.check(&["ahjo-lamp"]);
        trial.mend(fault);
        let mut expected = PASSED.to_vec();
        expected.splice(part..=part, says);
        assert!(!passed, "{fault}");
        assert_eq!(last, expected, "{fault}");
    }

    // The whole job killed, as for its memory: what it had not done is no pass.
    trial.plant("killed");
    let (passed, last, _) = trial.check(&["ahjo-lamp"]);
    assert!(!passed);
    assert_eq!(last[..3], PASSED[..3]);
    assert_eq!(last[3], "tests: did not finish");
}
