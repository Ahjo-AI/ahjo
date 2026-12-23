//! An installed app updating itself from the node it was installed from
//! (ARCHITECTURE.md, Install and upgrade). The install script leaves
//! `install.json` beside the apps, naming that node; an app with none
//! beside it (the user's own, a build run where cargo put it) never
//! offers anything.
//!
//! The node hands out the builds of its own commit (`/apps/<platform>`).
//! When their version is not this app's, [`Updates`] offers them: every
//! file is fetched and checked against its SHA-256 before any is put in
//! place, each is then swapped in by renaming (a running app keeps running
//! from its old file, so Brain and Desk need not close for Swarm to
//! update), and the app starts its new build with the arguments it was
//! given and quits. The old files are removed the next time an app starts.
//!
//! Each check the node answers, and each failed update, the app also
//! tells the node what the install holds and how its last update went
//! ([`report`]): when that changed, else at most hourly. An open app
//! checks every six hours too. A failed update is kept beside the apps
//! until the files are another build, so it is still told after a restart;
//! every app of the install tells the build of the files, not its own. The
//! node lists the install with the other machines that install from it
//! (`ahjo installed`).
//!
//! An app knows Ahjo's versions its build reaches (`ahjo_core::versions`,
//! from its build script). Before restarting into a new build it leaves the
//! build it was beside the apps, so the new one, if both are versions, says
//! what moved between them once ([`Updates::moved`]).

use crate::link::http::{error_text, parse};
use ahjo_core::apps::{Attempt, Report, ReportedProduct};
use gpui::{App, Context, Window};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

/// What the install script writes beside the apps.
pub const INSTALL: &str = "install.json";

/// This platform's name in the node's `/apps/<platform>`.
pub const PLATFORM: &str = if cfg!(windows) { "windows" } else { "linux" };

/// An install this app runs from.
#[derive(Clone, Debug, PartialEq)]
pub struct Install {
    /// The folder holding the apps and `install.json`.
    pub dir: PathBuf,
    /// The node the apps came from: `http://rig.tail1.ts.net:7300`.
    pub from: String,
    /// This app's file and the arguments it was started with, as at start:
    /// once swapped, the running file has another name.
    exe: PathBuf,
    args: Vec<String>,
}

#[derive(Deserialize)]
struct Written {
    from: String,
}

impl Install {
    /// The install beside this app's file, if there is one.
    pub fn here() -> Option<Install> {
        let exe = std::env::current_exe().ok()?;
        let install = Install::at(exe.parent()?)?;
        Some(Install {
            exe,
            args: std::env::args().skip(1).collect(),
            ..install
        })
    }

    /// The install in `dir`, if `install.json` there reads.
    pub fn at(dir: &Path) -> Option<Install> {
        let text = std::fs::read(dir.join(INSTALL)).ok()?;
        let written: Written = serde_json::from_slice(&text).ok()?;
        Some(Install {
            dir: dir.to_owned(),
            from: written.from.trim_end_matches('/').to_owned(),
            exe: PathBuf::new(),
            args: vec![],
        })
    }

    /// The node's name, as the tooltip says it: `rig` for
    /// `http://rig.tail1.ts.net:7300`, an address whole.
    pub fn node_name(&self) -> &str {
        let host = self.from.trim_start_matches("http://");
        let host = host.split([':', '/']).next().unwrap_or(host);
        if host.parse::<std::net::IpAddr>().is_ok() {
            return host;
        }
        host.split('.').next().unwrap_or(host)
    }
}

/// What the node hands out for this platform.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Manifest {
    pub version: String,
    /// The version it is, Ahjo 13, when the node knows it as one.
    #[serde(default)]
    pub number: Option<u32>,
    pub files: Vec<File>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct File {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

impl Manifest {
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
}

/// How long a stalled read waits; a download as a whole may take as long
/// as it keeps moving.
const STALL: Duration = Duration::from_secs(30);

/// One GET of `path` from `base` (`http://host:port`), its whole answer.
fn get(base: &str, path: &str) -> Result<Vec<u8>, String> {
    send(base, "GET", path, None)
}

/// One request to `base`, with `body` as JSON when there is one.
fn send(base: &str, method: &str, path: &str, body: Option<&[u8]>) -> Result<Vec<u8>, String> {
    let host = base.trim_start_matches("http://").trim_end_matches('/');
    let addr = if host.contains(':') {
        host.to_owned()
    } else {
        format!("{host}:80")
    };
    let to = addr
        .to_socket_addrs()
        .map_err(|e| format!("{host}: {e}"))?
        .next()
        .ok_or_else(|| format!("{host} has no address"))?;
    let mut s = TcpStream::connect_timeout(&to, Duration::from_secs(10))
        .map_err(|e| format!("{host}: {e}"))?;
    s.set_read_timeout(Some(STALL)).map_err(|e| e.to_string())?;
    let head = match body {
        Some(body) => format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        ),
        None => String::new(),
    };
    write!(
        s,
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nAccept-Encoding: identity\r\n{head}\r\n"
    )
    .and_then(|()| s.write_all(body.unwrap_or_default()))
    .map_err(|e| format!("{host}: {e}"))?;
    let mut all = Vec::new();
    s.read_to_end(&mut all)
        .map_err(|e| format!("{host}: {e}"))?;
    let (status, body) = parse(&all)?;
    if status == 200 {
        Ok(body)
    } else {
        Err(error_text(status, &body))
    }
}

/// What the install's node hands out now.
pub fn offered(install: &Install) -> Result<Manifest, String> {
    let body = get(&install.from, &format!("/apps/{PLATFORM}"))?;
    serde_json::from_slice(&body).map_err(|e| format!("the node's list of apps does not read: {e}"))
}

/// Where an install keeps the last update that failed, beside the apps:
/// `{"from": build, "attempt": ...}`. It holds while the files are that
/// build, across restarts; once they are another, an update went through.
const FAILED: &str = ".update-failed";

/// Where an install keeps the build its files are, once Update put them in
/// place: every app of the install reports that, also one still running
/// an older build after another app updated the files.
const VERSION: &str = ".version";

/// The build the install's files are: as Update last put them in place,
/// else as the app `own` runs, which the installer put there.
fn files_version(install: &Install, own: &str) -> String {
    (std::fs::read_to_string(install.dir.join(VERSION)).ok())
        .map(|text| text.trim().to_owned())
        .filter(|version| !version.is_empty())
        .unwrap_or_else(|| own.to_owned())
}

#[derive(Serialize, Deserialize)]
struct Failed {
    from: String,
    attempt: Attempt,
}

/// Keeps that the install, its files as the app `own` sees them, could
/// not take `version` at `now`, and why.
pub fn note_failure(install: &Install, own: &str, version: &str, why: &str, now: u64) {
    let failed = Failed {
        from: files_version(install, own),
        attempt: Attempt {
            at: now,
            outcome: "failed".into(),
            version: Some(version.to_owned()),
            error: Some(ahjo_core::Error::new("update_failed", why)),
        },
    };
    let text = serde_json::to_vec(&failed).expect("a failure is JSON");
    if let Err(e) = std::fs::write(install.dir.join(FAILED), text) {
        log::warn!("keeping the failed update: {e}");
    }
}

/// The last update that failed while the files are build `files`.
fn last_failure(install: &Install, files: &str) -> Option<Attempt> {
    let file = install.dir.join(FAILED);
    let failed: Failed = serde_json::from_slice(&std::fs::read(&file).ok()?).ok()?;
    // One from files before these is left for the next failure to
    // replace: removing it here could take one another app just wrote.
    (failed.from == files).then_some(failed.attempt)
}

/// What this install tells its node of itself (`ahjo_core::apps::Report`),
/// as the app `own` sees it: each of Ahjo's files in the install at the
/// build they are, and its last update: one that failed while the files
/// are that build, or else when this app's file was put in place.
pub fn report_of(install: &Install, own: &str) -> Report {
    let own = files_version(install, own);
    let own = own.as_str();
    let products = (KNOWN.iter())
        .filter(|name| install.dir.join(name).exists())
        .map(|name| ReportedProduct {
            product: (*name).to_owned(),
            instance: None,
            version: Some(own.to_owned()),
            health: None,
        })
        .collect();
    let last = last_failure(install, own).or_else(|| {
        std::fs::metadata(&install.exe)
            .and_then(|file| file.modified())
            .ok()
            .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|at| Attempt {
                at: at.as_secs(),
                outcome: "updated".into(),
                version: Some(own.to_owned()),
                error: None,
            })
    });
    let var = |names: &[&str]| {
        (names.iter()).find_map(|name| std::env::var(name).ok().filter(|v| !v.is_empty()))
    };
    // As the node names its device: Windows' name in lower case.
    let device = var(&["COMPUTERNAME", "HOSTNAME"])
        .or_else(|| std::fs::read_to_string("/proc/sys/kernel/hostname").ok())
        .map_or_else(|| "unknown".to_owned(), |name| name.trim().to_lowercase());
    Report {
        device,
        user: var(&["USERNAME", "USER"]).unwrap_or_else(|| "unknown".into()),
        environment: PLATFORM.into(),
        products,
        automatic: None,
        last,
        seen_at: None,
    }
}

/// Sends `report` to the install's node.
pub fn report(install: &Install, report: &Report) -> Result<(), String> {
    let body = serde_json::to_vec(report).map_err(|e| e.to_string())?;
    send(&install.from, "POST", "/apps/report", Some(&body)).map(drop)
}

/// How often an app tells its node the same again.
const REPORT_AGAIN: Duration = Duration::from_secs(60 * 60);

/// How often an open app asks its node, and so reports, when nothing else
/// made it: well within the day after which the node counts it offline.
const ASK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Fetches every file `manifest` names and puts them in place in
/// `install.dir`. Nothing in place changes unless every file arrived whole;
/// a swap that fails half way puts back what it moved.
pub fn fetch(install: &Install, manifest: &Manifest) -> Result<(), String> {
    let staging = install.dir.join(format!(".update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| format!("{}: {e}", staging.display()))?;
    let done = (|| {
        known(manifest)?;
        for f in &manifest.files {
            let bytes = get(&install.from, &format!("/apps/{PLATFORM}/{}", f.name))?;
            if bytes.len() as u64 != f.size || hex(&Sha256::digest(&bytes)) != f.sha256 {
                return Err(format!("{} arrived damaged; nothing was changed", f.name));
            }
            let at = staging.join(&f.name);
            std::fs::write(&at, &bytes).map_err(|e| format!("{}: {e}", at.display()))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o755))
                    .map_err(|e| format!("{}: {e}", at.display()))?;
            }
        }
        swap(&install.dir, &staging, manifest)?;
        if let Err(e) = std::fs::write(install.dir.join(VERSION), &manifest.version) {
            log::warn!("noting the build put in place: {e}");
        }
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&staging);
    done
}

/// The files an install of this platform holds; Update takes no other, so
/// a node cannot plant a library beside the apps.
const KNOWN: &[&str] = if cfg!(windows) {
    ahjo_core::apps::WINDOWS
} else {
    ahjo_core::apps::LINUX
};

/// Refuses a manifest naming a file no install holds, or one twice.
fn known(manifest: &Manifest) -> Result<(), String> {
    for (i, f) in manifest.files.iter().enumerate() {
        if !KNOWN.contains(&f.name.as_str()) {
            return Err(format!(
                "the node offers {:?}, which is not one of Ahjo's own files; nothing was changed",
                f.name
            ));
        }
        if manifest.files[..i].iter().any(|g| g.name == f.name) {
            return Err(format!(
                "the node names {} twice; nothing was changed",
                f.name
            ));
        }
    }
    Ok(())
}

/// Moves each file from `staging` into `dir`, the one there renamed aside
/// first (Windows lets a running program's file be renamed, not replaced).
fn swap(dir: &Path, staging: &Path, manifest: &Manifest) -> Result<(), String> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or_default();
    let mut moved: Vec<(PathBuf, Option<PathBuf>)> = vec![];
    for f in &manifest.files {
        let at = dir.join(&f.name);
        let aside = at
            .exists()
            .then(|| dir.join(format!("{}.{stamp}.old", f.name)));
        let step = aside
            .as_ref()
            .map_or(Ok(()), |aside| std::fs::rename(&at, aside))
            .and_then(|()| std::fs::rename(staging.join(&f.name), &at));
        if let Err(e) = step {
            // Back as it was: this file's old one back, and for those
            // already moved, the new ones out and the old ones in.
            if let Some(aside) = &aside
                && !at.exists()
            {
                let _ = std::fs::rename(aside, &at);
            }
            for (at, aside) in moved.iter().rev() {
                let _ = std::fs::remove_file(at);
                if let Some(aside) = aside {
                    let _ = std::fs::rename(aside, at);
                }
            }
            return Err(format!("{}: {e}; the apps are as they were", at.display()));
        }
        moved.push((at, aside));
    }
    Ok(())
}

/// Removes the files earlier updates set aside; one still running stays.
pub fn tidy(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().ends_with(".old") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Where an app leaves the build it was when Update restarts it: one file
/// for each app, beside the apps.
fn was_file(install: &Install) -> Option<PathBuf> {
    let name = install.exe.file_name()?.to_string_lossy().into_owned();
    Some(install.dir.join(format!(".updated-from.{name}")))
}

/// The build this app was before Update restarted it, read once: the
/// file goes as it is read.
fn was(install: &Install) -> Option<String> {
    let file = was_file(install)?;
    let text = std::fs::read_to_string(&file).ok()?;
    // Left behind, it would say what moved on every start.
    if let Err(e) = std::fs::remove_file(&file) {
        log::warn!("could not remove {}: {e}", file.display());
    }
    Some(text.trim().to_owned()).filter(|t| !t.is_empty())
}

/// Starts the app's file as it was started, leaving `own`, the build it
/// was, for the new one to read.
pub fn relaunch(install: &Install, own: &str) -> Result<(), String> {
    let left = was_file(install);
    if let Some(file) = &left
        && let Err(e) = std::fs::write(file, own)
    {
        // The update goes ahead; the new build only cannot say what moved.
        log::warn!("could not write {}: {e}", file.display());
    }
    std::process::Command::new(&install.exe)
        .args(&install.args)
        .current_dir(&install.dir)
        .spawn()
        .map(drop)
        .map_err(|e| {
            if let Some(file) = &left {
                let _ = std::fs::remove_file(file);
            }
            format!("starting {}: {e}", install.exe.display())
        })
}

/// Where an update stands.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// Nothing to offer: this app is the node's build, or none is known.
    Current,
    /// The node hands out another build.
    Offered(Manifest),
    Fetching(Manifest),
    /// In place; the app restarts when nothing holds it.
    Ready(Manifest),
    Failed(Manifest, String),
}

/// Asked before restarting: whether the window may close now. A page
/// holding unsaved work says no, and asks its own way.
pub type Guard = Rc<dyn Fn(&mut Window, &mut App) -> bool>;

/// An app's updates: what the node offers and the one action on it.
pub struct Updates {
    install: Option<Install>,
    own: &'static str,
    /// What moved since the build Update replaced, until it is said.
    moved: Option<Vec<ahjo_core::versions::Version>>,
    pub state: State,
    checking: bool,
    guard: Option<Guard>,
    /// What this app last told its node, and when.
    reported: Option<(std::time::Instant, String)>,
    /// Whether it asks the node every [`ASK_EVERY`] yet.
    asking: bool,
}

/// What the app's chrome shows of an update.
pub struct Badge {
    pub words: &'static str,
    pub tip: String,
    pub tone: Tone,
    /// A click acts: update, restart or try again.
    pub acts: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Action,
    Busy,
    Failed,
}

impl Updates {
    /// This app's updates: `own` is its build (`AHJO_VERSION`) and
    /// `versions` the ones it reaches, which the app keeps; Updates reads
    /// them only to say what moved since the build it replaced.
    pub fn new(own: &'static str, versions: &[ahjo_core::versions::Version]) -> Self {
        let install = Install::here();
        let was = install.as_ref().and_then(|install| {
            tidy(&install.dir);
            was(install)
        });
        let mut me = Self::with(install, own);
        me.moved = was.and_then(|was| {
            ahjo_core::versions::since(versions, &was, own)
                .map(|m| m.into_iter().cloned().collect())
        });
        me
    }

    pub fn with(install: Option<Install>, own: &'static str) -> Self {
        Self {
            install,
            own,
            moved: None,
            state: State::Current,
            checking: false,
            guard: None,
            reported: None,
            asking: false,
        }
    }

    /// This app's build, `0.0.1+8cdb58b`.
    pub fn own(&self) -> &'static str {
        self.own
    }

    /// What moved since the build Update restarted this app from, once:
    /// only when both are versions, so a first start or a build that is
    /// none says nothing.
    pub fn moved(&mut self) -> Option<Vec<ahjo_core::versions::Version>> {
        self.moved.take().filter(|m| !m.is_empty())
    }

    pub fn installed(&self) -> bool {
        self.install.is_some()
    }

    pub fn set_guard(&mut self, guard: Guard) {
        self.guard = Some(guard);
    }

    /// Asks the node what it hands out, off the UI thread, and tells it
    /// what this install holds. Cheap: the app asks when it starts, when
    /// its window comes forward, when its node comes back and every
    /// [`ASK_EVERY`] while it is open.
    pub fn check(&mut self, cx: &mut Context<Self>) {
        let Some(install) = self.install.clone() else {
            return;
        };
        if !self.asking {
            self.asking = true;
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(ASK_EVERY).await;
                    if this.update(cx, |me, cx| me.check(cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        if self.checking || matches!(self.state, State::Fetching(_) | State::Ready(_)) {
            return;
        }
        self.checking = true;
        let asked = cx
            .background_executor()
            .spawn(async move { offered(&install) });
        cx.spawn(async move |this, cx| {
            let answer = asked.await;
            let _ = this.update(cx, |me, cx| {
                me.checking = false;
                if matches!(me.state, State::Fetching(_) | State::Ready(_)) {
                    return;
                }
                let heard = answer.is_ok();
                me.state = match answer {
                    Ok(m) if m.version != me.own => State::Offered(m),
                    // Unreachable or nothing kept: nothing to offer, and
                    // the app's own link says when the node is away.
                    _ => State::Current,
                };
                if heard {
                    me.tell(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The one action: fetch and swap in what is offered, then restart;
    /// once in place, restart; after a failure, try again.
    pub fn act(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(install) = self.install.clone() else {
            return;
        };
        let manifest = match &self.state {
            State::Offered(m) | State::Failed(m, _) => m.clone(),
            State::Ready(_) => {
                self.restart(window, cx);
                return;
            }
            State::Current | State::Fetching(_) => return,
        };
        self.state = State::Fetching(manifest.clone());
        cx.notify();
        let fetched = {
            let manifest = manifest.clone();
            cx.background_executor()
                .spawn(async move { fetch(&install, &manifest) })
        };
        cx.spawn_in(window, async move |this, cx| {
            let done = fetched.await;
            let _ = this.update_in(cx, |me, window, cx| {
                match done {
                    Ok(()) => {
                        me.state = State::Ready(manifest);
                        me.restart(window, cx);
                    }
                    Err(why) => {
                        if let Some(install) = &me.install {
                            note_failure(install, me.own, &manifest.version, &why, now());
                        }
                        me.state = State::Failed(manifest, why);
                        me.tell(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Tells the node what this install holds and how its last update
    /// went, off the UI thread: when that changed, else at most hourly. A
    /// report the node did not take goes again at the next check.
    fn tell(&mut self, cx: &mut Context<Self>) {
        let Some(install) = self.install.clone() else {
            return;
        };
        let said = format!("{:?}", report_of(&install, self.own).last);
        if self
            .reported
            .as_ref()
            .is_some_and(|(at, before)| *before == said && at.elapsed() < REPORT_AGAIN)
        {
            return;
        }
        self.reported = Some((std::time::Instant::now(), said));
        // One at a time, each made as it goes, so the node keeps the
        // latest this app has seen.
        static SENDING: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let own = self.own;
        let sent = cx.background_executor().spawn(async move {
            let _one = SENDING
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let told = report_of(&install, own);
            report(&install, &told).map_err(|why| (install.from, why))
        });
        cx.spawn(async move |this, cx| {
            if let Err((node, why)) = sent.await {
                log::warn!("telling {node} what is installed here: {why}");
                let _ = this.update(cx, |me, _| me.reported = None);
            }
        })
        .detach();
    }

    /// Starts the app anew in the version that is in place, unless its guard
    /// holds it: an app whose guard did calls this once it is ready.
    pub fn restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(install) = self.install.clone() else {
            return;
        };
        if let Some(guard) = self.guard.clone()
            && !guard(window, cx)
        {
            return;
        }
        match relaunch(&install, self.own) {
            Ok(()) => cx.quit(),
            Err(why) => {
                // The files are in place, so the install is updated: only
                // this app did not restart, which it says itself.
                if let State::Ready(m) = &self.state {
                    self.state = State::Failed(m.clone(), why);
                }
                cx.notify();
            }
        }
    }

    /// What the chrome shows, if anything.
    pub fn badge(&self) -> Option<Badge> {
        let install = self.install.as_ref()?;
        let node = install.node_name();
        let mb = |m: &Manifest| (m.bytes() as f64 / 1_048_576.).round();
        let named = |m: &Manifest| ahjo_core::versions::build_name(m.number, &m.version);
        Some(match &self.state {
            State::Current => return None,
            State::Offered(m) => Badge {
                words: "Update",
                tip: format!(
                    "{node} runs {}; this app is {}. Update fetches it ({} MB) and restarts.",
                    named(m),
                    self.own,
                    mb(m)
                ),
                tone: Tone::Action,
                acts: true,
            },
            State::Fetching(m) => Badge {
                words: "Updating…",
                tip: format!("Fetching {} from {node} ({} MB)", named(m), mb(m)),
                tone: Tone::Busy,
                acts: false,
            },
            State::Ready(m) => Badge {
                words: "Restart",
                tip: format!("{} is in place; restart to use it.", named(m)),
                tone: Tone::Action,
                acts: true,
            },
            State::Failed(m, why) => Badge {
                words: "Update failed",
                tip: format!("{} from {node}: {why}. Click to try again.", named(m)),
                tone: Tone::Failed,
                acts: true,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch folder, removed when the test ends.
    fn dir() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn manifest(names: &[&str]) -> Manifest {
        Manifest {
            version: "next".into(),
            number: None,
            files: names
                .iter()
                .map(|n| File {
                    name: (*n).into(),
                    size: 0,
                    sha256: String::new(),
                })
                .collect(),
        }
    }

    /// Once Update put the node's files in place, the install says it is
    /// that build, whichever of its apps asks.
    #[test]
    fn an_update_notes_the_build_it_put_in_place() {
        let d = dir();
        std::fs::write(d.path().join(KNOWN[0]), b"old").unwrap();
        let node = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let install = Install {
            dir: d.path().to_owned(),
            from: format!("http://{}", node.local_addr().unwrap()),
            exe: d.path().join(KNOWN[0]),
            args: vec![],
        };
        let new = b"new".to_vec();
        let mut offered = manifest(&[KNOWN[0]]);
        offered.files[0].size = new.len() as u64;
        offered.files[0].sha256 = hex(&Sha256::digest(&new));
        std::thread::spawn(move || {
            let (mut s, _) = node.accept().unwrap();
            // All of the request: closed with some unread, the connection is
            // reset and the answer lost.
            let mut got = Vec::new();
            let mut buf = [0; 4096];
            while !got.ends_with(b"\r\n\r\n") {
                let n = s.read(&mut buf).unwrap();
                assert!(n > 0, "the request ended early");
                got.extend_from_slice(&buf[..n]);
            }
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", new.len());
            s.write_all(head.as_bytes()).unwrap();
            s.write_all(&new).unwrap();
        });
        fetch(&install, &offered).unwrap();
        assert_eq!(std::fs::read(d.path().join(KNOWN[0])).unwrap(), b"new");
        let said = report_of(&install, "0.0.1+old");
        assert_eq!(said.products[0].version.as_deref(), Some("next"));
    }

    /// The install tells its node, as one POST, each of Ahjo's files it
    /// holds at the app's build and the update that failed.
    #[test]
    fn an_install_reports_what_it_holds_to_its_node() {
        let d = dir();
        for name in [KNOWN[0], KNOWN[1], "notes.txt"] {
            std::fs::write(d.path().join(name), b"x").unwrap();
        }
        let node = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let install = Install {
            dir: d.path().to_owned(),
            from: format!("http://{}", node.local_addr().unwrap()),
            exe: d.path().join(KNOWN[0]),
            args: vec![],
        };
        let heard = std::thread::spawn(move || {
            let (mut s, _) = node.accept().unwrap();
            let mut got = Vec::new();
            let mut buf = [0; 4096];
            // Until the body the head announces has come.
            loop {
                let n = s.read(&mut buf).unwrap();
                got.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&got).into_owned();
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
                    let length: usize = (head.lines())
                        .find_map(|l| l.strip_prefix("Content-Length: "))
                        .unwrap()
                        .parse()
                        .unwrap();
                    if body.len() >= length {
                        s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}")
                            .unwrap();
                        return (head.to_owned(), body.to_owned());
                    }
                }
            }
        });
        note_failure(&install, "0.0.1+old", "0.0.1+new", "disk full", 7);
        let told = report_of(&install, "0.0.1+old");
        report(&install, &told).unwrap();
        let (head, body) = heard.join().unwrap();
        assert!(head.starts_with("POST /apps/report HTTP/1.1"), "{head}");
        let said: Report = serde_json::from_str(&body).unwrap();
        assert_eq!(said.environment, PLATFORM);
        assert!(said.machine().is_some(), "{said:?}");
        let products: Vec<(&str, Option<&str>)> = (said.products.iter())
            .map(|p| (p.product.as_str(), p.version.as_deref()))
            .collect();
        assert_eq!(
            products,
            [(KNOWN[0], Some("0.0.1+old")), (KNOWN[1], Some("0.0.1+old"))]
        );
        let last = said.last.unwrap();
        assert_eq!((last.at, last.outcome.as_str()), (7, "failed"));
        assert_eq!(last.version.as_deref(), Some("0.0.1+new"));
        assert_eq!(last.error.unwrap().message, "disk full");

        // The failure holds across a restart of the same build, and goes
        // once the files are another: that update went through. An app
        // still running the old build then says the files' build.
        assert_eq!(
            report_of(&install, "0.0.1+old").last.unwrap().outcome,
            "failed"
        );
        std::fs::write(d.path().join(VERSION), "0.0.1+new\n").unwrap();
        let later = report_of(&install, "0.0.1+old");
        assert_eq!(later.last.unwrap().outcome, "updated");
        assert!(
            (later.products.iter()).all(|p| p.version.as_deref() == Some("0.0.1+new")),
            "{:?}",
            later.products
        );
    }

    #[test]
    fn an_install_names_its_node() {
        let scratch = dir();
        let d = scratch.path();
        assert_eq!(Install::at(d), None);
        std::fs::write(d.join(INSTALL), "\u{feff}{}").unwrap();
        assert_eq!(Install::at(d), None, "a byte-order mark does not read");
        std::fs::write(
            d.join(INSTALL),
            r#"{ "from": "http://rig.tail1.ts.net:7300/" }"#,
        )
        .unwrap();
        let install = Install::at(d).unwrap();
        assert_eq!(install.from, "http://rig.tail1.ts.net:7300");
        assert_eq!(install.node_name(), "rig");
        let local = Install {
            from: "http://127.0.0.1:7310".into(),
            ..install
        };
        assert_eq!(local.node_name(), "127.0.0.1");
    }

    #[test]
    fn a_swap_puts_every_file_in_place_and_the_old_aside() {
        let scratch = dir();
        let d = scratch.path();
        let staging = d.join(".update-1");
        std::fs::create_dir_all(&staging).unwrap();
        for (name, old, new) in [("a.exe", "old a", "new a"), ("b.exe", "old b", "new b")] {
            std::fs::write(d.join(name), old).unwrap();
            std::fs::write(staging.join(name), new).unwrap();
        }
        std::fs::write(staging.join("c.exe"), "new c").unwrap();
        swap(d, &staging, &manifest(&["a.exe", "b.exe", "c.exe"])).unwrap();
        for name in ["a", "b", "c"] {
            assert_eq!(
                std::fs::read_to_string(d.join(format!("{name}.exe"))).unwrap(),
                format!("new {name}")
            );
        }
        let aside = |d: &Path| {
            std::fs::read_dir(d)
                .unwrap()
                .filter(|e| {
                    e.as_ref()
                        .unwrap()
                        .file_name()
                        .to_string_lossy()
                        .ends_with(".old")
                })
                .count()
        };
        assert_eq!(aside(d), 2);
        tidy(d);
        assert_eq!(aside(d), 0);
    }

    #[test]
    fn a_swap_that_fails_half_way_leaves_the_apps_as_they_were() {
        let scratch = dir();
        let d = scratch.path();
        let staging = d.join(".update-1");
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(d.join("a.exe"), "old a").unwrap();
        std::fs::write(staging.join("a.exe"), "new a").unwrap();
        std::fs::write(d.join("b.exe"), "old b").unwrap();
        // b.exe never arrived in staging.
        let failed = swap(d, &staging, &manifest(&["a.exe", "b.exe"]));
        assert!(failed.is_err());
        assert_eq!(std::fs::read_to_string(d.join("a.exe")).unwrap(), "old a");
        assert_eq!(std::fs::read_to_string(d.join("b.exe")).unwrap(), "old b");
    }

    #[test]
    fn only_ahjos_own_files_are_taken() {
        assert_eq!(known(&manifest(KNOWN)), Ok(()));
        for odd in [
            "version.dll",
            "../ahjo.exe",
            ".install.json",
            "install.json",
            "ahjo",
        ] {
            if KNOWN.contains(&odd) {
                continue;
            }
            let mut names = KNOWN.to_vec();
            names.push(odd);
            assert!(known(&manifest(&names)).is_err(), "{odd}");
        }
        let twice = [KNOWN[0], KNOWN[0]];
        assert!(known(&manifest(&twice)).is_err());
    }

    #[test]
    fn nothing_is_offered_outside_an_install() {
        let u = Updates::with(None, "1");
        assert!(u.badge().is_none());
        let mut u = Updates::with(Install::at(dir().path()), "1");
        assert!(!u.installed());
        u.state = State::Offered(manifest(&[]));
        assert!(u.badge().is_none());
    }

    /// The build an app was is left for the one Update starts, and read
    /// once: a later start of the same build says nothing.
    #[test]
    fn the_build_replaced_is_read_once() {
        let d = dir();
        let install = Install {
            dir: d.path().to_owned(),
            from: "http://n:1".into(),
            exe: d.path().join("ahjo-desk.exe"),
            args: vec![],
        };
        std::fs::write(was_file(&install).unwrap(), "0.0.1+aaaaaaa").unwrap();
        assert_eq!(was(&install).as_deref(), Some("0.0.1+aaaaaaa"));
        assert_eq!(was(&install), None);
    }
}
