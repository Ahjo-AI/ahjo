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
//! ([`Private`]).

mod boot;
mod kept;
mod packages;
mod path;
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

use crate::host::processes::private::Private;

/// The file Ubuntu leaves while a restart is needed, and the one naming
/// the packages that asked for it.
const REBOOT_REQUIRED: &str = "/var/run/reboot-required";
const REBOOT_PACKAGES: &str = "/var/run/reboot-required.pkgs";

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
    /// The boot check's report (`[host] boot_check`); none named, none is
    /// read.
    boot_check: Option<PathBuf>,
    node: String,
    /// The shared list of private workspaces (`[host] private_workspaces`)
    /// and the home a `~/` in it is under, read afresh for each reading;
    /// none named, nothing is private.
    private_list: Option<PathBuf>,
    home: Option<PathBuf>,
    /// The reading, kept under the private roots it was taken with.
    kept: Arc<kept::Kept<Vec<PathBuf>, SoftwareShown>>,
}

impl Software {
    pub fn new(
        boot_check: Option<PathBuf>,
        node: String,
        private_list: Option<PathBuf>,
        home: Option<PathBuf>,
    ) -> Software {
        Software {
            boot_check,
            node,
            private_list,
            home,
            kept: kept::Kept::new(),
        }
    }

    fn private(&self) -> Private {
        Private::read(self.private_list.as_deref(), self.home.as_deref())
    }

    /// The reading for a caller asking `fresh` or not, with how old it is
    /// and why a fresh one was not taken.
    pub async fn show(&self, fresh: bool) -> Result<SoftwareShown, Error> {
        let (boot_check, node) = (self.boot_check.clone(), self.node.clone());
        let private = self.private();
        // While the list is unread nothing kept is answered, and what is
        // read now (nothing run, every path hidden) is not kept.
        let Some(roots) = private.roots().map(<[PathBuf]>::to_vec) else {
            return Ok(read(boot_check, node, private).await);
        };
        let got = self
            .kept
            .get(fresh, Instant::now(), &roots, move || {
                read(boot_check, node, private)
            })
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
    /// The reading kept on the node, if one was taken under the private
    /// roots the list names now: never takes one, and gives none while the
    /// list is unread.
    pub(crate) fn kept(&self) -> Option<SoftwareShown> {
        let roots = self.private().roots()?.to_vec();
        self.kept.peek(&roots).map(|(_, reading)| reading)
    }

    /// The boot check's last report, read now, private paths said as
    /// `[private]`, and a key for each finding that stays the same however
    /// the list of private workspaces changes.
    pub(crate) async fn boot_check(&self) -> (Probed<BootCheck>, Vec<u64>) {
        boot::read(self.boot_check.clone(), &self.private()).await
    }
}

async fn read(boot_check_at: Option<PathBuf>, node: String, private: Private) -> SoftwareShown {
    let read_at = now_ms();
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
        async { boot::read(boot_check_at, &private).await.0 },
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
