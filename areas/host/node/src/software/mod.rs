//! The software reading behind `software_show`: what is installed, what is
//! behind and which copies on the user's `PATH` shadow newer ones.
//!
//! It is read when asked and kept for an hour ([`KEEP`]); nothing reads it
//! on a schedule. Each part is a probe with a deadline of its own, and a
//! probe that fails or overruns says why in its `not_read` instead of
//! failing the reading. No probe changes the machine: apt's lists are read
//! as unattended-upgrades last left them (no `apt update`), Homebrew is
//! asked with its auto-update off, and only the known harnesses and tools
//! are ever run, with `--version`.
//!
//! The programs are looked up on the user's login `PATH`, read from their
//! login shell ([`path::login`]), not on the node's own: a systemd unit's
//! `PATH` is the unit's, not what the user's terminals and agents run.

mod packages;
mod path;
mod run;
mod version;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use ahjo_core::Error;
use ahjo_host_contract::software::{
    BootCheck, Probed, SoftwareShow, SoftwareShown, SoftwareToolKind, Ubuntu,
};
use ahjo_node_kit::{Command, Effect};
use tokio::sync::Mutex;

/// Where landmass-host's boot check writes its report when `[host]
/// boot_check` names no other file.
pub const BOOT_CHECK: &str = "/srv/data/landmass-host/boot-check.txt";
/// How long a reading is answered again before it is read anew.
pub const KEEP: Duration = Duration::from_secs(3600);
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

/// The reading, kept for [`KEEP`].
pub struct Software {
    boot_check: PathBuf,
    node: String,
    kept: Mutex<Option<(std::time::Instant, SoftwareShown)>>,
}

impl Software {
    pub fn new(boot_check: PathBuf, node: String) -> Software {
        Software {
            boot_check,
            node,
            kept: Mutex::new(None),
        }
    }

    /// The kept reading while it is younger than [`KEEP`] and `fresh` is
    /// not asked for, else a new one. Callers at the same time share one
    /// reading.
    pub async fn show(&self, fresh: bool) -> SoftwareShown {
        let mut kept = self.kept.lock().await;
        if let Some((at, shown)) = kept.as_ref()
            && !fresh
            && at.elapsed() < KEEP
        {
            return shown.clone();
        }
        let shown = self.read().await;
        *kept = Some((std::time::Instant::now(), shown.clone()));
        shown
    }

    async fn read(&self) -> SoftwareShown {
        let read_at = now_ms();
        let search = path::login().await;
        let env = run::Env::on(&search.dirs);
        let (copies, (ubuntu, homebrew, npm), boot_check) = tokio::join!(
            path::copies(search.dirs.clone()),
            async {
                tokio::join!(
                    ubuntu(&env),
                    packages::brew_outdated(&env),
                    packages::npm_behind(&env)
                )
            },
            boot_check(self.boot_check.clone()),
        );
        let (tools, shadowed, not_compared) = path::judge(&copies, &env).await;
        SoftwareShown {
            node: self.node.clone(),
            read_at,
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

async fn boot_check(file: PathBuf) -> Probed<BootCheck> {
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
            findings: findings(&text),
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
            async move { Ok::<_, Error>(software.show(args.fresh.unwrap_or_default()).await) }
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
