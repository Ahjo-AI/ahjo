//! `skills/change-ahjo/connector-test`, with a stand-in for `curl`: the secret
//! it makes is private and stays the same, and is sent to this machine alone
//! and in no command line.
#![cfg(target_os = "linux")]

use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Output, Stdio};

use ahjo_testkit::fresh_dir;
use ahjo_testkit::tmux::write_script;

const SCRIPT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../skills/change-ahjo/connector-test"
);

/// Keeps its command line and the header file it was pointed at.
const CURL: &str = r#"#!/bin/sh
echo "$*" > "$TRIAL/line"
for word in "$@"; do
  case $word in @/dev/fd/*) cat "${word#@}" > "$TRIAL/header" ;; esac
done
"#;

#[test]
fn the_secret_is_private_kept_and_in_no_command_line() {
    let dir = fresh_dir("ahjo-connector-test");
    let settings = dir.join("settings");
    std::fs::create_dir_all(dir.join("tools")).unwrap();
    std::fs::create_dir_all(&settings).unwrap();
    write_script(&dir.join("tools/curl"), CURL);
    let path = std::env::var("PATH").unwrap();
    let run = |args: &[&str]| -> Output {
        Command::new(SCRIPT)
            .args(args)
            .env("PATH", format!("{}:{path}", dir.join("tools").display()))
            .env("HOME", &dir)
            .env("XDG_CONFIG_HOME", dir.join("none"))
            .env("TRIAL", &dir)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
    let node = ["--dir", settings.to_str().unwrap(), "--port", "9", "muse"];

    let mut secrets = Vec::new();
    for _ in 0..2 {
        let out = run(&node);
        assert!(out.status.success(), "{out:?}");
        let secret = read("settings/connector-test-proof");
        assert_eq!(secret.len(), 64, "{secret}");
        assert_eq!(read("header"), format!("X-Ahjo-Test: {secret}\n"));
        let line = read("line");
        assert!(line.ends_with("http://127.0.0.1:9/mcp/muse\n"), "{line}");
        assert!(
            line.starts_with("-q ") && line.contains("--noproxy *"),
            "{line}"
        );
        assert!(!line.contains(&secret), "{line}");
        assert!(!format!("{out:?}").contains(&secret));
        secrets.push(secret);
    }
    assert_eq!(secrets[0], secrets[1], "it is made once");
    let kept: Vec<_> = std::fs::read_dir(&settings).unwrap().collect();
    assert_eq!(kept.len(), 1, "and nothing is left beside it");
    let proof = settings.join("connector-test-proof");
    let mode = std::fs::metadata(&proof).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);

    // Another node's secret goes to no door that was not named.
    std::fs::remove_file(dir.join("line")).unwrap();
    assert!(!run(&node[..2]).status.success());
    assert!(
        !run(&["--dir", settings.to_str().unwrap(), "muse"])
            .status
            .success()
    );
    // A cut file is said, not sent.
    std::fs::write(&proof, "00").unwrap();
    assert!(!run(&node).status.success());
    assert!(!dir.join("line").exists());
}
