//! `software_show` through a testkit node, against a fake login shell and
//! fake apt, brew, npm and tools the test writes: no real package manager
//! runs, and the node finds them only on the login shell's `PATH`.
#![cfg(unix)]

use std::path::Path;

use ahjo_host_contract::software::{
    AptUpdate, BrewFormula, NotCompared, NpmPackage, Probed, SoftwareShown, SoftwareToolKind,
    VersionSource,
};
use ahjo_testkit::{node::Node, tmux::write_script};
use serde_json::json;

/// A login shell as bash is one: its profile sets `PATH`, it greets, and
/// it runs what `-c` gives it.
fn login_shell(path: &str) -> String {
    format!(
        "#!/bin/sh\necho 'Welcome back'\nPATH='{path}'; export PATH\n\
         for a; do cmd=$a; done\neval \"$cmd\"\n"
    )
}

/// A program that notes how it was called and answers `text` on stdout.
fn answering(calls: &Path, name: &str, text: &str, code: i32) -> String {
    format!(
        "#!/bin/sh\necho \"{name} $*\" >>'{calls}'\n/bin/cat <<'EOF'\n{text}\nEOF\nexit {code}\n",
        calls = calls.display()
    )
}

/// A program that must never run: it leaves a mark if it does.
fn never(calls: &Path, name: &str) -> String {
    format!(
        "#!/bin/sh\necho \"RAN {name} $*\" >>'{calls}'\n",
        calls = calls.display()
    )
}

const APT: &str = "Listing...\n\
dirmngr/noble-updates,noble-security 2.4.4-2ubuntu17.7 amd64 [upgradable from: 2.4.4-2ubuntu17.6]\n\
openssl/noble-security 3.0.13-0ubuntu3.7 amd64 [upgradable from: 3.0.13-0ubuntu3.6]\n\
docker-ce/noble 5:29.10.2-1~ubuntu.24.04~noble amd64 [upgradable from: 5:29.8.2-1~ubuntu.24.04~noble]";

#[tokio::test(flavor = "multi_thread")]
async fn software_reads_the_login_path_and_finds_an_older_copy_shadowing_a_newer() {
    let dir = ahjo_testkit::fresh_dir("ahjo-software");
    let (early, fakes, late) = (dir.join("early"), dir.join("fakes"), dir.join("late"));
    let calls = dir.join("calls");
    for d in [&early, &fakes, &late] {
        std::fs::create_dir_all(d).unwrap();
    }
    let script = |at: &Path, text: String| write_script(at, text);

    // The July 2025 case: an old gh in ~/.local/bin ahead of Homebrew's.
    script(
        &early.join("gh"),
        answering(&calls, "gh", "gh version 2.45.0 (2025-07-18)", 0),
    );
    script(
        &late.join("gh"),
        answering(&calls, "gh", "gh version 2.108.0 (2026-12-16)", 0),
    );
    // A first copy newer than the later one is not shadowed.
    script(
        &early.join("git"),
        answering(&calls, "git", "git version 2.55.0", 0),
    );
    script(
        &late.join("git"),
        answering(&calls, "git", "git version 2.40.0", 0),
    );
    // Any other command is dated by its path and never run.
    for (side, version) in [(&early, "1.5.0"), (&late, "1.6.0")] {
        let cellar = side.join(format!("Cellar/zstd/{version}/bin"));
        std::fs::create_dir_all(&cellar).unwrap();
        script(&cellar.join("zstd"), never(&calls, "zstd"));
        std::os::unix::fs::symlink(cellar.join("zstd"), side.join("zstd")).unwrap();
    }
    // Two copies with nothing to date them by are not compared.
    script(&early.join("fzf"), never(&calls, "fzf"));
    script(&late.join("fzf"), never(&calls, "fzf"));

    script(
        &fakes.join("claude"),
        answering(&calls, "claude", "2.1.352 (Claude Code)", 0),
    );
    script(
        &fakes.join("tmux"),
        answering(&calls, "tmux", "tmux 3.6a", 0),
    );
    // The user's private folders, as the shared list names them: a PATH
    // entry in one, a PATH entry that links into one, and a program that
    // links into one. None is listed or run, and a program naming one is
    // not quoted.
    let home = dir.join("home");
    let list = dir.join("private-workspaces.json");
    std::fs::write(
        &list,
        json!({"roots": [{"path": "~/hideaway"}]}).to_string(),
    )
    .unwrap();
    let hideaway = home.join("hideaway/bin");
    std::fs::create_dir_all(&hideaway).unwrap();
    script(&hideaway.join("gh"), never(&calls, "private gh"));
    script(&hideaway.join("agy"), never(&calls, "private agy"));
    std::os::unix::fs::symlink(&hideaway, dir.join("linked")).unwrap();
    std::os::unix::fs::symlink(hideaway.join("agy"), early.join("agy")).unwrap();
    script(
        &fakes.join("grok"),
        format!(
            "#!/bin/sh\necho 'grok: no config at {}/hideaway/.secrets/grok.toml' >&2\nexit 3\n",
            home.display()
        ),
    );
    script(&fakes.join("apt"), answering(&calls, "apt", APT, 0));
    script(
        &fakes.join("brew"),
        answering(
            &calls,
            "brew",
            &json!({"formulae": [
                {"name": "dolt", "installed_versions": ["2.0.6"], "current_version": "2.8.4", "pinned": false, "pinned_version": null},
                {"name": "node@22", "installed_versions": ["22.1.0"], "current_version": "22.23.4", "pinned": true, "pinned_version": "22.1.0"},
            ], "casks": []})
            .to_string(),
            0,
        ),
    );
    // npm exits 1 when something is behind.
    script(
        &fakes.join("npm"),
        answering(
            &calls,
            "npm",
            &json!({"opencode-ai": {"current": "1.15.10", "wanted": "1.19.6", "latest": "1.19.6"}})
                .to_string(),
            1,
        ),
    );
    let report = dir.join("boot-check.txt");
    std::fs::write(
        &report,
        format!(
            "file freehand skills (link): /srv/a/skills differs from /srv/b/skills\n\
             unit backup.service: failed\n\
             file {}/hideaway/notes.md: missing\n",
            home.display()
        ),
    )
    .unwrap();

    let login_path = format!("{}:{}:{}", early.display(), fakes.display(), late.display());
    let with_private = format!(
        "{}:{}:{}:{}:{}",
        early.display(),
        hideaway.display(),
        dir.join("linked").display(),
        fakes.display(),
        late.display()
    );
    let shell = dir.join("login-shell");
    script(&shell, login_shell(&with_private));
    // SAFETY: set before the node runs any program; nothing else in this
    // test process reads the environment meanwhile. The node's own PATH
    // stays as it is, without the fakes.
    unsafe { std::env::set_var("SHELL", &shell) };

    let node = Node::start_at_home(
        home.clone(),
        &[ahjo_host::LISTING],
        &format!(
            "[host]\nboot_check = {:?}\nprivate_workspaces = {:?}\n",
            report.display().to_string(),
            list.display().to_string()
        ),
    )
    .await
    .unwrap();
    let answer = node.call("software_show", json!({})).await.unwrap();
    assert!(
        !answer.to_string().contains("hideaway"),
        "a private folder is named: {answer}"
    );
    let shown: SoftwareShown = serde_json::from_value(answer).unwrap();

    assert!(shown.path.is_login, "{:?}", shown.path.not_read);
    assert_eq!(shown.path.dirs.join(":"), login_path);

    let updates = shown.ubuntu.updates.read().expect("apt was read");
    assert_eq!(updates.security, 2);
    assert_eq!(
        updates.packages[2],
        AptUpdate {
            package: "docker-ce".into(),
            installed: "5:29.8.2-1~ubuntu.24.04~noble".into(),
            available: "5:29.10.2-1~ubuntu.24.04~noble".into(),
            is_security: false,
        }
    );
    assert_eq!(
        shown.ubuntu.is_restart_needed,
        Path::new("/var/run/reboot-required").exists()
    );

    let brew = shown.homebrew.read().expect("brew was read");
    assert_eq!(
        brew.formulae[1],
        BrewFormula {
            name: "node@22".into(),
            installed: "22.1.0".into(),
            available: "22.23.4".into(),
            is_pinned: true,
        }
    );
    assert_eq!(
        shown.npm.read().expect("npm was read").packages,
        [NpmPackage {
            name: "opencode-ai".into(),
            installed: "1.15.10".into(),
            latest: "1.19.6".into(),
        }]
    );

    let tool = |name: &str| shown.tools.iter().find(|t| t.name == name).unwrap();
    assert_eq!(tool("claude").kind, SoftwareToolKind::Harness);
    assert_eq!(tool("claude").version.as_deref(), Some("2.1.352"));
    assert_eq!(tool("tmux").version.as_deref(), Some("3.6a"));
    assert_eq!(
        tool("gh").version.as_deref(),
        Some("2.45.0"),
        "the first runs"
    );
    assert_eq!(
        (
            tool("codex").path.as_deref(),
            tool("codex").not_read.as_deref()
        ),
        (None, None),
        "a harness not installed is no failure"
    );
    assert_eq!(
        tool("grok").not_read.as_deref(),
        Some("grok --version: grok: no config at [private]")
    );
    assert_eq!(tool("agy").path, None, "a link into a private folder");

    let shadowed: Vec<(&str, &str, &str, VersionSource)> = shown
        .shadowed
        .iter()
        .map(|s| {
            (
                s.name.as_str(),
                s.first.version.as_str(),
                s.newer.version.as_str(),
                s.newer.version_from,
            )
        })
        .collect();
    assert_eq!(
        shadowed,
        [
            ("gh", "2.45.0", "2.108.0", VersionSource::Program),
            ("zstd", "1.5.0", "1.6.0", VersionSource::Path),
        ]
    );
    assert_eq!(
        shown.shadowed[0].first.path,
        early.join("gh").display().to_string()
    );
    assert_eq!(
        shown.not_compared,
        [NotCompared {
            name: "fzf".into(),
            first: early.join("fzf").display().to_string(),
            reason: "no version in its path, and there is no dpkg-query on PATH to ask".into(),
        }]
    );

    let boot = shown.boot_check.read().expect("the report was read");
    let found: Vec<(&str, &str)> = boot.said().collect();
    assert_eq!(
        found,
        [
            (
                "Freehand skills link differs",
                "file freehand skills (link): /srv/a/skills differs from /srv/b/skills"
            ),
            ("backup.service failed", "unit backup.service: failed"),
            ("A private one is missing", "file [private]"),
        ]
    );

    let ran = std::fs::read_to_string(&calls).unwrap();
    assert!(!ran.contains("RAN"), "only the tools are run: {ran}");
    let asked = |program: &str| -> Vec<&str> {
        ran.lines()
            .filter_map(|l| l.strip_prefix(program)?.strip_prefix(' '))
            .collect()
    };
    assert_eq!(asked("apt"), ["list --upgradable"], "never apt update");
    assert_eq!(asked("brew"), ["outdated --json=v2"]);
    assert_eq!(asked("npm"), ["outdated --global --json"]);

    // Asked again within the hour, the reading is the one kept; asked
    // fresh within the minute, too, and the answer says why. (Waiting a
    // minute is the cache's own test, in `software::kept`.)
    let again: SoftwareShown =
        serde_json::from_value(node.call("software_show", json!({})).await.unwrap()).unwrap();
    assert_eq!(again.read_at, shown.read_at);
    let fresh: SoftwareShown = serde_json::from_value(
        node.call("software_show", json!({"fresh": true}))
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(fresh.read_at, shown.read_at);
    assert!(
        fresh
            .fresh_refused
            .as_deref()
            .is_some_and(|why| why.contains("at most once a minute")),
        "{:?}",
        fresh.fresh_refused
    );
    let ran = std::fs::read_to_string(&calls).unwrap();
    assert_eq!(ran.lines().filter(|l| l.starts_with("apt ")).count(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_login_shell_that_fails_leaves_the_nodes_path_and_says_so() {
    let dir = ahjo_testkit::fresh_dir("ahjo-software-shell");
    let shell = dir.join("broken-shell");
    write_script(
        &shell,
        "#!/bin/sh\necho 'profile: syntax error' >&2\nexit 2\n",
    );
    // The node's own PATH, the fallback, holds nothing to run: no real
    // package manager runs here either.
    let empty = dir.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    // SAFETY: as above.
    unsafe {
        std::env::set_var("SHELL", &shell);
        std::env::set_var("PATH", &empty);
    }
    let list = dir.join("private-workspaces.json");
    std::fs::write(&list, json!({"roots": []}).to_string()).unwrap();
    let node = Node::start(
        &[ahjo_host::LISTING],
        &format!(
            "[host]\nboot_check = {:?}\nprivate_workspaces = {:?}\n",
            dir.join("none.txt").display().to_string(),
            list.display().to_string()
        ),
    )
    .await
    .unwrap();
    let shown: SoftwareShown =
        serde_json::from_value(node.call("software_show", json!({})).await.unwrap()).unwrap();
    assert!(!shown.path.is_login);
    assert!(
        shown
            .path
            .not_read
            .as_deref()
            .is_some_and(|why| why.contains("profile: syntax error")),
        "{:?}",
        shown.path.not_read
    );
    assert_eq!(shown.path.dirs, [empty.display().to_string()]);
    assert!(matches!(shown.ubuntu.updates, Probed::NotRead(ref why) if why == "no apt on PATH"));
    assert!(matches!(shown.boot_check, Probed::NotRead(ref why) if why.contains("none.txt")));
}

/// Without the shared list of private workspaces nothing can be told not
/// to be private: no program runs, and the boot check's findings show
/// without their paths.
#[tokio::test(flavor = "multi_thread")]
async fn without_the_private_list_nothing_runs_and_no_path_shows() {
    let dir = ahjo_testkit::fresh_dir("ahjo-software-no-list");
    let calls = dir.join("calls");
    let fakes = dir.join("fakes");
    std::fs::create_dir_all(&fakes).unwrap();
    for name in ["apt", "brew", "npm", "claude", "gh"] {
        write_script(&fakes.join(name), never(&calls, name));
    }
    let shell = dir.join("login-shell");
    write_script(&shell, never(&calls, "the login shell"));
    // SAFETY: as above.
    unsafe {
        std::env::set_var("SHELL", &shell);
        std::env::set_var("PATH", &fakes);
    }
    let report = dir.join("boot-check.txt");
    std::fs::write(
        &report,
        "file freehand skills (link): /srv/a/skills differs from ~/b/skills\n",
    )
    .unwrap();
    let node = Node::start(
        &[ahjo_host::LISTING],
        &format!(
            "[host]\nboot_check = {:?}\nprivate_workspaces = {:?}\n",
            report.display().to_string(),
            dir.join("missing.json").display().to_string()
        ),
    )
    .await
    .unwrap();
    let answer = node.call("software_show", json!({})).await.unwrap();
    assert!(!answer.to_string().contains("/srv/a"), "{answer}");
    assert!(!answer.to_string().contains("~/b"), "{answer}");
    let shown: SoftwareShown = serde_json::from_value(answer).unwrap();
    assert!(shown.path.dirs.is_empty(), "{:?}", shown.path.dirs);
    assert!(
        shown
            .path
            .not_read
            .as_deref()
            .is_some_and(|why| why.contains("missing.json")),
        "{:?}",
        shown.path.not_read
    );
    let boot = shown.boot_check.read().expect("the report was read");
    assert_eq!(boot.says, ["Freehand skills link differs"]);
    assert_eq!(boot.findings[0], "file freehand skills (link): [private]");
    assert!(
        !calls.exists(),
        "nothing ran: {:?}",
        std::fs::read_to_string(&calls)
    );
}

/// A reading is kept under the private roots it was taken with: a root
/// added to the list after it hides its paths on the next answer, fresh or
/// not.
#[tokio::test(flavor = "multi_thread")]
async fn a_root_added_after_a_reading_hides_its_paths_next_time() {
    let dir = ahjo_testkit::fresh_dir("ahjo-software-list-changes");
    let shell = dir.join("broken-shell");
    write_script(&shell, "#!/bin/sh\nexit 2\n");
    let empty = dir.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    // SAFETY: as above.
    unsafe {
        std::env::set_var("SHELL", &shell);
        std::env::set_var("PATH", &empty);
    }
    let later = dir.join("later");
    let report = dir.join("boot-check.txt");
    std::fs::write(
        &report,
        format!("file notes: {}/notes.md is missing\n", later.display()),
    )
    .unwrap();
    let list = dir.join("private-workspaces.json");
    std::fs::write(&list, json!({"roots": []}).to_string()).unwrap();
    let node = Node::start(
        &[ahjo_host::LISTING],
        &format!(
            "[host]\nboot_check = {:?}\nprivate_workspaces = {:?}\n",
            report.display().to_string(),
            list.display().to_string()
        ),
    )
    .await
    .unwrap();
    let first = node.call("software_show", json!({})).await.unwrap();
    assert!(first.to_string().contains("later/notes.md"), "{first}");

    std::fs::write(
        &list,
        json!({"roots": [{"path": later.display().to_string()}]}).to_string(),
    )
    .unwrap();
    let next = node.call("software_show", json!({})).await.unwrap();
    assert!(!next.to_string().contains("later"), "{next}");
    let shown: SoftwareShown = serde_json::from_value(next).unwrap();
    assert_eq!(
        shown.boot_check.read().map(|b| b.findings.clone()),
        Some(vec!["file notes: [private]".to_owned()])
    );
}

/// A login shell's failure is hidden before it is cut short: a private
/// root that crosses the cut shows not even in part.
#[tokio::test(flavor = "multi_thread")]
async fn a_failing_login_shell_names_no_root_even_cut_short() {
    let dir = ahjo_testkit::fresh_dir("ahjo-software-shell-cut");
    let root = dir.join("zzqqzzqq-private");
    let root_text = root.display().to_string();
    // The 300th character falls inside the root's last folder.
    let lead = "x".repeat(300 - (root_text.len() - 6));
    let shell = dir.join("broken-shell");
    write_script(
        &shell,
        format!("#!/bin/sh\necho '{lead}{root_text}/notes' >&2\nexit 2\n"),
    );
    let empty = dir.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    // SAFETY: as above.
    unsafe {
        std::env::set_var("SHELL", &shell);
        std::env::set_var("PATH", &empty);
    }
    let list = dir.join("private-workspaces.json");
    std::fs::write(&list, json!({"roots": [{"path": root_text}]}).to_string()).unwrap();
    let node = Node::start(
        &[ahjo_host::LISTING],
        &format!(
            "[host]\nboot_check = {:?}\nprivate_workspaces = {:?}\n",
            dir.join("none.txt").display().to_string(),
            list.display().to_string()
        ),
    )
    .await
    .unwrap();
    let shown: SoftwareShown =
        serde_json::from_value(node.call("software_show", json!({})).await.unwrap()).unwrap();
    let why = shown.path.not_read.expect("the shell failed");
    assert!(why.contains("[private]"), "{why}");
    assert!(!why.contains("zzqq"), "{why}");
}
