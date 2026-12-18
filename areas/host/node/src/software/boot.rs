//! The boot check's last report: landmass-host's `host check` writes one
//! finding a line, `<what>: <what is wrong>`, such as `file freehand
//! skills (link): /home/u/.freehand/skills differs from /home/u/.agents/skills`.
//! Each finding keeps its line for the card and says what is wrong in a
//! few words, naming no path, for the Machine page's column and the event
//! record: `Freehand skills link differs`.

use std::path::PathBuf;

use ahjo_host_contract::software::{BootCheck, Probed};

use crate::host::processes::private::Private;

/// What a boot check writes when it found nothing.
const CLEAN: &str = "startup matches boot.toml";

/// The report at `file`, private paths said as `[private]`, and a key for
/// each finding, hashed from its line as written: the same however the
/// list of private workspaces changes, and nothing readable. With no file
/// named there is no report.
pub(super) async fn read(
    file: Option<PathBuf>,
    private: &Private,
) -> (Probed<BootCheck>, Vec<u64>) {
    let Some(file) = file else {
        return (
            Probed::NotRead("no boot check report is named ([host] boot_check)".into()),
            vec![],
        );
    };
    let read = async {
        let text = tokio::fs::read_to_string(&file).await?;
        let changed = tokio::fs::metadata(&file).await?.modified()?;
        Ok::<_, std::io::Error>((text, changed))
    };
    match read.await {
        Ok((text, changed)) => {
            let written = findings(&text);
            let keys = written.iter().map(|line| key(line)).collect();
            let check = BootCheck {
                checked_at: changed
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as u64),
                findings: written.iter().map(|line| private.scrub(line)).collect(),
                says: written.iter().map(|line| says(line, private)).collect(),
            };
            (Probed::Read(check), keys)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (
            Probed::NotRead(format!("no boot check report at {}", file.display())),
            vec![],
        ),
        Err(e) => (Probed::NotRead(format!("{}: {e}", file.display())), vec![]),
    }
}

/// A hash that stays the same across builds (FNV-1a).
fn key(line: &str) -> u64 {
    line.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The report's findings, one a line, without the line a clean check
/// writes. A line indented under another (a failed probe's output) is
/// part of the one above.
fn findings(report: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for line in report.lines().map(str::trim_end) {
        if line.trim().is_empty() || line.trim() == CLEAN {
            continue;
        }
        match out.last_mut() {
            Some(last) if line.starts_with(char::is_whitespace) => {
                last.push('\n');
                last.push_str(line);
            }
            _ => out.push(line.to_owned()),
        }
    }
    out
}

/// A finding's line, as written, in a few words: its thing's name, then
/// what is wrong with it, with no path in either. Only fixed words are
/// taken from the line as written; any other words come from it with its
/// private paths hidden, as a private path runs to the line's end there.
fn says(line: &str, private: &Private) -> String {
    let (what, wrong) = line.split_once(": ").unwrap_or(("", line));
    let name = match private.scrub(what) {
        hidden if hidden != what => "a private one".to_owned(),
        _ => name(what),
    };
    let wrong = problem(wrong, &private.scrub(wrong));
    let said = match name.is_empty() {
        true => wrong,
        false => format!("{name} {wrong}"),
    };
    capitalised(said.trim())
}

/// The thing `what` names, without its kind (`file`, `system` or a
/// user's name) and brackets: `file freehand skills (link)` is `freehand
/// skills link`. A probe and a disk keep their kind, as their names alone
/// say little.
fn name(what: &str) -> String {
    let (kind, name) = what.split_once(' ').unwrap_or(("", what));
    if what.contains("[private]") {
        return "a private one".to_owned();
    }
    let name = match kind {
        "probe" | "disk" | "check" => what,
        _ => name,
    };
    words_without_paths(&name.replace(['(', ')'], ""))
}

/// What is wrong, in the few words `host check` has for each of its
/// findings, told from the words as `written`; another finding's words up
/// to its first detail, from them with private paths `hidden`, its paths
/// left out.
fn problem(written: &str, hidden: &str) -> String {
    let wrong = written.lines().next().unwrap_or_default().trim();
    let hidden = hidden.lines().next().unwrap_or_default().trim();
    let after = |lead: &str| hidden.strip_prefix(lead).map(str::trim);
    if let Some(state) = after("should be running after boot, is")
        .or_else(|| after("should be running, is"))
        .or_else(|| after("should start at boot, is"))
    {
        return format!("is {}", words_without_paths(state));
    }
    let known = [
        ("a plain file, not a link", "is a plain file, not a link"),
        ("crashed", "crashed"),
        ("failed", "failed"),
        ("source missing", "has no source"),
        ("not installed", "is not installed"),
        ("links to ", "links elsewhere"),
        ("drop-ins ", "drop-ins differ"),
        ("should be masked", "should be masked"),
        (
            "should start at boot but is not enabled",
            "is not enabled at boot",
        ),
        (
            "enabled at boot but boot.toml says off",
            "is enabled at boot, not off",
        ),
        ("enabled at boot", "is enabled at boot, not in boot.toml"),
        (
            "present in the user's unit directory",
            "is not in boot.toml",
        ),
        (
            "boot = true but the unit has no [Install]",
            "has no [Install] to start at boot",
        ),
    ];
    if let Some((_, said)) = known.iter().find(|(lead, _)| wrong.starts_with(lead)) {
        return (*said).to_owned();
    }
    if wrong.contains("differs") || wrong.contains("DIFFERENT") {
        return "differs".to_owned();
    }
    if wrong.ends_with("is missing") || wrong == "missing" {
        return "is missing".to_owned();
    }
    if wrong.contains("is not a link") {
        return "is not a link".to_owned();
    }
    // A disk's `40 GB free (warn below 50 GB)`, and any other finding,
    // up to its first detail.
    let head = hidden.strip_prefix("URGENT: ").unwrap_or(hidden);
    let head = head.split(['(', ';', ',']).next().unwrap_or_default();
    match words_without_paths(head) {
        none if none.is_empty() => "needs a look".to_owned(),
        said => said,
    }
}

/// `text`'s words, without those that are or hold a path, Unix or
/// Windows (`C:\x`).
fn words_without_paths(text: &str) -> String {
    text.split_whitespace()
        .filter(|w| !w.contains(['/', '\\']) && !w.contains("[private]"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// `said` with its first letter a capital, unless its first word is a
/// name to keep as written (`wsl.conf`, `desk@one.service`).
fn capitalised(said: &str) -> String {
    let first = said.split_whitespace().next().unwrap_or_default();
    if !first.chars().all(|c| c.is_ascii_lowercase()) {
        return said.to_owned();
    }
    let mut chars = said.chars();
    chars
        .next()
        .map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A finding's key is its line's as written: the same whether a
    /// root hides its path or not.
    #[tokio::test]
    async fn a_key_stays_as_the_list_changes() {
        let dir = ahjo_testkit::fresh_dir("software-boot-keys");
        let file = dir.join("boot-check.txt");
        std::fs::write(&file, "file notes: /retreat/notes.md is missing\n").unwrap();
        let (open, open_keys) = read(Some(file.clone()), &Private::none()).await;
        let hidden = Private::of_roots(vec![std::path::PathBuf::from("/retreat")]);
        let (closed, closed_keys) = read(Some(file), &hidden).await;
        assert_ne!(open, closed);
        assert_eq!(open_keys, closed_keys);
        assert_eq!(open_keys, [key("file notes: /retreat/notes.md is missing")]);
    }

    /// With no report named, none is looked for and the reading says why.
    #[tokio::test]
    async fn no_report_named_is_none_read() {
        let (none, keys) = read(None, &Private::none()).await;
        assert!(matches!(none, Probed::NotRead(ref why) if why.contains("boot_check")));
        assert!(keys.is_empty());
    }

    #[test]
    fn a_key_is_fixed_across_builds() {
        assert_eq!(key("a"), 0xaf63_dc4c_8601_ec8c);
    }

    #[test]
    fn a_clean_boot_check_has_no_findings() {
        assert!(findings("startup matches boot.toml\n").is_empty());
        let found = findings("file x: differs\n\nprobe y: failed: y --check\n  y: broken\n");
        assert_eq!(
            found,
            ["file x: differs", "probe y: failed: y --check\n  y: broken"]
        );
    }

    /// Each kind of finding `host check` writes says what is wrong in a
    /// few words and names no path.
    #[test]
    fn a_finding_says_what_is_wrong_without_its_path() {
        let cases = [
            (
                "file freehand skills (link): /home/u/.freehand/skills differs from /home/u/.agents/skills",
                "Freehand skills link differs",
            ),
            (
                "file wsl.conf: differs from wsl/wsl.conf",
                "wsl.conf differs",
            ),
            (
                "file bashrc: /home/u/.bashrc is missing",
                "Bashrc is missing",
            ),
            (
                "file skills: /home/u/.x is not a link to the folder /srv/y",
                "Skills is not a link",
            ),
            (
                "u web.service: links to /tmp/a, expected /srv/b",
                "web.service links elsewhere",
            ),
            (
                "u web.service: a plain file, not a link (DIFFERENT content as /srv/b)",
                "web.service is a plain file, not a link",
            ),
            (
                "u web.service: not installed (expected link to /srv/b)",
                "web.service is not installed",
            ),
            (
                "u web.service: source missing: /srv/b",
                "web.service has no source",
            ),
            (
                "u web.service: should be running after boot, is failed",
                "web.service is failed",
            ),
            (
                "system ssh.service: should start at boot, is disabled",
                "ssh.service is disabled",
            ),
            (
                "u gone.service: present in the user's unit directory but not in boot.toml",
                "gone.service is not in boot.toml",
            ),
            (
                "probe tailscale: failed: tailscale status",
                "Probe tailscale failed",
            ),
            (
                "disk root: URGENT: 4 GB free (urgent below 10 GB)",
                "Disk root 4 GB free",
            ),
            (
                "disk root: 40 GB free (warn below 50 GB)",
                "Disk root 40 GB free",
            ),
            ("check itself: crashed:", "Check itself crashed"),
            ("file /retreat/x: is missing", "A private one is missing"),
            ("unit gone.service: not linked", "gone.service not linked"),
            ("something odd at /srv/x", "Something odd at"),
            ("/srv/x", "Needs a look"),
            (
                r"file wslconfig: C:\Users\u\.wslconfig differs from wsl\.wslconfig",
                "Wslconfig differs",
            ),
            (r"probe win: failed at C:\Tools\x.exe", "Probe win failed"),
            (r"odd at C:\Program Files\x.exe", "Odd at"),
        ];
        let private = Private::of_roots(vec![std::path::PathBuf::from("/retreat")]);
        for (line, said) in cases {
            assert_eq!(says(line, &private), said, "{line}");
            assert!(!says(line, &private).contains(['/', '\\']), "{line}");
        }
        // A private path's words, spaces and all, are never said; what is
        // wrong still is.
        let line = "file plans: /retreat/My Plans/x differs from /srv/x";
        assert_eq!(says(line, &private), "Plans differs");
        let line = "file /retreat/Secret Name: is missing";
        assert_eq!(says(line, &private), "A private one is missing");
        let line = "file plans: odd at /retreat/Secret Name now";
        assert_eq!(says(line, &private), "Plans odd at");
    }
}
