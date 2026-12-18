//! Units: the one reader of systemd on the host. It lists every service,
//! timer and path unit of a manager (the system's, the node's user's, or
//! another user's through `sudo -n -u`) with what systemd says of each,
//! starts and stops one, and reads its journal (`journal`). Processes,
//! services, timers and the meter's endings read systemd through it.
//!
//! Another user's manager often does not answer this node's user (its bus
//! is that user's own); [`outside`] then says from the cgroup tree only
//! whether something runs in a unit, and what memory it holds.

pub mod journal;

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

/// The most a systemctl call may take.
pub const SYSTEMCTL: Duration = Duration::from_secs(15);

/// Which units [`list`] reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Listing {
    /// Every service, timer and path unit.
    All,
    /// The timers, and the services they start.
    Timers,
}

impl Listing {
    /// The kinds of unit listed.
    fn kinds(self) -> &'static str {
        match self {
            Listing::All => "--type=service,timer,path",
            Listing::Timers => "--type=timer",
        }
    }
}

/// What `systemctl show` is asked for every unit listed.
const PROPS: &str = "--property=Id,Description,LoadState,ActiveState,SubState,Result,\
                     MemoryCurrent,FragmentPath,UnitFileState,Transient,Triggers,ControlGroup,\
                     NRestarts,ActiveEnterTimestampMonotonic,InactiveEnterTimestampMonotonic,\
                     TimersCalendar,TimersMonotonic,Paths";

/// Whose systemd a call goes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Manager {
    /// The system's: the program as it is.
    System,
    /// The manager of the user this node runs as.
    Own,
    /// A named user's manager, through `sudo -n -u` when it is not this
    /// node's user.
    User(String),
}

/// `program` (`systemctl`, `journalctl` or another that takes `--user`)
/// with `args`, for `manager`.
pub fn call(manager: &Manager, program: &str, args: &[&str]) -> Result<Command, String> {
    let mut c = match manager {
        Manager::System => {
            let mut c = Command::new(program);
            c.args(args);
            c
        }
        Manager::Own | Manager::User(_) => {
            let uid = match manager {
                Manager::User(user) => uid_of(user).ok_or_else(|| format!("no user {user}"))?,
                _ => own_uid(),
            };
            let env = [
                format!("XDG_RUNTIME_DIR=/run/user/{uid}"),
                format!("DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/{uid}/bus"),
            ];
            let mut c = match manager {
                Manager::User(user) if uid != own_uid() => {
                    let mut c = Command::new("sudo");
                    c.args(["-n", "-u", user, "env"]);
                    c
                }
                _ => Command::new("env"),
            };
            c.args(env).args([program, "--user"]).args(args);
            c
        }
    };
    // A call that outlives its deadline is killed with the wait for it,
    // so hung calls never pile up behind the node.
    c.kill_on_drop(true).stdin(Stdio::null());
    Ok(c)
}

/// What `c` (running `program`) printed within `within`: its standard
/// output and its standard error. A failure is the program's own words,
/// or how it ended.
pub async fn read(
    mut c: Command,
    program: &str,
    within: Duration,
) -> Result<(String, String), String> {
    let out = tokio::time::timeout(within, c.output())
        .await
        .map_err(|_| format!("{program} gave no answer in {} s", within.as_secs()))?
        .map_err(|e| format!("{program}: {e}"))?;
    let words = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !out.status.success() {
        return Err(if words.is_empty() {
            format!("{program} {}", out.status)
        } else {
            words.chars().take(500).collect()
        });
    }
    Ok((String::from_utf8_lossy(&out.stdout).into_owned(), words))
}

async fn run(manager: &Manager, program: &str, args: &[&str]) -> Result<String, String> {
    let c = call(manager, program, args)?;
    Ok(read(c, program, SYSTEMCTL).await?.0)
}

/// One unit as `systemctl show` gives it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Unit {
    pub id: String,
    pub description: String,
    /// `loaded`, `not-found`, `masked`.
    pub load: String,
    /// `active`, `inactive`, `failed`, `activating`, `deactivating`,
    /// `reloading`.
    pub active: String,
    pub sub: String,
    /// How its last run ended: `success`, `exit-code`.
    pub result: String,
    /// Bytes, where systemd counts them.
    pub memory: Option<u64>,
    /// Where its unit file is, as systemd found it (a link where it is
    /// one).
    pub fragment: String,
    /// `enabled`, `linked`, `static`, `transient`, `generated`.
    pub file_state: String,
    pub transient: bool,
    /// The units it starts: a timer's or path unit's service.
    pub triggers: Vec<String>,
    pub control_group: String,
    pub restarts: u32,
    /// When it entered its state, Unix ms.
    pub since: Option<u64>,
    /// When a timer starts its service, or what a path unit watches, in
    /// unit-file words: `OnCalendar=*-*-* 05:30:00`, `PathChanged=/x`.
    pub when: Vec<String>,
}

impl Unit {
    pub fn is_template(&self) -> bool {
        self.id.contains("@.")
    }

    /// A kind of unit that runs work, and one systemd has a file for:
    /// loaded, or a file systemd could not take ([`Unit::is_broken`]).
    pub fn is_set_up(&self) -> bool {
        (self.load == "loaded" || self.is_broken())
            && !self.is_template()
            && [".service", ".timer", ".path"]
                .iter()
                .any(|k| self.id.ends_with(k))
    }
}

impl Unit {
    /// Its file is there but systemd could not take it (`bad-setting`,
    /// `error`): set up, and failing.
    pub fn is_broken(&self) -> bool {
        matches!(self.load.as_str(), "bad-setting" | "error")
    }
}

/// `systemctl show`'s answer as its blocks, one a unit, each its lines'
/// names and values in order (a name given more than once, as
/// `ExecStart` is, more than once).
pub fn blocks(show: &str) -> Vec<Vec<(String, String)>> {
    let mut out = Vec::new();
    let mut block = Vec::new();
    for line in show.lines().chain([""]) {
        match line.split_once('=') {
            Some((name, value)) => block.push((name.to_owned(), value.to_owned())),
            None if !block.is_empty() => out.push(std::mem::take(&mut block)),
            None => {}
        }
    }
    out
}

/// A unit's block at `now` (Unix ms) and `clock` (the monotonic clock,
/// µs, which systemd's `…Monotonic` times count in).
pub fn unit(block: &[(String, String)], now: u64, clock: u64) -> Unit {
    let field = |name: &str| {
        block
            .iter()
            .find(|(n, _)| n == name)
            .map_or("", |(_, v)| v.as_str())
    };
    let mut when = Vec::new();
    for (name, value) in block {
        match name.as_str() {
            "TimersCalendar" | "TimersMonotonic" => {
                // `{ OnCalendar=*-*-* 05:30:00 ; next_elapse=… }`
                let inner = value.trim_start_matches('{').trim_end_matches('}').trim();
                let trigger = inner.split(" ; ").next().unwrap_or_default().trim();
                if let Some((kind, spec)) = trigger.split_once('=') {
                    let kind = kind
                        .strip_suffix("USec")
                        .map_or(kind.to_owned(), |k| format!("{k}Sec"));
                    when.push(format!("{kind}={spec}"));
                }
            }
            // `/srv/inbox (PathChanged)`, one line each, written here as
            // the unit file does: `PathChanged=/srv/inbox`.
            "Paths" => {
                if let Some((path, kind)) =
                    value.strip_suffix(')').and_then(|v| v.rsplit_once(" ("))
                {
                    when.push(format!("{kind}={path}"));
                }
            }
            _ => {}
        }
    }
    let active = field("ActiveState").to_owned();
    let entered = if matches!(active.as_str(), "active" | "activating" | "reloading") {
        "ActiveEnterTimestampMonotonic"
    } else {
        "InactiveEnterTimestampMonotonic"
    };
    let since = field(entered)
        .parse::<u64>()
        .ok()
        .filter(|us| *us > 0 && *us <= clock)
        .map(|us| now.saturating_sub((clock - us) / 1000));
    Unit {
        id: field("Id").to_owned(),
        description: field("Description").to_owned(),
        load: field("LoadState").to_owned(),
        active,
        sub: field("SubState").to_owned(),
        result: field("Result").to_owned(),
        // systemd says the largest number for none.
        memory: field("MemoryCurrent")
            .parse::<u64>()
            .ok()
            .filter(|m| *m < u64::MAX),
        fragment: field("FragmentPath").to_owned(),
        file_state: field("UnitFileState").to_owned(),
        transient: field("Transient") == "yes",
        triggers: field("Triggers")
            .split_whitespace()
            .map(str::to_owned)
            .collect(),
        control_group: field("ControlGroup").to_owned(),
        restarts: field("NRestarts").parse().unwrap_or(0),
        since,
        when,
    }
}

/// The names in a `systemctl list-unit-files -o json` or `list-units -o
/// json` answer.
fn names(json: &str, key: &str) -> Result<Vec<String>, String> {
    let rows: Vec<serde_json::Value> =
        serde_json::from_str(json.trim()).map_err(|e| format!("systemctl gave no list: {e}"))?;
    Ok(rows
        .iter()
        .filter_map(|row| row[key].as_str().map(str::to_owned))
        .collect())
}

/// Every unit of `listing`'s kinds `manager` has a file for or holds
/// loaded (transient ones too), templates left out, as systemd says each
/// is now. For [`Listing::Timers`], also the services they start, so
/// each says what its work is doing.
pub async fn list(manager: &Manager, listing: Listing) -> Result<Vec<Unit>, String> {
    let kinds = listing.kinds();
    let files = ["list-unit-files", "-o", "json", "--no-pager", kinds];
    let loaded = ["list-units", "--all", "-o", "json", "--no-pager", kinds];
    let (files, loaded) = tokio::join!(
        run(manager, "systemctl", &files),
        run(manager, "systemctl", &loaded)
    );
    let mut all = names(&files?, "unit_file")?;
    all.extend(names(&loaded?, "unit")?);
    all.retain(|name| !name.contains("@."));
    all.sort();
    all.dedup();
    let mut units = show(manager, &all).await?;
    if listing == Listing::Timers {
        let mut started: Vec<String> = units
            .iter()
            .flat_map(|u| &u.triggers)
            .filter(|t| t.ends_with(".service") && !all.contains(t))
            .cloned()
            .collect();
        started.sort();
        started.dedup();
        units.extend(show(manager, &started).await?);
    }
    Ok(units)
}

/// The named units as systemd says each is now, in its order.
pub async fn show(manager: &Manager, units: &[String]) -> Result<Vec<Unit>, String> {
    if units.is_empty() {
        return Ok(Vec::new());
    }
    let mut args = vec!["show", "--no-pager", PROPS];
    args.extend(units.iter().map(String::as_str));
    let out = run(manager, "systemctl", &args).await?;
    let (now, clock) = (now_ms(), monotonic_us());
    let mut seen = std::collections::BTreeSet::new();
    // An alias (`sshd.service`) shows as the unit it names, once.
    Ok(blocks(&out)
        .iter()
        .map(|b| unit(b, now, clock))
        .filter(|u| !u.id.is_empty() && seen.insert(u.id.clone()))
        .collect())
}

/// Why a unit did not do as told.
#[derive(Debug, PartialEq)]
pub enum Refusal {
    /// systemd said no, in its own words.
    Failed(String),
    /// No answer within the deadline. systemctl is gone, but the job it
    /// handed systemd may still finish: only a later read can tell.
    Unconfirmed(String),
}

/// Starts, stops or restarts one unit within `within`. The failure is
/// systemctl's own words.
pub async fn act(
    manager: &Manager,
    unit: &str,
    verb: &str,
    within: Duration,
) -> Result<(), Refusal> {
    let mut c = call(manager, "systemctl", &[verb, unit]).map_err(Refusal::Failed)?;
    let out = tokio::time::timeout(within, c.output())
        .await
        .map_err(|_| {
            Refusal::Unconfirmed(format!(
                "systemctl {verb} gave no answer in {} s; systemd may still finish it",
                within.as_secs()
            ))
        })?
        .map_err(|e| Refusal::Failed(e.to_string()))?;
    if out.status.success() {
        return Ok(());
    }
    let words = String::from_utf8_lossy(&out.stderr).trim().to_string();
    Err(Refusal::Failed(if words.is_empty() {
        format!("systemctl {verb} failed")
    } else {
        words.chars().take(500).collect()
    }))
}

/// What another user's unit is doing, seen from the cgroup tree under
/// `root` (`/sys/fs/cgroup`): running while a process is in it, with the
/// memory it holds; `None` when nothing runs in it, which may be stopped
/// or failed: only its manager could say.
pub fn outside(root: &Path, uid: u32, unit: &str) -> Option<(bool, Option<u64>)> {
    let manager = root.join(format!("user.slice/user-{uid}.slice/user@{uid}.service"));
    let dir = ["app.slice", "session.slice", "background.slice", ""]
        .iter()
        .map(|slice| manager.join(slice).join(unit))
        .find(|dir| dir.is_dir())?;
    let events = std::fs::read_to_string(dir.join("cgroup.events")).ok()?;
    let populated = events.lines().any(|l| l == "populated 1");
    let memory = std::fs::read_to_string(dir.join("memory.current"))
        .ok()
        .and_then(|m| m.trim().parse().ok());
    populated.then_some((true, memory))
}

/// Whether a tmux server runs anywhere in the cgroup `group` (a unit's
/// `ControlGroup`) under `root`: the unit holds terminal sessions, and
/// stopping it would end them.
pub fn holds_tmux(root: &Path, group: &str) -> bool {
    runs_in(root, group, |pid| {
        std::fs::read_to_string(format!("/proc/{pid}/comm"))
            .is_ok_and(|comm| comm.starts_with("tmux"))
    })
}

/// Whether the process `pid` runs anywhere in the cgroup `group` under
/// `root`: for this node's own, the unit runs the node.
pub fn holds_pid(root: &Path, group: &str, pid: u32) -> bool {
    let pid = pid.to_string();
    runs_in(root, group, |p| p == pid)
}

/// Whether a process `wanted` picks is listed in `group`'s `cgroup.procs`
/// or a group below it, under `root`.
fn runs_in(root: &Path, group: &str, wanted: impl Fn(&str) -> bool) -> bool {
    if group.is_empty() {
        return false;
    }
    let mut dirs = vec![root.join(group.trim_start_matches('/'))];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                dirs.push(entry.path());
            }
        }
        let procs = std::fs::read_to_string(dir.join("cgroup.procs")).unwrap_or_default();
        if procs.lines().any(|pid| wanted(pid.trim())) {
            return true;
        }
    }
    false
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// The monotonic clock systemd's `…Monotonic` times count, in µs.
#[cfg(unix)]
pub fn monotonic_us() -> u64 {
    let mut t: libc::timespec = unsafe { std::mem::zeroed() };
    // SAFETY: `t` is valid for writing.
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) } != 0 {
        return 0;
    }
    t.tv_sec as u64 * 1_000_000 + t.tv_nsec as u64 / 1000
}

#[cfg(not(unix))]
pub fn monotonic_us() -> u64 {
    0
}

#[cfg(unix)]
pub fn own_uid() -> u32 {
    // SAFETY: getuid cannot fail and touches no memory.
    unsafe { libc::getuid() }
}

/// The name of the user this node runs as.
#[cfg(unix)]
pub fn own_user() -> Option<String> {
    let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut buf = vec![0 as libc::c_char; 4096];
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: every pointer is to memory owned here, sized as given.
    let rc =
        unsafe { libc::getpwuid_r(own_uid(), &mut pwd, buf.as_mut_ptr(), buf.len(), &mut found) };
    if rc != 0 || found.is_null() {
        return None;
    }
    // SAFETY: getpwuid_r filled `pw_name` with a C string inside `buf`.
    let name = unsafe { std::ffi::CStr::from_ptr(pwd.pw_name) };
    name.to_str().ok().map(str::to_owned)
}

#[cfg(unix)]
pub fn uid_of(user: &str) -> Option<u32> {
    let name = std::ffi::CString::new(user).ok()?;
    let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut buf = vec![0 as libc::c_char; 4096];
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: every pointer is to memory owned here, sized as given.
    let rc = unsafe {
        libc::getpwnam_r(
            name.as_ptr(),
            &mut pwd,
            buf.as_mut_ptr(),
            buf.len(),
            &mut found,
        )
    };
    (rc == 0 && !found.is_null()).then_some(pwd.pw_uid)
}

#[cfg(not(unix))]
pub fn own_uid() -> u32 {
    0
}

#[cfg(not(unix))]
pub fn own_user() -> Option<String> {
    None
}

#[cfg(not(unix))]
pub fn uid_of(_: &str) -> Option<u32> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(show: &str) -> Unit {
        unit(&blocks(show)[0], 1_000_000, 100_000_000)
    }

    #[test]
    fn reads_a_unit_as_systemd_shows_it() {
        // Systemd's own order, not the order asked for.
        let u = one(
            "Result=exit-code\nNRestarts=3\nControlGroup=/a.slice/b.service\n\
             MemoryCurrent=26923008\nId=b.service\nTriggers=\nDescription=B: it serves\n\
             LoadState=loaded\nActiveState=active\nSubState=running\n\
             FragmentPath=/home/u/.config/systemd/user/b.service\nUnitFileState=enabled\n\
             Transient=no\nActiveEnterTimestampMonotonic=40000000\n",
        );
        assert_eq!(
            (u.id.as_str(), u.description.as_str(), u.active.as_str()),
            ("b.service", "B: it serves", "active")
        );
        assert_eq!((u.memory, u.restarts), (Some(26_923_008), 3));
        // The clock at 100 s, active since 40 s: a minute ago.
        assert_eq!(u.since, Some(940_000));
        assert!(u.is_set_up() && !u.transient);
        let off = one("Id=c.service\nMemoryCurrent=[not set]\nLoadState=not-found\n");
        assert_eq!(off.memory, None);
        assert!(!off.is_set_up(), "a unit with no file is not set up");
        let max = one("Id=d.service\nLoadState=loaded\nMemoryCurrent=18446744073709551615\n");
        assert_eq!(max.memory, None, "systemd's largest number is none");
    }

    #[test]
    fn a_timer_says_when_and_what_it_starts_and_a_path_what_it_watches() {
        let units = blocks(
            "Id=a.timer\nTriggers=a.service\nLoadState=loaded\n\
             TimersCalendar={ OnCalendar=*-*-* 05:30:00 ; next_elapse=Sat 2026-12-05 07:30:00 EET }\n\
             TimersMonotonic={ OnUnitActiveUSec=30min ; next_elapse=0 }\n\n\
             Id=b.path\nTriggers=b.service\nLoadState=loaded\nPaths=/srv/inbox (PathChanged)\n\
             Paths=/srv/a b (PathModified)\n",
        );
        let a = unit(&units[0], 0, 0);
        assert_eq!(a.triggers, ["a.service"]);
        assert_eq!(
            a.when,
            ["OnCalendar=*-*-* 05:30:00", "OnUnitActiveSec=30min"]
        );
        let b = unit(&units[1], 0, 0);
        assert_eq!(b.when, ["PathChanged=/srv/inbox", "PathModified=/srv/a b"]);
        assert!(!one("Id=t@.service\nLoadState=loaded\n").is_set_up());
    }

    #[test]
    fn another_users_unit_runs_while_its_cgroup_holds_a_process() {
        let root = std::env::temp_dir().join(format!("ahjo-units-{}", std::process::id()));
        let dir = root.join("user.slice/user-7.slice/user@7.service/app.slice/g.service");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("cgroup.events"), "populated 1\nfrozen 0\n").unwrap();
        std::fs::write(dir.join("memory.current"), "4096\n").unwrap();
        assert_eq!(outside(&root, 7, "g.service"), Some((true, Some(4096))));
        std::fs::write(dir.join("cgroup.events"), "populated 0\nfrozen 0\n").unwrap();
        assert_eq!(outside(&root, 7, "g.service"), None);
        assert_eq!(outside(&root, 7, "h.service"), None);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_tmux_server_in_a_units_group_or_below_holds_sessions() {
        let root = std::env::temp_dir().join(format!("ahjo-tmux-{}", std::process::id()));
        let group = "/u.slice/keeper.service";
        let inner = root.join("u.slice/keeper.service/inner");
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::write(root.join("u.slice/keeper.service/cgroup.procs"), "").unwrap();
        // This test's own process is no tmux server.
        let me = std::process::id().to_string();
        std::fs::write(inner.join("cgroup.procs"), &me).unwrap();
        assert!(!holds_tmux(&root, group));
        assert!(!holds_tmux(&root, ""));
        // But it is this process, in the unit's group.
        assert!(holds_pid(&root, group, std::process::id()));
        assert!(!holds_pid(
            &root,
            "/u.slice/other.service",
            std::process::id()
        ));
        // The kernel names a process by its file, as it does tmux's
        // server (`tmux: server` once it renames itself).
        let bin = root.join("tmux");
        // A script, not a copy of `sleep`: uutils' coreutils is one
        // program that answers to its name, and a copy named tmux exits
        // at once, leaving only a zombie of that name. It waits on its
        // open stdin, so no child of it outlives it.
        std::fs::write(&bin, "#!/bin/sh\nread _\n").unwrap();
        std::fs::set_permissions(&bin, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        let mut server = std::process::Command::new(&bin)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        std::fs::write(inner.join("cgroup.procs"), server.id().to_string()).unwrap();
        assert!(holds_tmux(&root, group));
        let _ = server.kill();
        let _ = server.wait();
        std::fs::remove_dir_all(root).unwrap();
    }
}
