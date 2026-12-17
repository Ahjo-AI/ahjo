//! The software reading behind `software_show`: what is installed, what is
//! behind and which copies on the user's `PATH` shadow newer ones.
//!
//! It is read when asked and kept for an hour, read anew at most once a
//! minute, and never waited behind ([`kept`]); nothing reads it on a
//! schedule. Each part is a probe with a deadline of its own, and a
//! probe that fails or overruns says why in its `not_read` instead of
//! failing the reading. No probe changes the machine: apt's lists are read
//! as unattended-upgrades last left them (no `apt update`), Homebrew is
//! asked with its auto-update off, and only the known harnesses and tools
//! are ever run, with `--version`.
//!
//! The programs are looked up on the user's login `PATH`, read from their
//! login shell ([`path::login`]), not on the node's own: a systemd unit's
//! `PATH` is the unit's, not what the user's terminals and agents run.
//!
//! The user's private folders are never listed, probed or named
//! ([`private`]).

mod kept;
mod packages;
mod path;
mod private;
mod run;
mod version;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

use ahjo_core::Error;
use ahjo_host_contract::{
    UNAVAILABLE,
    software::{BootCheck, Probed, SoftwareShow, SoftwareShown, SoftwareToolKind, Ubuntu},
};
use ahjo_node_kit::{Command, Effect};

use private::Private;

/// Where landmass-host's boot check writes its report when `[host]
/// boot_check` names no other file.
pub const BOOT_CHECK: &str = "/srv/data/landmass-host/boot-check.txt";
/// The file Ubuntu leaves while a restart is needed, and the one naming
/// the packages that asked for it.
const REBOOT_REQUIRED: &str = "/var/run/reboot-required";
const REBOOT_PACKAGES: &str = "/var/run/reboot-required.pkgs";
/// What a boot check writes when it found nothing.
const BOOT_CLEAN: &str = "startup matches boot.toml";

/// The agent harnesses, then the tools agents use, as the reading lists
/// them, each with the argument that makes it say its version. Only these
/// are ever run.
pub(crate) const TOOLS: &[(&str, SoftwareToolKind, &str)] = &[
    ("claude", SoftwareToolKind::Harness, "--version"),
    ("codex", SoftwareToolKind::Harness, "--version"),
    ("grok", SoftwareToolKind::Harness, "--version"),
    ("agy", SoftwareToolKind::Harness, "--version"),
    ("freehand", SoftwareToolKind::Harness, "--version"),
    ("pi", SoftwareToolKind::Harness, "--version"),
    ("node", SoftwareToolKind::Tool, "--version"),
    ("uv", SoftwareToolKind::Tool, "--version"),
    ("bd", SoftwareToolKind::Tool, "--version"),
    ("docker", SoftwareToolKind::Tool, "--version"),
    ("gh", SoftwareToolKind::Tool, "--version"),
    ("git", SoftwareToolKind::Tool, "--version"),
    ("tmux", SoftwareToolKind::Tool, "-V"),
    ("rustc", SoftwareToolKind::Tool, "--version"),
    ("cargo", SoftwareToolKind::Tool, "--version"),
];

/// The reading, kept ([`kept`]).
pub struct Software {
    boot_check: PathBuf,
    node: String,
    kept: Arc<kept::Kept<SoftwareShown>>,
}

impl Software {
    pub fn new(boot_check: PathBuf, node: String) -> Software {
        Software {
            boot_check,
            node,
            kept: kept::Kept::new(),
        }
    }

    /// The reading for a caller asking `fresh` or not, with how old it is
    /// and why a fresh one was not taken.
    pub async fn show(&self, fresh: bool) -> Result<SoftwareShown, Error> {
        let (boot_check, node) = (self.boot_check.clone(), self.node.clone());
        let got = self
            .kept
            .get(fresh, Instant::now(), move || read(boot_check, node))
            .await
            .ok_or_else(|| Error::new(UNAVAILABLE, "the software reading failed; ask again"))?;
        Ok(SoftwareShown {
            age_seconds: got.at.elapsed().as_secs(),
            fresh_refused: got.fresh_refused,
            is_reading_again: got.is_reading_again,
            ..got.value
        })
    }
}

impl Software {
    /// The reading kept on the node, if one was taken: never takes one.
    pub(crate) fn kept(&self) -> Option<SoftwareShown> {
        self.kept.peek().map(|(_, reading)| reading)
    }

    /// The boot check's last report, read now, private paths said as
    /// `[private]`.
    pub(crate) async fn boot_check(&self) -> Probed<BootCheck> {
        boot_check(self.boot_check.clone(), &Private::of_this_user()).await
    }
}

async fn read(boot_check_at: PathBuf, node: String) -> SoftwareShown {
    let read_at = now_ms();
    let private = Private::of_this_user();
    let search = path::login(&private).await;
    let env = run::Env::on(&search.dirs, private.clone());
    let (copies, (ubuntu, homebrew, npm), boot_check) = tokio::join!(
        path::copies(search.dirs.clone(), private.clone()),
        async {
            tokio::join!(
                ubuntu(&env),
                packages::brew_outdated(&env),
                packages::npm_behind(&env)
            )
        },
        boot_check(boot_check_at, &private),
    );
    let (tools, shadowed, not_compared) = path::judge(&copies, &env).await;
    SoftwareShown {
        node,
        read_at,
        age_seconds: 0,
        fresh_refused: None,
        is_reading_again: false,
        path: search,
        ubuntu,
        homebrew,
        npm,
        tools,
        shadowed,
        not_compared,
        boot_check,
    }
}

async fn ubuntu(env: &run::Env) -> Ubuntu {
    let kernel = tokio::fs::read_to_string("/proc/sys/kernel/osrelease")
        .await
        .ok()
        .map(|release| release.trim().to_owned())
        .filter(|release| !release.is_empty());
    let restart_for = tokio::fs::read_to_string(REBOOT_PACKAGES)
        .await
        .map(|names| {
            let mut names: Vec<String> = names
                .lines()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .collect();
            names.dedup();
            names
        })
        .unwrap_or_default();
    Ubuntu {
        kernel,
        is_restart_needed: Path::new(REBOOT_REQUIRED).exists(),
        restart_for,
        updates: packages::apt_updates(env).await,
    }
}

async fn boot_check(file: PathBuf, private: &Private) -> Probed<BootCheck> {
    let read = async {
        let text = tokio::fs::read_to_string(&file).await?;
        let changed = tokio::fs::metadata(&file).await?.modified()?;
        Ok::<_, std::io::Error>((text, changed))
    };
    match read.await {
        Ok((text, changed)) => Probed::Read(BootCheck {
            checked_at: changed
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64),
            findings: findings(&private.scrub(&text)),
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Probed::NotRead(format!("no boot check report at {}", file.display()))
        }
        Err(e) => Probed::NotRead(format!("{}: {e}", file.display())),
    }
}

/// The report's findings, one a line, without the line a clean check
/// writes.
fn findings(report: &str) -> Vec<String> {
    report
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty() && line.trim() != BOOT_CLEAN)
        .map(str::to_owned)
        .collect()
}

pub(crate) fn commands(software: Arc<Software>) -> Vec<Command> {
    vec![
        Command::for_request(Effect::Reads, move |args: SoftwareShow| {
            let software = software.clone();
            async move { software.show(args.fresh.unwrap_or_default()).await }
        })
        // npm asks its registry which globals are behind.
        .open_world(),
    ]
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clean_boot_check_has_no_findings() {
        assert!(findings("startup matches boot.toml\n").is_empty());
        assert_eq!(
            findings("file x: differs\n\nunit y: failed\n"),
            ["file x: differs", "unit y: failed"]
        );
    }
}
