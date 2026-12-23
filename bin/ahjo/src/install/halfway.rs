//! An upgrade that was ended before it was over. A stop it hears (SIGTERM,
//! SIGHUP, SIGINT: [`Stops`]) it answers itself, by putting the old builds
//! back ([`super::upgrade`]). One it cannot hear, SIGKILL or the machine
//! going down, is mended by what comes after: from before the first file is
//! touched until nothing is left to do, the upgrade keeps a [`Journal`] in
//! the config folder, `upgrade.json`, which says what it replaces, with
//! what, and how far it is ([`Phase`]). The next `ahjo install`, `upgrade`
//! or `uninstall` that finds one, with no upgrade running, first puts that
//! right ([`first`]): one that had not held goes back by the upgrade's own
//! rollback, and one that had held is finished. `ahjo installed` only says
//! it ([`told`]).
//!
//! What each file is now is told by its bytes, never by how far the journal
//! says the upgrade came: a file that is neither the old build's nor the
//! new one's was put there since, and stays.

use std::path::{Path, PathBuf};

use ahjo_core::Error;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::upgrade::{self, Handout, Part};
use super::{Flags, Identity, apps, follow, io, main_pid, previous, release, systemctl};

/// How far an upgrade is.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Phase {
    /// The files in place are being kept beside themselves; none is
    /// replaced yet.
    Keeping,
    /// Files are replaced and servers restarted, or put back after a
    /// failure.
    Placing,
    /// Every server answered as its new build: only tidying is left.
    Held,
}

/// The journal's shape; another number is another release's.
const FORMAT: u32 = 1;

/// What an upgrade keeps on disk of itself while it runs.
#[derive(Serialize, Deserialize)]
pub(super) struct Journal {
    format: u32,
    /// The process that runs it: its half-written files carry this.
    pid: u32,
    phase: Phase,
    /// The health checks' `--timeout`, in seconds.
    timeout: f64,
    /// The apps folder and version of the Windows apps it put there.
    pub windows: Option<(PathBuf, String)>,
    pub handout: Option<Handout>,
    pub parts: Vec<Part>,
}

fn path() -> Result<PathBuf, Error> {
    Ok(Identity::config_dir()
        .map_err(|e| Error::new("no_home", format!("{e:#}")))?
        .join("upgrade.json"))
}

impl Journal {
    /// The journal of an upgrade of `parts` about to begin, not yet on disk.
    pub fn new(
        mut parts: Vec<Part>,
        windows: Option<(PathBuf, String)>,
        handout: Option<Handout>,
        timeout: std::time::Duration,
    ) -> Result<Journal, Error> {
        for part in &mut parts {
            for swap in &mut part.swaps {
                swap.old = match swap.to.exists() {
                    true => Some(release::sha256(&swap.to)?),
                    false => None,
                };
                // One that does not read fails where it goes in, and all goes back.
                swap.new = release::sha256(&swap.from).unwrap_or_default();
            }
            for server in &mut part.servers {
                server.pid = main_pid(&server.service).ok();
            }
        }
        Ok(Journal {
            format: FORMAT,
            pid: std::process::id(),
            phase: Phase::Keeping,
            timeout: timeout.as_secs_f64(),
            windows,
            handout,
            parts,
        })
    }

    /// Writes that the upgrade is at `phase`, down to the disk: what it
    /// does next must not outlive its note.
    pub fn at(&mut self, phase: Phase) -> Result<(), Error> {
        self.phase = phase;
        self.save()
    }

    /// Writes the journal as it is now.
    pub fn save(&self) -> Result<(), Error> {
        use std::io::Write;
        let path = path()?;
        let dir = path.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir).map_err(|e| io("creating", dir, e))?;
        let next = path.with_extension("json.new");
        let text = serde_json::to_vec_pretty(self).expect("a journal is JSON");
        let written = std::fs::File::create(&next)
            .and_then(|mut file| file.write_all(&text).and_then(|()| file.sync_all()))
            .and_then(|()| std::fs::rename(&next, &path))
            .and_then(|()| std::fs::File::open(dir)?.sync_all());
        written.map_err(|e| io("writing", &path, e))
    }

    fn read() -> Result<Option<Journal>, Error> {
        let path = path()?;
        let text = match std::fs::read(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(io("reading", &path, e)),
        };
        let unreadable = |why: String| {
            Error::new(
                "upgrade_unreadable",
                format!(
                    "an upgrade was stopped halfway, and its journal {} does not read here \
                     ({why}). Nothing was changed. The builds it replaced are beside the \
                     installed programs as <program>.previous; once all is as you want it, \
                     remove the journal",
                    path.display()
                ),
            )
        };
        let said: Value = serde_json::from_slice(&text).map_err(|e| unreadable(e.to_string()))?;
        if said["format"] != json!(FORMAT) {
            return Err(unreadable(format!(
                "it is format {}, of another release of Ahjo",
                said["format"]
            )));
        }
        serde_json::from_value(said)
            .map(Some)
            .map_err(|e| unreadable(e.to_string()))
    }

    /// The build it put in: Swarm's, or the first product's.
    fn version(&self) -> &str {
        let main = self.parts.iter().find(|part| part.is_swarm());
        (main.or(self.parts.first())).map_or("another build", |part| &part.version)
    }

    /// Removes what its process left half-written: a copy beside a program,
    /// and the folder a fetched build was unpacked in.
    fn sweep(&self) {
        for swap in self.parts.iter().flat_map(|part| &part.swaps) {
            let _ = std::fs::remove_file(super::unplaced(&swap.to, self.pid));
            if let Some(fetched) = swap.from.parent()
                && (fetched.file_name()).is_some_and(|name| {
                    let name = name.to_string_lossy();
                    name.starts_with(follow::FETCHED) || name.starts_with(release::FETCHED)
                })
            {
                let _ = std::fs::remove_dir_all(fetched);
            }
        }
    }
}

/// Takes the journal away: the upgrade is over, held or put back.
pub(super) fn over() -> Result<(), Error> {
    let path = path()?;
    match std::fs::remove_file(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(io("removing", &path, e)),
        _ => Ok(()),
    }
}

/// Whether there is a journal: of an upgrade that runs now, or, for whoever
/// holds the lock, of one that was stopped halfway.
pub(super) fn is_left() -> bool {
    path().is_ok_and(|path| path.exists())
}

/// What `ahjo installed` says of an upgrade that was stopped halfway, if
/// one was. One that runs now holds the lock, and is not one.
pub(super) fn told() -> Option<String> {
    if !is_left() || follow::hold().is_err() {
        return None;
    }
    Some(match Journal::read() {
        Ok(None) => return None,
        Ok(Some(journal)) => format!(
            "The upgrade to {} was stopped halfway{}. ahjo upgrade puts that right.",
            journal.version(),
            match journal.phase {
                Phase::Keeping => ", before it replaced anything",
                Phase::Placing => ": what is in place may be either build",
                Phase::Held => ", once the new build served",
            }
        ),
        Err(error) => format!("{} ({}).", error.message, error.code),
    })
}

/// Set for the command that goes on, with `--json`, after it put an upgrade
/// right: what it did, for the answer ([`mended`]).
const MENDED: &str = "AHJO_UPGRADE_MENDED";

/// What this command put right before it began, when it did.
pub(super) fn mended() -> Option<String> {
    std::env::var(MENDED).ok().filter(|said| !said.is_empty())
}

/// Before `ahjo install`, `upgrade` or `uninstall` does its own work: puts
/// right an upgrade that was stopped halfway. The command then starts over
/// in this process's place, from the program that is installed now where it
/// was run from one just put back. Answers instead when that was all there
/// was to do: `ahjo upgrade` naming no build, run from an installed program.
pub(super) async fn first(flags: Option<&Flags>, json: bool) -> Result<Option<Value>, Error> {
    if !is_left() {
        return Ok(None);
    }
    // An upgrade that runs now is not one that was stopped.
    let Ok(held) = follow::hold() else {
        return Ok(None);
    };
    let Some(journal) = Journal::read()? else {
        return Ok(None);
    };
    let running = std::env::current_exe()
        .map_err(|e| Error::new("io", format!("finding the running ahjo: {e}")))?;
    // As Linux names one replaced since it started: the watch's may be.
    let running = match running.to_string_lossy().strip_suffix(" (deleted)") {
        Some(replaced) => PathBuf::from(replaced),
        None => running,
    };
    let installed = (journal.parts.iter().flat_map(|part| &part.swaps))
        .map(|swap| swap.to.clone())
        .find(|to| super::placed::same_file(to, &running));
    let mut stops = Stops::new()?;
    let said = mend(journal, &mut stops).await?;
    drop(held);
    if let Some(signal) = stops.heard() {
        return Err(Error::new(
            "upgrade_stopped",
            format!("{said} The command itself was then stopped ({signal}) and did nothing more"),
        ));
    }
    let nothing_named = flags
        .is_some_and(|flags| !flags.names_build() && !flags.watch && flags.automatic.is_none());
    if installed.is_some() && nothing_named && follow::load()?.is_none() {
        return Ok(Some(json!({ "summary": said, "changed": true })));
    }
    if !json {
        eprintln!("{said}");
    }
    Err(go_on(
        &installed.unwrap_or(running),
        json.then_some(&said),
        &said,
    ))
}

/// Runs this command again as `program`, in this process's place: it also
/// hears signals as any command does, which this process no longer would.
#[cfg(unix)]
fn go_on(program: &Path, tell: Option<&String>, said: &str) -> Error {
    use std::os::unix::process::CommandExt;
    let mut command = std::process::Command::new(program);
    command.args(std::env::args_os().skip(1));
    if let Some(tell) = tell {
        command.env(MENDED, tell);
    }
    let error = command.exec();
    Error::new(
        "io",
        format!(
            "{said} The command itself did nothing more: running {}: {error}. Run it again",
            program.display()
        ),
    )
}

#[cfg(not(unix))]
fn go_on(_program: &Path, _tell: Option<&String>, said: &str) -> Error {
    Error::new("unsupported", said)
}

/// Puts the upgrade of `journal` right, and says how. The journal stays
/// where trying again may do better: systemd does not answer, a stop came
/// meanwhile, or what was put in place could not be recorded. It goes where
/// a server did not come back on its old build: that is said here, and an
/// upgrade to another build must be free to mend it.
async fn mend(mut journal: Journal, stops: &mut Stops) -> Result<String, Error> {
    let version = journal.version().to_owned();
    let stopped = format!("The upgrade to {version} was stopped before it was over");
    let again = |error: Error| {
        Error::new(
            error.code,
            format!(
                "{stopped}, and could not be put right: {}. The next ahjo upgrade tries again",
                error.message
            ),
        )
    };
    if journal.phase == Phase::Placing {
        systemctl(&["show-environment"]).map_err(again)?;
    }
    journal.sweep();
    // What this process half-writes, if it is killed too, is its own.
    journal.pid = std::process::id();
    journal.save()?;
    let mut left = Vec::new();
    let done = match journal.phase {
        Phase::Keeping => {
            for swap in journal.parts.iter().flat_map(|part| &part.swaps) {
                let _ = std::fs::remove_file(previous(&swap.to));
            }
            drop_windows(&journal);
            Ok(format!("{stopped}, and had replaced nothing."))
        }
        Phase::Placing => {
            let timeout =
                std::time::Duration::try_from_secs_f64(journal.timeout).unwrap_or(super::WAIT);
            journal
                .parts
                .retain_mut(|part| as_it_stands(part, &mut left));
            // Which servers ran the new build is lost once files go back.
            journal.save()?;
            step("read");
            drop_windows(&journal);
            let parts = std::mem::take(&mut journal.parts);
            match parts.is_empty() {
                true => Ok(format!("{stopped}.")),
                false => {
                    let ended = upgrade::roll_back(parts, stopped.clone(), timeout).await;
                    match ended.code == "upgrade_failed" {
                        true => Ok(ended.message),
                        false if stops.heard().is_some() => return Err(again(ended)),
                        false => Err(ended),
                    }
                }
            }
        }
        Phase::Held => {
            finish(&journal, &mut left).map_err(again)?;
            Ok(format!(
                "{stopped}, once the new build served: it stays, and is finished."
            ))
        }
    };
    let left = match left.is_empty() {
        true => String::new(),
        false => format!(" {}", left.join(" ")),
    };
    over()?;
    match done {
        Ok(said) => Ok(format!("{said}{left}")),
        Err(error) => Err(Error::new(
            error.code,
            format!(
                "{}{left}\nThe command itself did nothing more",
                error.message
            ),
        )),
    }
}

fn drop_windows(journal: &Journal) {
    if let Some((dir, version)) = &journal.windows {
        apps::remove(dir, version);
    }
}

/// Reads off the disk how far `part` got, for the rollback. Answers whether
/// there is anything of it to put back: not where its program was replaced
/// since, or is the new build with no old one kept, as another upgrade
/// leaves it. Such a part stays as it is, with its servers running.
fn as_it_stands(part: &mut Part, left: &mut Vec<String>) -> bool {
    let program = part.program.clone();
    let mut stays = false;
    part.swaps.retain_mut(|swap| {
        let now = release::sha256(&swap.to).ok();
        let kept = previous(&swap.to);
        swap.kept = swap.old.is_some() && kept.exists();
        swap.placed = false;
        if now == swap.old {
            return true;
        }
        let why = if now.as_ref() != Some(&swap.new) {
            "is of neither build, so it was replaced since"
        } else if swap.old.is_some() && release::sha256(&kept).ok() != swap.old {
            "is the new build, and the one before it is no longer kept"
        } else {
            swap.placed = true;
            return true;
        };
        left.push(format!("{} {why}: it is left as it is.", swap.to.display()));
        stays |= swap.to == program;
        false
    });
    if stays {
        // One the upgrade had stopped would stay so.
        for server in &part.servers {
            if server.restarted && super::is_down(&super::state(&server.service)) {
                left.push(match systemctl(&["start", &server.service]) {
                    Ok(_) => format!("Started {}, which it had stopped.", server.service),
                    Err(error) => format!("{} is stopped: {}.", server.service, error.message),
                });
            }
        }
        return false;
    }
    let is_new = (part.swaps.iter()).any(|swap| swap.to == program && swap.placed);
    for server in &mut part.servers {
        // Started since the program was replaced, by the upgrade, by
        // systemd after a crash, or with the machine: it runs the new one.
        server.restarted |= is_new && server.pid != main_pid(&server.service).ok();
    }
    part.touched =
        part.swaps.iter().any(|swap| swap.placed) || part.servers.iter().any(|s| s.restarted);
    true
}

/// The tidying a held upgrade had left.
fn finish(journal: &Journal, left: &mut Vec<String>) -> Result<(), Error> {
    let mut all_new = true;
    for swap in journal.parts.iter().flat_map(|part| &part.swaps) {
        let is_new = release::sha256(&swap.to).is_ok_and(|now| now == swap.new);
        all_new &= is_new;
        match (&swap.record, is_new) {
            (Some(record), true) => record.keep(&swap.to)?,
            (_, true) => {}
            (_, false) => left.push(format!(
                "{} was replaced since: it is left as it is.",
                swap.to.display()
            )),
        }
        let _ = std::fs::remove_file(previous(&swap.to));
    }
    if let Some((dir, version)) = &journal.windows
        && let Err(error) = apps::prune(dir, version)
    {
        left.push(format!("{}.", error.message));
    }
    if let (Some((dir, programs, version)), true) = (&journal.handout, all_new)
        && let Err(error) = apps::hand_out(programs, dir, version, true)
    {
        left.push(format!(
            "It is not handed out to the machines that follow this one: {}; ahjo install hands \
             it out.",
            error.message
        ));
    }
    Ok(())
}

/// The signals that ask a command to stop, heard rather than left to end
/// it. Once made, this process hears them to its end. One that was ignored
/// when it began stays so: `nohup ahjo upgrade` outlives its terminal.
#[cfg(unix)]
pub(super) struct Stops {
    signals: Vec<(&'static str, tokio::signal::unix::Signal)>,
    heard: Option<&'static str>,
    /// Nothing ends for a stop: it is only known that one came.
    waits: bool,
}

#[cfg(unix)]
impl Stops {
    pub fn new() -> Result<Stops, Error> {
        use tokio::signal::unix::SignalKind;
        Stops::of(&[
            ("SIGTERM", SignalKind::terminate()),
            ("SIGHUP", SignalKind::hangup()),
            ("SIGINT", SignalKind::interrupt()),
        ])
    }

    /// For the watch, which waits for its update to end, and hears the
    /// SIGTERM its unit stops it with already.
    pub fn waiting() -> Result<Stops, Error> {
        let term = tokio::signal::unix::SignalKind::terminate();
        let stops = Stops::of(&[("SIGTERM", term)])?;
        Ok(Stops {
            waits: true,
            ..stops
        })
    }

    fn of(kinds: &[(&'static str, tokio::signal::unix::SignalKind)]) -> Result<Stops, Error> {
        use tokio::signal::unix::signal;
        // Linux says them as a mask, bit n-1 for signal n.
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        let ignored = (status.lines())
            .find_map(|line| line.strip_prefix("SigIgn:"))
            .and_then(|mask| u64::from_str_radix(mask.trim(), 16).ok())
            .unwrap_or(0);
        let mut signals = Vec::new();
        for &(name, kind) in kinds {
            if ignored & (1 << (kind.as_raw_value() - 1)) != 0 {
                continue;
            }
            let heard =
                signal(kind).map_err(|e| Error::new("io", format!("watching for a stop: {e}")))?;
            signals.push((name, heard));
        }
        Ok(Stops {
            signals,
            heard: None,
            waits: false,
        })
    }

    fn poll(&mut self, cx: &mut std::task::Context<'_>) -> std::task::Poll<&'static str> {
        if self.heard.is_none() {
            self.heard = (self.signals.iter_mut())
                .find_map(|(name, signal)| signal.poll_recv(cx).is_ready().then_some(*name));
        }
        match self.heard {
            Some(name) => std::task::Poll::Ready(name),
            None => std::task::Poll::Pending,
        }
    }

    /// The signal that asked to stop, once one does.
    pub async fn recv(&mut self) -> &'static str {
        if self.waits {
            return std::future::pending().await;
        }
        std::future::poll_fn(|cx| self.poll(cx)).await
    }

    /// The signal to end for, if one has asked by now.
    pub fn heard(&mut self) -> Option<&'static str> {
        if self.waits { None } else { self.asked() }
    }

    /// The signal that has asked to stop by now, also where that waits.
    pub fn asked(&mut self) -> Option<&'static str> {
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        match self.poll(&mut cx) {
            std::task::Poll::Ready(name) => Some(name),
            std::task::Poll::Pending => None,
        }
    }
}

/// Elsewhere no upgrade runs (`linux_only`).
#[cfg(not(unix))]
pub(super) struct Stops;

#[cfg(not(unix))]
impl Stops {
    pub fn new() -> Result<Stops, Error> {
        Ok(Stops)
    }
    pub fn waiting() -> Result<Stops, Error> {
        Ok(Stops)
    }
    pub async fn recv(&mut self) -> &'static str {
        std::future::pending().await
    }
    pub fn heard(&mut self) -> Option<&'static str> {
        None
    }
    pub fn asked(&mut self) -> Option<&'static str> {
        None
    }
}

/// A step of an upgrade. In a debug build a test ends the process at one:
/// `AHJO_UPGRADE_STOPS`, as `<step>=<signal>` with commas between.
#[cfg(debug_assertions)]
pub(super) fn step(name: &str) {
    let Ok(stops) = std::env::var("AHJO_UPGRADE_STOPS") else {
        return;
    };
    for (at, signal) in stops.split(',').filter_map(|stop| stop.split_once('=')) {
        if at == name {
            let _ = std::process::Command::new("kill")
                .args([&format!("-{signal}"), &std::process::id().to_string()])
                .status();
            // Until the signal has come through.
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }
}

#[cfg(not(debug_assertions))]
pub(super) fn step(_name: &str) {}
