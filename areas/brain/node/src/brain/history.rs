//! The corpus as git knows it: what changed lately, when each page last
//! moved and who moved it, and the user's own edits committed back
//! (CHROTE `library.go`). Everything runs the git binary inside the corpus
//! root, with paths relative to it, so a corpus that is a folder of a larger
//! checkout reads the same as one that is a checkout of its own.
//!
//! A refusal from git is not an empty history: every read carries what git
//! said beside what it could read, and the page itself is read off disk
//! whatever git says.

use ahjo_brain_contract::Commit;
use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

/// How many commits a page's history carries.
pub const HISTORY_LIMIT: usize = 20;
/// How long one git invocation may take.
const GIT_TIMEOUT: Duration = Duration::from_secs(20);

/// git writes these ASCII separators for us, so a subject holding a tab or a
/// newline still parses.
const RECORD: char = '\x1e';
const FIELD: char = '\x1f';
const LOG_FORMAT: &str = "--format=\x1e%H\x1f%cI\x1f%an\x1f%s";

/// A commit and the corpus-relative files it touched.
#[derive(Debug, PartialEq)]
pub struct Change {
    pub commit: Commit,
    pub files: Vec<String>,
}

/// Runs git in `root` and returns its output, or what it said refusing.
pub async fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = Command::new("git");
    command
        .current_dir(root)
        // Paths as they are, not octal-quoted, so a page named in Finnish
        // is the page.
        .args(["-c", "core.quotepath=off"])
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let output = match tokio::time::timeout(GIT_TIMEOUT, command.output()).await {
        Err(_) => return Err("git took too long".into()),
        Ok(Err(error)) => return Err(format!("running git: {error}")),
        Ok(Ok(output)) => output,
    };
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let said = String::from_utf8_lossy(&output.stderr);
    let said = said.trim();
    Err(match said.is_empty() {
        true => format!("git {} failed ({})", args[0], output.status),
        false => said.to_owned(),
    })
}

/// The newest `limit` commits under the root, newest first, each with the
/// files it touched.
pub async fn changes(root: &Path, limit: usize) -> (Vec<Change>, Option<String>) {
    let limit = limit.to_string();
    let args = ["log", "-n", &limit, LOG_FORMAT, "--name-only", "--relative"];
    match git(root, &args).await {
        Ok(out) => (parse_log(&out), None),
        Err(error) => (Vec::new(), Some(error)),
    }
}

/// The commits that touched the page at `path`, newest first, following it
/// across moves.
pub async fn page(root: &Path, path: &str) -> (Vec<Commit>, Option<String>) {
    let limit = HISTORY_LIMIT.to_string();
    // Literal: a page named `[a].md` is not a pattern for `a.md`.
    let path = format!(":(literal){path}");
    let args = ["log", "--follow", "-n", &limit, LOG_FORMAT, "--", &path];
    match git(root, &args).await {
        Ok(out) => (
            parse_log(&out).into_iter().map(|c| c.commit).collect(),
            None,
        ),
        Err(error) => (Vec::new(), Some(error)),
    }
}

/// The commit `hash`, or its hash alone when git does not say more of it.
pub async fn made(root: &Path, hash: &str) -> Commit {
    let args = ["log", "-n", "1", LOG_FORMAT, hash, "--"];
    let said = git(root, &args).await.unwrap_or_default();
    let known = parse_log(&said).into_iter().next();
    known.map_or_else(
        || Commit {
            hash: hash.to_owned(),
            ..Commit::default()
        },
        |known| known.commit,
    )
}

/// The commit that last touched each file under `folder`.
pub async fn last_changes(root: &Path, folder: &str) -> (HashMap<String, Commit>, Option<String>) {
    let folder = format!(":(literal){folder}");
    let args = [
        "log",
        LOG_FORMAT,
        "--name-only",
        "--relative",
        "--",
        &folder,
    ];
    let (log, error) = match git(root, &args).await {
        Ok(out) => (parse_log(&out), None),
        Err(error) => (Vec::new(), Some(error)),
    };
    let mut last = HashMap::new();
    // Newest first: the first commit naming a file is its last change.
    for change in log {
        for file in change.files {
            last.entry(file).or_insert_with(|| change.commit.clone());
        }
    }
    (last, error)
}

/// The records of a `git log` run with `LOG_FORMAT`: with `--name-only`,
/// each with the files it touched.
fn parse_log(output: &str) -> Vec<Change> {
    output
        .split(RECORD)
        .filter_map(|record| {
            let mut lines = record.lines();
            let fields: Vec<&str> = lines.next()?.splitn(4, FIELD).collect();
            let [hash, time, author, message] = fields[..] else {
                return None;
            };
            Some(Change {
                commit: Commit {
                    hash: hash.into(),
                    time: time.into(),
                    author: author.into(),
                    message: message.into(),
                },
                files: lines
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(String::from)
                    .collect(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_log_with_and_without_files() {
        let log = "\x1eaaa\x1f2026-11-01T10:00:00+02:00\x1fEditor\x1fEdit a\tpage\n\n\
                   knowledge/a.md\nself/b.md\n\x1ebbb\x1f2026-10-01T10:00:00+02:00\x1fLibrarian\x1fFirst\n";
        let changes = parse_log(log);
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0].commit.message, "Edit a\tpage");
        assert_eq!(changes[0].files, ["knowledge/a.md", "self/b.md"]);
        assert_eq!(changes[1].commit.author, "Librarian");
        assert!(changes[1].files.is_empty());
        assert!(parse_log("").is_empty());
    }

    /// A page's name is its name, never a pattern: `[a].md`'s history is
    /// not `a.md`'s, so the base an editor reads is its own page's.
    #[tokio::test]
    async fn a_pages_history_reads_its_path_literally() {
        let root = std::env::temp_dir().join(format!("ahjo-brain-literal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let run = |args: &[&str]| {
            let out = ahjo_testkit::git()
                .current_dir(&root)
                .args(["-c", "user.name=T", "-c", "user.email=t@example.org"])
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run(&["init", "-q"]);
        std::fs::write(root.join("[a].md"), "# Bracketed\n").unwrap();
        std::fs::write(root.join("a.md"), "# A\n").unwrap();
        run(&["add", "-A"]);
        run(&["commit", "-qm", "Both"]);
        std::fs::write(root.join("a.md"), "# A again\n").unwrap();
        run(&["commit", "-qam", "Only a"]);
        let (history, error) = page(&root, "[a].md").await;
        assert_eq!(error, None);
        let messages: Vec<_> = history.iter().map(|c| c.message.as_str()).collect();
        assert_eq!(messages, ["Both"]);
        let _ = std::fs::remove_dir_all(&root);
    }
}
