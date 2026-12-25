//! Processes: everything set up to run on this machine, read from the
//! machine itself, each under the project that owns it. Read only when
//! asked, so it costs nothing while nobody looks.
//!
//! - The system's units and those of the node's own user, from systemd
//!   ([`super::units`]): the host's own (a unit file under `/etc`, the
//!   user's `~/.config/systemd/user` or `/run`, or one the boot record
//!   names) and transient timers and path units. A unit with no file
//!   is left out, and so is the distribution's, unless the boot record
//!   names it (`ssh.service`).
//! - Another user's units, as the boot record names them: their
//!   manager does not answer this node's user, so the cgroup tree says
//!   whether each runs ([`super::units::outside`]).
//! - The Windows tasks the setup records, as recorded.
//!
//! A timer or a path unit is one row with the service it starts; its
//! state is the work's while that runs, its last run's when that failed,
//! else waiting or watching.
//!
//! The owner of a unit is the project whose folder holds its unit file:
//! the file a user unit links to, or the source the boot record names.
//! A template's instance belongs to its template's project and is named
//! by its instance first (`korpi desk` for `desk@korpi`).
//!
//! Only the node's own user's units are started, stopped and restarted
//! here: the system's and another user's manager do not take this node's
//! user's word. One that holds terminal sessions (a tmux server runs in
//! it) is never stopped or restarted, since that would end them.

pub mod private;
pub mod setup;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ahjo_core::Error;
use ahjo_host_contract::{
    BAD_REQUEST, Component, DISTRIBUTION, LogLine, NOT_CONTROLLABLE, NOT_FOUND, Outcome, PRIVATE,
    Process, ProcessKind, ProcessManager, ProcessState, Service, ServiceLog, parse_process_id,
    process_id,
};
use tokio::sync::Mutex;

use super::units::{self, Manager, Refusal, Unit};
use setup::Entry;

/// The most one action may take: clients wait this long for an answer,
/// and a little more.
pub const ACTION: Duration = Duration::from_secs(40);

/// How many log lines a read gives when it does not say.
pub const LOG_LINES: usize = 40;

/// An action on a process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Start,
    Stop,
    Restart,
}

impl Change {
    fn verb(self) -> &'static str {
        match self {
            Change::Start => "start",
            Change::Stop => "stop",
            Change::Restart => "restart",
        }
    }
    fn done(self) -> &'static str {
        match self {
            Change::Start => "started",
            Change::Stop => "stopped",
            Change::Restart => "restarted",
        }
    }
}

/// Where the cgroup tree is mounted.
pub const CGROUPS: &str = "/sys/fs/cgroup";

/// The node's processes: where the host's setup is, and one action at a
/// time.
pub struct Processes {
    setup: Option<PathBuf>,
    events: Arc<ahjo_node_kit::events::Log>,
    acting: Mutex<()>,
    /// The list of private workspaces, whose units' logs are not read,
    /// and the home its `~/` names; none named, no unit is private.
    private: Option<PathBuf>,
    home: Option<PathBuf>,
    /// What the node's other areas provide, the sessions among it, whose
    /// private ones no log names; none, this node follows no session.
    provided: Option<ahjo_node_kit::Provided>,
    /// That the private list could not be read was said.
    said_unknown: std::sync::atomic::AtomicBool,
    /// Where the cgroup tree is mounted: which processes run in a unit.
    cgroups: PathBuf,
}

/// One read of the host's processes.
struct Read {
    rows: Vec<Process>,
    /// What could not be read, in words.
    errors: Vec<String>,
    /// The managers none of whose units could be read.
    unread: Vec<ProcessManager>,
    /// The ids of the rows that are a private workspace's
    /// ([`Processes::hide_private`]).
    private: BTreeSet<String>,
}

impl Processes {
    /// `setup` is the folder of the host's setup (`[host] setup`).
    pub fn new(setup: Option<PathBuf>, events: Arc<ahjo_node_kit::events::Log>) -> Processes {
        Processes {
            setup,
            events,
            acting: Mutex::new(()),
            private: None,
            home: std::env::var_os("HOME").map(PathBuf::from),
            provided: None,
            said_unknown: std::sync::atomic::AtomicBool::new(false),
            cgroups: PathBuf::from(CGROUPS),
        }
    }

    /// The same, reading which processes run in a unit from the cgroup
    /// tree at `root` rather than [`CGROUPS`].
    pub fn with_cgroups(mut self, root: PathBuf) -> Processes {
        self.cgroups = root;
        self
    }

    /// The same, reading the private workspaces from `list`, its `~/`
    /// under `home`; with no list, no unit is private.
    pub fn with_private(mut self, list: Option<PathBuf>, home: Option<PathBuf>) -> Processes {
        self.private = list;
        self.home = home;
        self
    }

    /// The same, reading which sessions are private from the area that
    /// provides them.
    pub fn with_provided(mut self, provided: ahjo_node_kit::Provided) -> Processes {
        self.provided = Some(provided);
        self
    }

    /// What is hidden in a public unit's log: the private workspaces, and
    /// the sessions in them now.
    pub(crate) async fn hidden_in_logs(&self) -> private::Private {
        let private = private::Private::read(self.private.as_deref(), self.home.as_deref());
        if private.is_empty() {
            return private;
        }
        let Some(provided) = &self.provided else {
            return private;
        };
        match provided.get::<dyn ahjo_term::Sessions>() {
            Ok(sessions) => {
                let names = sessions.private_names().await;
                private.with_sessions(names.map_err(|why| format!("{why:#}")))
            }
            // A node without the terminals area knows of no session, so only
            // paths and folders' names are hidden there: a session named
            // unlike its folder shows.
            Err(error) if error.code == "not_provided" => private,
            Err(error) => private.with_sessions(Err(error.message)),
        }
    }

    /// Every process, and what could not be read.
    pub async fn list(&self) -> (Vec<Process>, Vec<String>) {
        let read = self.read(&|_| true, units::Listing::All).await;
        (read.rows, read.errors)
    }

    /// The timers of the system's and the node's own user's systemd, as
    /// [`Processes::list`] gives them, each with whether it is a private
    /// workspace's (as the reader told it, failing closed), what could not
    /// be read, and the managers none of whose units could be: one state
    /// for a timer wherever it shows.
    pub async fn timers(&self) -> (Vec<(Process, bool)>, Vec<String>, Vec<ProcessManager>) {
        let wants = |m: &ProcessManager| matches!(m, ProcessManager::System | ProcessManager::User);
        let read = self.read(&wants, units::Listing::Timers).await;
        let rows = read
            .rows
            .into_iter()
            .filter(|p| p.kind == ProcessKind::Timer)
            .map(|p| {
                let is_private = read.private.contains(&p.id);
                (p, is_private)
            })
            .collect();
        (rows, read.errors, read.unread)
    }

    /// The processes of the managers `wants` takes, their units as
    /// `listing` reads them.
    async fn read(
        &self,
        wants: &(dyn Fn(&ProcessManager) -> bool + Sync),
        listing: units::Listing,
    ) -> Read {
        let mut errors = Vec::new();
        let mut unread = Vec::new();
        let boot = match &self.setup {
            Some(setup) => match setup::boot(setup, |u| units::uid_of(u).is_some()) {
                Ok(boot) => Some(boot),
                Err(e) => {
                    errors.push(format!("the boot record could not be read: {e}"));
                    None
                }
            },
            None => None,
        };
        let boot = boot.unwrap_or_default();
        let own = units::own_user().unwrap_or_default();
        let none = BTreeMap::new();
        let read = |m: Manager, p: ProcessManager| async move {
            // Only Linux has systemd: elsewhere no units are missing.
            if cfg!(target_os = "linux") && wants(&p) {
                Some(units::list(&m, listing).await)
            } else {
                None
            }
        };
        let (system, user) = tokio::join!(
            read(Manager::System, ProcessManager::System),
            read(Manager::Own, ProcessManager::User)
        );
        // The private roots, with their real paths: no project is looked
        // for under one, nor anywhere while they are not known.
        let roots = private::roots(self.private.as_deref(), self.home.as_deref())
            .ok()
            .map(private::with_real);
        let machine = Live {
            roots: roots.clone(),
            setup: self.setup.clone(),
            cgroups: self.cgroups.clone(),
            home_units: std::env::var_os("HOME")
                .map(|h| PathBuf::from(h).join(".config/systemd/user")),
        };
        let mut out = Vec::new();
        // The transient units, by process id: their description is their
        // command line.
        let mut transient = BTreeSet::new();
        for (manager, read, entries) in [
            (ProcessManager::System, system, &boot.system),
            (
                ProcessManager::User,
                user,
                boot.users.get(&own).unwrap_or(&none),
            ),
        ] {
            match read {
                Some(Ok(units)) => {
                    transient.extend(
                        units
                            .iter()
                            .filter(|u| u.transient)
                            .map(|u| process_id(&manager, &u.id)),
                    );
                    out.extend(rows(&manager, &units, entries, &machine))
                }
                Some(Err(e)) => {
                    errors.push(format!(
                        "the {} units could not be read: {e}",
                        match manager {
                            ProcessManager::System => "system's",
                            _ => "user's",
                        }
                    ));
                    unread.push(manager);
                }
                None => {}
            }
        }
        for (user, entries) in boot.users.iter().filter(|(u, _)| **u != own) {
            let manager = ProcessManager::OtherUser(user.clone());
            if wants(&manager) {
                out.extend(outside_rows(user, entries, &machine));
            }
        }
        if wants(&ProcessManager::Windows)
            && let Some(setup) = &self.setup
        {
            match setup::tasks(setup) {
                Ok(tasks) => out.extend(tasks.into_iter().map(|t| task_row(t, setup))),
                Err(e) => errors.push(format!(
                    "the Windows Task Scheduler jobs could not be read: {e}"
                )),
            }
        }
        // What a path unit watches, or a description says, in a private
        // workspace is not named.
        for p in &mut out {
            private::hide_paths(&mut p.triggers, roots.as_deref());
            p.description =
                private::hide_paths_in(&p.description, roots.as_deref(), self.home.as_deref());
        }
        let private = self
            .hide_private(&mut out, &transient, roots.as_deref())
            .await;
        Read {
            rows: out,
            errors,
            unread,
            private,
        }
    }

    /// Where the list of private workspaces is.
    pub fn private_list(&self) -> private::PrivateList {
        private::PrivateList {
            list: self.private.clone(),
            home: self.home.clone(),
        }
    }

    /// A private workspace's row, told by one [`Processes::private_units`]
    /// call per manager, says no path: none in its description or what it
    /// watches, and no project owns it. A transient one's description,
    /// its command line, is not said (the app titles it by its name).
    /// Another user's unit is told by its name; when it cannot be told,
    /// each is taken as private.
    async fn hide_private(
        &self,
        out: &mut [Process],
        transient: &BTreeSet<String>,
        roots: Option<&[PathBuf]>,
    ) -> BTreeSet<String> {
        let home = self.home.as_deref();
        let mut private: BTreeSet<String> = BTreeSet::new();
        for (manager, systemd) in [
            (ProcessManager::System, Manager::System),
            (ProcessManager::User, Manager::Own),
        ] {
            let rows: Vec<&Process> = out.iter().filter(|p| p.manager == manager).collect();
            if rows.is_empty() {
                continue;
            }
            let names: Vec<&str> = rows
                .iter()
                .flat_map(|p| std::iter::once(p.unit.as_str()).chain(p.starts.as_deref()))
                .collect();
            let found = match roots {
                Some(roots) => self.private_among(&systemd, &names, roots).await.ok(),
                None => None,
            };
            private.extend(
                rows.iter()
                    .filter(|p| {
                        found.as_ref().is_none_or(|found| {
                            found.contains(&p.unit)
                                || p.starts.as_ref().is_some_and(|s| found.contains(s))
                        })
                    })
                    .map(|p| p.id.clone()),
            );
        }
        private.extend(
            out.iter()
                .filter(|p| matches!(p.manager, ProcessManager::OtherUser(_)))
                .filter(|p| roots.is_none_or(|roots| private::holds(roots, home, &p.unit, "")))
                .map(|p| p.id.clone()),
        );
        for p in out.iter_mut().filter(|p| private.contains(&p.id)) {
            let made = transient.contains(&p.id)
                || p.starts
                    .as_ref()
                    .is_some_and(|s| transient.contains(&process_id(&p.manager, s)));
            p.description = match made {
                true => String::new(),
                false => private::hide_paths_in(&p.description, None, home),
            };
            p.owner = None;
            private::hide_paths(&mut p.triggers, None);
        }
        private
    }

    /// One process as it is now.
    pub async fn one(&self, id: &str) -> Result<Process, Error> {
        self.found(id, false).await
    }

    /// The process `id` names; with `started`, also the timer or path unit
    /// whose service `id` is (`system/landmass-boot-check.service`, which
    /// shows as its timer).
    async fn found(&self, id: &str, started: bool) -> Result<Process, Error> {
        let (manager, _) = parse_process_id(id).ok_or_else(|| {
            Error::new(
                BAD_REQUEST,
                format!(
                    "{id:?} is no process id: `process list` gives them, as manager/unit \
                     (user/gallery.service)"
                ),
            )
        })?;
        let Read {
            rows: found,
            errors,
            ..
        } = self.read(&|m| *m == manager, units::Listing::All).await;
        let starts = |p: &Process| {
            started
                && p.starts
                    .as_ref()
                    .is_some_and(|s| process_id(&p.manager, s) == id)
        };
        let at = found
            .iter()
            .position(|p| p.id == id)
            .or_else(|| found.iter().position(starts));
        at.map(|i| found[i].clone()).ok_or_else(|| {
            let why = match errors.is_empty() {
                true => String::new(),
                false => format!(" ({})", errors.join("; ")),
            };
            Error::new(NOT_FOUND, format!("No process {id} on this node{why}"))
        })
    }

    /// Starts, stops or restarts a process within [`ACTION`]: a timer's or
    /// path unit's acts on the service it starts. The process as it is
    /// after, each failure in systemd's words, and how it ended.
    pub async fn act(
        &self,
        id: &str,
        change: Change,
    ) -> Result<(Process, Vec<String>, Outcome), Error> {
        // One action at a time, each judged on a read taken after the one
        // before it ended.
        let _one = self.acting.lock().await;
        let process = self.one(id).await?;
        if !process.controllable || (change != Change::Start && !process.stoppable()) {
            let why = process
                .refusal
                .clone()
                .unwrap_or_else(|| format!("{} is not started or stopped here", process.name));
            return Err(Error::new(NOT_CONTROLLABLE, why));
        }
        let unit = process.starts.clone().unwrap_or(process.unit.clone());
        let (errors, outcome) = match units::act(&Manager::Own, &unit, change.verb(), ACTION).await
        {
            Ok(()) => (vec![], Outcome::Done),
            Err(Refusal::Failed(e)) => (vec![e], Outcome::Failed),
            Err(Refusal::Unconfirmed(e)) => (vec![e], Outcome::Unconfirmed),
        };
        let name = &process.name;
        let verb = change.verb();
        let (failure, text) = match outcome {
            Outcome::Done => (false, format!("{name} {}", change.done())),
            Outcome::Failed => (
                true,
                format!("{name}: {verb} failed: {}", errors.join("; ")),
            ),
            Outcome::Unconfirmed => (
                true,
                format!("{name}: {verb} unconfirmed: {}", errors.join("; ")),
            ),
        };
        self.events.record("service", failure, text);
        let after = self.one(id).await.unwrap_or(process);
        Ok((after, errors, outcome))
    }

    /// The last `lines` lines a process's work logged, oldest first: a
    /// timer's or path unit's is its service's, which may be asked for by
    /// its own id. A private workspace's is refused, the timer's name and
    /// the service's both asked of; another's has what names a private
    /// workspace hidden ([`private::Private::scrub_log`]), and with every
    /// line hidden the answer says why.
    pub async fn log(
        &self,
        id: &str,
        lines: usize,
        invocation: Option<&str>,
    ) -> Result<ServiceLog, Error> {
        if let Some(i) = invocation
            && !(i.len() == 32 && i.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(Error::new(
                BAD_REQUEST,
                format!("{i:?} is no invocation: give a past activation's from timer list"),
            ));
        }
        let process = self.found(id, true).await?;
        let manager = match &process.manager {
            ProcessManager::System => Manager::System,
            ProcessManager::User => Manager::Own,
            ProcessManager::OtherUser(user) => Manager::User(user.clone()),
            ProcessManager::Windows => {
                return Err(Error::new(
                    NOT_FOUND,
                    format!(
                        "{} is recorded from the Windows side: it has no log here",
                        process.name
                    ),
                ));
            }
        };
        let unit = process.starts.clone().unwrap_or(process.unit.clone());
        self.not_private(&manager, &process, &unit).await?;
        // A unit that is no private workspace's can still name one in what
        // it logs: those words are hidden, and every path while the list
        // does not read.
        let private = self.hidden_in_logs().await;
        let mut log = match units::journal::log(&manager, &unit, lines, invocation).await {
            Ok(lines) => ServiceLog {
                lines: lines
                    .into_iter()
                    .map(|line| LogLine {
                        text: private.scrub_log(&line.text),
                        ..line
                    })
                    .collect(),
                errors: vec![],
            },
            Err(e) => ServiceLog {
                lines: vec![],
                errors: vec![private.scrub_log(&e)],
            },
        };
        if !(log.lines.is_empty() && log.errors.is_empty()) {
            log.errors.extend(private.sessions_unread());
        }
        Ok(log)
    }
}

impl Processes {
    /// Refuses when `process`, doing its work in `unit`, is a private
    /// workspace's ([`private`]), or when that cannot be told.
    async fn not_private(
        &self,
        manager: &Manager,
        process: &Process,
        unit: &str,
    ) -> Result<(), Error> {
        let refuse = |why: String| Err(Error::new(PRIVATE, why));
        match self
            .private_units(manager, &[process.unit.as_str(), unit])
            .await
        {
            Ok(private) if private.is_empty() => Ok(()),
            Ok(_) => refuse(format!(
                "{} is a private workspace's: its log is not read",
                process.name
            )),
            Err(Unknown::List(e)) => {
                let words =
                    format!("No log is read while the private workspaces are not known: {e}");
                if !self
                    .said_unknown
                    .swap(true, std::sync::atomic::Ordering::Relaxed)
                {
                    eprintln!("ahjo: {words}");
                    self.events.record("host", true, words.clone());
                }
                refuse(words)
            }
            Err(Unknown::Systemd(e)) => refuse(format!(
                "{} is not read: whether it is a private workspace's could not be told: {e}",
                process.name
            )),
        }
    }

    /// Which of `names`, units of `manager`, are a private workspace's
    /// ([`private`]): by its name, or by a path in what systemd says of
    /// it. When that cannot be told, the error says why, and every one of
    /// them is to be taken as private.
    pub async fn private_units(
        &self,
        manager: &Manager,
        names: &[&str],
    ) -> Result<BTreeSet<String>, Unknown> {
        let roots =
            private::roots(self.private.as_deref(), self.home.as_deref()).map_err(Unknown::List)?;
        self.private_among(manager, names, &private::with_real(roots))
            .await
    }

    /// [`Processes::private_units`] under `roots`, with their real paths
    /// ([`private::with_real`]), resolved once by the caller.
    async fn private_among(
        &self,
        manager: &Manager,
        names: &[&str],
        roots: &[PathBuf],
    ) -> Result<BTreeSet<String>, Unknown> {
        let mut asked: Vec<&str> = Vec::new();
        for name in names {
            if !asked.contains(name) {
                asked.push(name);
            }
        }
        if roots.is_empty() || asked.is_empty() {
            return Ok(BTreeSet::new());
        }
        let mut args = vec![
            "show",
            "--no-pager",
            "--property=Id,Names,LoadState,FragmentPath,SourcePath,DropInPaths,\
             WorkingDirectory,RootDirectory,Environment,EnvironmentFiles,BindPaths,\
             BindReadOnlyPaths,ReadWritePaths,ReadOnlyPaths,StateDirectory,CacheDirectory,\
             LogsDirectory,ConfigurationDirectory,RuntimeDirectory,ExecCondition,ExecStartPre,\
             ExecStart,ExecStartPost,ExecReload,ExecStop,ExecStopPost",
        ];
        args.push("--");
        args.extend(&asked);
        let c = units::call(manager, "systemctl", &args).map_err(Unknown::Systemd)?;
        let (out, _) = units::read(c, "systemctl", units::SYSTEMCTL)
            .await
            .map_err(Unknown::Systemd)?;
        // One block a unit, found by its `Id` or, for an alias, its
        // `Names`: a name systemd tells nothing of cannot be told not to
        // be private.
        let blocks = units::blocks(&out);
        let mut private = BTreeSet::new();
        for name in asked {
            let said = blocks
                .iter()
                .find(|block| {
                    block.iter().any(|(k, v)| {
                        (k == "Id" && v == name)
                            || (k == "Names" && v.split_whitespace().any(|n| n == name))
                    })
                })
                .ok_or_else(|| Unknown::Systemd(format!("systemctl told nothing of {name}")))?;
            // The unit's every name is checked, not only the one asked:
            // an alias says nothing of the workspace its unit is.
            let names: BTreeSet<&str> = std::iter::once(name)
                .chain(
                    said.iter()
                        .filter_map(|(k, v)| (k == "Id").then_some(v.as_str())),
                )
                .chain(
                    said.iter()
                        .filter(|(k, _)| k == "Names")
                        .flat_map(|(_, v)| v.split_whitespace()),
                )
                .collect();
            // A unit systemd cannot find says nothing that could tell it
            // apart from a private workspace's.
            let missing = said
                .iter()
                .any(|(k, v)| k == "LoadState" && v == "not-found");
            let said: String = said.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
            if missing
                || names
                    .iter()
                    .any(|n| private::holds(roots, self.home.as_deref(), n, &said))
            {
                private.insert(name.to_owned());
            }
        }
        Ok(private)
    }

    /// The folder of the host's setup, when the node has one.
    pub fn setup(&self) -> Option<&Path> {
        self.setup.as_deref()
    }
}

/// Why it cannot be told whether a unit is a private workspace's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unknown {
    /// The list of private workspaces did not read.
    List(String),
    /// systemd did not say what the unit is.
    Systemd(String),
}

impl std::fmt::Display for Unknown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unknown::List(e) => write!(f, "the private workspaces are not known: {e}"),
            Unknown::Systemd(e) => write!(f, "systemd did not say what the units are: {e}"),
        }
    }
}

/// A process as `ahjo service` gives it: one component, the unit that
/// does its work.
pub fn service(p: &Process) -> Service {
    let (state, active) = match p.state {
        ProcessState::Running => ("running", "active"),
        ProcessState::Failed => ("failed", "failed"),
        ProcessState::Starting => ("starting", "activating"),
        ProcessState::Stopping => ("stopping", "deactivating"),
        ProcessState::Stopped => ("stopped", "inactive"),
        _ => ("unknown", "unknown"),
    };
    Service {
        id: p.id.clone(),
        name: p.name.clone(),
        description: p.description.clone(),
        link: String::new(),
        state: state.into(),
        controllable: p.controllable,
        components: vec![Component {
            unit: p.starts.clone().unwrap_or(p.unit.clone()),
            state: active.into(),
            sub: p.sub.clone(),
            since: p.since,
            restarts: p.restarts,
        }],
    }
}

/// What rows ask of the machine beyond systemd's word: where links lead,
/// whose repository a file is in, and what runs in a cgroup.
pub trait Machine {
    /// Where the file at `path` links to, if it is a link.
    fn link(&self, path: &Path) -> Option<PathBuf>;
    /// The project whose folder holds `path`.
    fn project(&self, path: &Path) -> Option<String>;
    /// Whether a tmux server runs in the cgroup `group`.
    fn holds_sessions(&self, group: &str) -> bool;
    /// Whether this node runs in the cgroup `group`.
    fn holds_node(&self, group: &str) -> bool;
    /// The setup's folder, which relative sources are under.
    fn setup(&self) -> Option<&Path>;
    /// The user's own unit folder, `~/.config/systemd/user`.
    fn home_units(&self) -> Option<&Path>;
    /// Whether something runs in another user's unit, and its memory.
    fn outside(&self, user: &str, unit: &str) -> Option<(bool, Option<u64>)>;
    /// A unit file's `Description=`.
    fn description_in(&self, file: &Path) -> Option<String>;
}

struct Live {
    /// The private roots and their real paths; none while not known.
    roots: Option<Vec<PathBuf>>,
    setup: Option<PathBuf>,
    cgroups: PathBuf,
    home_units: Option<PathBuf>,
}

impl Machine for Live {
    fn link(&self, path: &Path) -> Option<PathBuf> {
        if private::under(self.roots.as_deref(), path) {
            return None;
        }
        let to = std::fs::read_link(path).ok()?;
        Some(match to.is_absolute() {
            true => to,
            false => path.parent()?.join(to),
        })
    }
    fn project(&self, path: &Path) -> Option<String> {
        // Nothing under a private root is looked at.
        match private::under(self.roots.as_deref(), path) {
            true => None,
            false => setup::project_of(path),
        }
    }
    fn holds_sessions(&self, group: &str) -> bool {
        units::holds_tmux(&self.cgroups, group)
    }
    fn holds_node(&self, group: &str) -> bool {
        units::holds_pid(&self.cgroups, group, std::process::id())
    }
    fn setup(&self) -> Option<&Path> {
        self.setup.as_deref()
    }
    fn home_units(&self) -> Option<&Path> {
        self.home_units.as_deref()
    }
    fn outside(&self, user: &str, unit: &str) -> Option<(bool, Option<u64>)> {
        units::outside(&self.cgroups, units::uid_of(user)?, unit)
    }
    fn description_in(&self, file: &Path) -> Option<String> {
        // Nothing under a private root is read.
        if private::under(self.roots.as_deref(), file) {
            return None;
        }
        setup::description_in(file)
    }
}

/// A unit's name on the page: without its suffix, an instance before its
/// template.
pub fn name_of(unit: &str) -> String {
    let stem = unit.rsplit_once('.').map_or(unit, |(stem, _)| stem);
    match stem.split_once('@') {
        Some((template, instance)) if !instance.is_empty() => format!("{instance} {template}"),
        _ => stem.to_owned(),
    }
}

fn kind_of(unit: &str) -> ProcessKind {
    if unit.ends_with(".timer") {
        ProcessKind::Timer
    } else if unit.ends_with(".path") {
        ProcessKind::Path
    } else {
        ProcessKind::Service
    }
}

/// Whether a unit file at `fragment` is the host's own for `manager`:
/// under `/etc`, a runtime folder (not a generator's), or the user's own.
fn own_place(fragment: &str, home_units: Option<&Path>) -> bool {
    if fragment.is_empty() || fragment.contains("/systemd/generator") {
        return false;
    }
    fragment.starts_with("/etc/systemd/")
        || fragment.starts_with("/run/")
        || home_units.is_some_and(|h| Path::new(fragment).starts_with(h))
}

/// The template a unit is an instance of: `desk@.service` for
/// `desk@korpi.service`.
fn template_of(unit: &str) -> Option<String> {
    let (stem, suffix) = unit.rsplit_once('.')?;
    let (template, instance) = stem.split_once('@')?;
    (!instance.is_empty()).then(|| format!("{template}@.{suffix}"))
}

/// The project that owns `unit`: from its boot record entry's source,
/// else the file its unit file links to, else the distribution's when
/// its file is the distribution's.
fn owner(unit: &Unit, entry: Option<&Entry>, m: &dyn Machine) -> Option<String> {
    if let Some(entry) = entry {
        return match (&entry.source, m.setup()) {
            (Some(source), Some(setup)) => m.project(&setup::source_path(setup, source)),
            (Some(source), None) => m.project(Path::new(source)),
            (None, _) => distribution(&unit.fragment).then(|| DISTRIBUTION.into()),
        };
    }
    if distribution(&unit.fragment) {
        return Some(DISTRIBUTION.into());
    }
    if unit.fragment.is_empty() || unit.transient {
        return None;
    }
    let file = Path::new(&unit.fragment);
    m.project(&m.link(file)?)
}

fn distribution(fragment: &str) -> bool {
    fragment.starts_with("/usr/lib/") || fragment.starts_with("/lib/")
}

/// What a unit's state reads as, the work's.
fn work_state(u: &Unit) -> Option<ProcessState> {
    Some(match (u.active.as_str(), u.sub.as_str()) {
        // Dead and waiting to be started again: a crash loop, not a start.
        ("activating", "auto-restart") => ProcessState::Failed,
        ("active" | "reloading", _) => ProcessState::Running,
        ("activating", _) => ProcessState::Starting,
        ("deactivating", _) => ProcessState::Stopping,
        ("failed", _) => ProcessState::Failed,
        _ if !matches!(u.result.as_str(), "" | "success") => ProcessState::Failed,
        _ => return None,
    })
}

/// The rows of one manager's units.
pub fn rows(
    manager: &ProcessManager,
    units: &[Unit],
    entries: &BTreeMap<String, Entry>,
    m: &dyn Machine,
) -> Vec<Process> {
    let by_id: BTreeMap<&str, &Unit> = units.iter().map(|u| (u.id.as_str(), u)).collect();
    let shown: Vec<&Unit> = units
        .iter()
        .filter(|u| u.is_set_up())
        .filter(|u| {
            entries.contains_key(&u.id) || u.transient || own_place(&u.fragment, m.home_units())
        })
        .collect();
    // The services a shown timer or path starts are part of its row.
    let started: Vec<&str> = shown
        .iter()
        .filter(|u| kind_of(&u.id) != ProcessKind::Service)
        .filter_map(|u| u.triggers.first().map(String::as_str))
        .collect();
    let mut out = Vec::new();
    for unit in shown {
        let kind = kind_of(&unit.id);
        if kind == ProcessKind::Service && (started.contains(&unit.id.as_str()) || unit.transient) {
            continue;
        }
        let work = match kind {
            ProcessKind::Service => Some(unit),
            _ => unit
                .triggers
                .first()
                .and_then(|s| by_id.get(s.as_str()).copied()),
        };
        let entry = entries.get(&unit.id);
        let state = match kind {
            _ if unit.is_broken() => ProcessState::Failed,
            ProcessKind::Service => work_state(unit).unwrap_or(ProcessState::Stopped),
            _ => work
                .and_then(work_state)
                .unwrap_or(match unit.active.as_str() {
                    "active" if kind == ProcessKind::Timer => ProcessState::Waiting,
                    "active" => ProcessState::Watching,
                    "failed" => ProcessState::Failed,
                    "activating" => ProcessState::Starting,
                    "deactivating" => ProcessState::Stopping,
                    _ => ProcessState::Stopped,
                }),
        };
        let starts_at_boot = entry.map_or(unit.file_state == "enabled", |e| e.boot);
        let running = matches!(
            state,
            ProcessState::Running | ProcessState::Starting | ProcessState::Stopping
        );
        // A tmux server may outlive its unit's own process in the unit's
        // group (KillMode=process), so this is asked whatever the state.
        let group = work
            .map(|w| w.control_group.as_str())
            .filter(|g| !g.is_empty() && *manager == ProcessManager::User);
        let holds_sessions = group.is_some_and(|g| m.holds_sessions(g));
        let holds_node = group.is_some_and(|g| m.holds_node(g));
        let (controllable, refusal) = match manager {
            ProcessManager::User if holds_sessions => (
                true,
                Some("It holds terminal sessions: stopping it would end them.".to_owned()),
            ),
            ProcessManager::User if holds_node => (
                true,
                Some("It runs this node: stopping it here would cut off whoever asked.".to_owned()),
            ),
            ProcessManager::User => (true, None),
            _ => (
                false,
                Some("The system's: this node's user does not start or stop it.".to_owned()),
            ),
        };
        // An instance's file is its template's.
        let template = template_of(&unit.id);
        let entry_or_template = entry.or_else(|| template.as_ref().and_then(|t| entries.get(t)));
        let description = match unit.description.as_str() {
            d if d.is_empty() || d == unit.id => {
                work.map(|w| w.description.clone()).unwrap_or_default()
            }
            d => d.to_owned(),
        };
        out.push(Process {
            id: process_id(manager, &unit.id),
            manager: manager.clone(),
            unit: unit.id.clone(),
            name: name_of(&unit.id),
            kind,
            owner: owner(unit, entry_or_template, m),
            description,
            state,
            sub: match unit.is_broken() {
                true => unit.load.clone(),
                false => work.map(|w| w.sub.clone()).unwrap_or_default(),
            },
            result: work.map(|w| w.result.clone()).unwrap_or_default(),
            memory: work.filter(|_| running).and_then(|w| w.memory),
            starts: (kind != ProcessKind::Service)
                .then(|| unit.triggers.first().cloned())
                .flatten(),
            triggers: unit.when.clone(),
            off: state == ProcessState::Stopped && !starts_at_boot,
            controllable,
            refusal,
            holds_sessions,
            holds_node,
            since: work
                .filter(|_| running)
                .and(work.and_then(|w| w.since))
                .or(unit.since),
            restarts: work.map_or(0, |w| w.restarts),
        });
    }
    out
}

/// The rows of another user's units, as the boot record names them:
/// running while something runs in them, else not known.
fn outside_rows(user: &str, entries: &BTreeMap<String, Entry>, m: &dyn Machine) -> Vec<Process> {
    let manager = ProcessManager::OtherUser(user.to_owned());
    entries
        .iter()
        .filter(|(unit, e)| {
            !e.masked
                && !unit.contains("@.")
                && [".service", ".timer", ".path"]
                    .iter()
                    .any(|k| unit.ends_with(k))
        })
        .map(|(unit, entry)| {
            let file = match (&entry.source, m.setup()) {
                (Some(source), Some(setup)) => Some(setup::source_path(setup, source)),
                (Some(source), None) => Some(PathBuf::from(source)),
                _ => None,
            };
            let seen = m.outside(user, unit);
            Process {
                id: process_id(&manager, unit),
                manager: manager.clone(),
                unit: unit.clone(),
                name: name_of(unit),
                kind: kind_of(unit),
                owner: file.as_deref().and_then(|f| m.project(f)),
                description: file
                    .as_deref()
                    .and_then(|f| m.description_in(f))
                    .unwrap_or_default(),
                state: match seen {
                    Some(_) => ProcessState::Running,
                    None => ProcessState::Unknown,
                },
                sub: String::new(),
                result: String::new(),
                memory: seen.and_then(|(_, memory)| memory),
                starts: None,
                triggers: vec![],
                off: false,
                controllable: false,
                refusal: Some(format!(
                    "{user}'s: this node sees only whether it runs, and does not start or stop it."
                )),
                holds_sessions: false,
                holds_node: false,
                since: None,
                restarts: 0,
            }
        })
        .collect()
}

/// A Windows task's row, as recorded.
fn task_row(task: setup::Task, setup: &Path) -> Process {
    Process {
        id: process_id(&ProcessManager::Windows, &task.name),
        manager: ProcessManager::Windows,
        name: task.name.clone(),
        unit: task.name,
        kind: ProcessKind::Windows,
        owner: setup::project_of(&setup.join("windows")),
        description: task.description,
        state: ProcessState::Recorded,
        sub: String::new(),
        result: String::new(),
        memory: None,
        starts: None,
        triggers: task.when,
        off: false,
        controllable: false,
        refusal: Some("Recorded from the Windows side: its state is not read here.".into()),
        holds_sessions: false,
        holds_node: false,
        since: None,
        restarts: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        links: BTreeMap<PathBuf, PathBuf>,
        keepers: Vec<String>,
        running: Vec<String>,
    }

    impl Machine for Fake {
        fn link(&self, path: &Path) -> Option<PathBuf> {
            self.links.get(path).cloned()
        }
        fn project(&self, path: &Path) -> Option<String> {
            // Every project is a folder of /srv, and /srv one itself.
            let rest = path.strip_prefix("/srv").ok()?;
            let first = rest.components().next()?.as_os_str().to_string_lossy();
            Some(match first.as_ref() {
                "ops" | "tools" => "srv".into(),
                name => name.into(),
            })
        }
        fn holds_sessions(&self, group: &str) -> bool {
            self.keepers.iter().any(|k| group.ends_with(k.as_str()))
        }
        fn holds_node(&self, group: &str) -> bool {
            group.ends_with("/ahjo.service")
        }
        fn setup(&self) -> Option<&Path> {
            Some(Path::new("/srv/landmass-host"))
        }
        fn home_units(&self) -> Option<&Path> {
            Some(Path::new("/home/u/.config/systemd/user"))
        }
        fn outside(&self, _: &str, unit: &str) -> Option<(bool, Option<u64>)> {
            self.running
                .iter()
                .any(|r| r == unit)
                .then_some((true, Some(7)))
        }
        fn description_in(&self, file: &Path) -> Option<String> {
            Some(format!("from {}", file.display()))
        }
    }

    fn unit(id: &str, active: &str, fragment: &str) -> Unit {
        Unit {
            id: id.into(),
            description: format!("{id} does its work"),
            load: "loaded".into(),
            active: active.into(),
            sub: if active == "active" {
                "running"
            } else {
                "dead"
            }
            .into(),
            result: "success".into(),
            fragment: fragment.into(),
            control_group: format!("/app.slice/{id}"),
            ..Unit::default()
        }
    }

    const HOME: &str = "/home/u/.config/systemd/user";

    fn row<'a>(rows: &'a [Process], unit: &str) -> &'a Process {
        rows.iter()
            .find(|p| p.unit == unit)
            .unwrap_or_else(|| panic!("no row for {unit}"))
    }

    #[test]
    fn the_hosts_own_units_show_and_the_distributions_and_missing_do_not() {
        let mut timer = unit("backup.timer", "active", &format!("{HOME}/backup.timer"));
        timer.triggers = vec!["backup.service".into()];
        timer.when = vec!["OnCalendar=*-*-* 05:30:00".into()];
        let mut backup = unit(
            "backup.service",
            "inactive",
            &format!("{HOME}/backup.service"),
        );
        backup.result = "exit-code".into();
        let mut transient = unit(
            "athena-followup.timer",
            "active",
            "/run/user/1000/systemd/transient/athena-followup.timer",
        );
        transient.transient = true;
        transient.triggers = vec!["athena-followup.service".into()];
        let mut followup = unit("athena-followup.service", "inactive", "");
        followup.transient = true;
        let mut path = unit("inbox.path", "active", &format!("{HOME}/inbox.path"));
        path.triggers = vec!["inbox.service".into()];
        path.when = vec!["PathChanged=/srv/inbox".into()];
        let inbox = unit(
            "inbox.service",
            "inactive",
            &format!("{HOME}/inbox.service"),
        );
        let mut gone = unit("room.service", "inactive", "");
        gone.load = "not-found".into();
        let units = vec![
            timer,
            backup,
            transient,
            followup,
            path,
            inbox,
            unit(
                "gallery.service",
                "inactive",
                &format!("{HOME}/gallery.service"),
            ),
            unit(
                "desk@korpi.service",
                "active",
                &format!("{HOME}/desk@korpi.service"),
            ),
            unit(
                "desk@.service",
                "inactive",
                &format!("{HOME}/desk@.service"),
            ),
            unit(
                "dbus.service",
                "active",
                "/usr/lib/systemd/user/dbus.service",
            ),
            unit(
                "app-x@autostart.service",
                "inactive",
                "/run/user/1000/systemd/generator.late/app-x@autostart.service",
            ),
            gone,
        ];
        let mut fake = Fake::default();
        fake.links.insert(
            format!("{HOME}/backup.timer").into(),
            "/srv/landmass-host/units/u/backup.timer".into(),
        );
        fake.links.insert(
            format!("{HOME}/gallery.service").into(),
            "/srv/gallery/systemd/gallery.service".into(),
        );
        let mut entries = BTreeMap::new();
        entries.insert(
            "desk@.service".to_owned(),
            Entry {
                source: Some("/srv/desk/systemd/desk@.service".into()),
                ..Entry::default()
            },
        );
        let rows = rows(&ProcessManager::User, &units, &entries, &fake);
        let mut listed: Vec<&str> = rows.iter().map(|p| p.unit.as_str()).collect();
        listed.sort();
        assert_eq!(
            listed,
            [
                "athena-followup.timer",
                "backup.timer",
                "desk@korpi.service",
                "gallery.service",
                "inbox.path"
            ],
            "a timer's or path's service is in its row; no template, generated, \
             distribution's or missing unit shows"
        );
        let backup = row(&rows, "backup.timer");
        assert_eq!(
            (backup.kind, backup.state, backup.starts.as_deref()),
            (
                ProcessKind::Timer,
                ProcessState::Failed,
                Some("backup.service")
            ),
            "a timer whose last run failed is failed"
        );
        assert_eq!(backup.owner.as_deref(), Some("landmass-host"));
        assert_eq!(backup.triggers, ["OnCalendar=*-*-* 05:30:00"]);
        let followup = row(&rows, "athena-followup.timer");
        assert_eq!(followup.state, ProcessState::Waiting);
        assert_eq!(followup.starts.as_deref(), Some("athena-followup.service"));
        assert_eq!(
            followup.owner, None,
            "a transient unit's owner is not known"
        );
        let inbox = row(&rows, "inbox.path");
        assert_eq!(inbox.state, ProcessState::Watching);
        let desk = row(&rows, "desk@korpi.service");
        assert_eq!(
            (desk.name.as_str(), desk.owner.as_deref()),
            ("korpi desk", Some("desk")),
            "an instance belongs to its template's project, named by its instance"
        );
        let gallery = row(&rows, "gallery.service");
        assert!(
            gallery.off,
            "stopped and not started at boot: set up but off"
        );
        assert_eq!(gallery.owner.as_deref(), Some("gallery"));
        assert!(rows.iter().all(|p| p.controllable && !p.holds_sessions));
    }

    #[test]
    fn a_service_holding_sessions_starts_but_is_never_stopped() {
        let mut units = vec![
            unit(
                "keeper.service",
                "active",
                &format!("{HOME}/keeper.service"),
            ),
            unit("web.service", "active", &format!("{HOME}/web.service")),
            unit("ahjo.service", "active", &format!("{HOME}/ahjo.service")),
            unit(
                "broken.service",
                "inactive",
                &format!("{HOME}/broken.service"),
            ),
        ];
        // A tmux server outlives its unit's own process (KillMode=process).
        units[0].active = "inactive".into();
        // A unit file systemd could not take is set up, and failing.
        units[3].load = "bad-setting".into();
        let fake = Fake {
            keepers: vec!["keeper.service".into()],
            ..Fake::default()
        };
        let rows = rows(&ProcessManager::User, &units, &BTreeMap::new(), &fake);
        let keeper = row(&rows, "keeper.service");
        assert!(keeper.holds_sessions && keeper.controllable && !keeper.stoppable());
        assert!(keeper.refusal.as_deref().unwrap().contains("sessions"));
        assert!(row(&rows, "web.service").stoppable());
        // The node's own unit starts but is never stopped from the node.
        let node = row(&rows, "ahjo.service");
        assert!(node.holds_node && node.controllable && !node.stoppable());
        assert!(node.refusal.as_deref().unwrap().contains("runs this node"));
        let broken = row(&rows, "broken.service");
        assert_eq!(
            (broken.state, broken.sub.as_str()),
            (ProcessState::Failed, "bad-setting")
        );
    }

    #[test]
    fn the_systems_units_are_shown_and_never_controlled() {
        let mut entries = BTreeMap::new();
        entries.insert(
            "ssh.service".to_owned(),
            Entry {
                boot: true,
                ..Entry::default()
            },
        );
        entries.insert(
            "landmass-backup.timer".to_owned(),
            Entry {
                source: Some("system/landmass-backup.timer".into()),
                boot: true,
                ..Entry::default()
            },
        );
        entries.insert("docker.service".to_owned(), Entry::default());
        let mut timer = unit(
            "landmass-backup.timer",
            "active",
            "/etc/systemd/system/landmass-backup.timer",
        );
        timer.triggers = vec!["landmass-backup.service".into()];
        let units = vec![
            unit(
                "ssh.service",
                "active",
                "/usr/lib/systemd/system/ssh.service",
            ),
            unit(
                "docker.service",
                "inactive",
                "/usr/lib/systemd/system/docker.service",
            ),
            unit(
                "cron.service",
                "active",
                "/usr/lib/systemd/system/cron.service",
            ),
            timer,
            unit(
                "landmass-backup.service",
                "inactive",
                "/etc/systemd/system/landmass-backup.service",
            ),
        ];
        let rows = rows(&ProcessManager::System, &units, &entries, &Fake::default());
        assert_eq!(rows.len(), 3, "cron is the distribution's and not recorded");
        assert_eq!(
            row(&rows, "ssh.service").owner.as_deref(),
            Some(DISTRIBUTION)
        );
        assert!(row(&rows, "docker.service").off);
        assert_eq!(
            row(&rows, "landmass-backup.timer").owner.as_deref(),
            Some("landmass-host")
        );
        assert!(rows.iter().all(|p| !p.controllable && p.refusal.is_some()));
        assert_eq!(row(&rows, "ssh.service").id, "system/ssh.service");
    }

    #[test]
    fn another_users_units_run_or_are_not_known_and_masked_ones_do_not_show() {
        let mut entries = BTreeMap::new();
        entries.insert(
            "hermes-gateway.service".to_owned(),
            Entry {
                source: Some("units/doubtfire/hermes-gateway.service".into()),
                boot: true,
                ..Entry::default()
            },
        );
        entries.insert("idle.service".to_owned(), Entry::default());
        entries.insert(
            "openclaw.service".to_owned(),
            Entry {
                masked: true,
                ..Entry::default()
            },
        );
        let fake = Fake {
            running: vec!["hermes-gateway.service".into()],
            ..Fake::default()
        };
        let rows = outside_rows("doubtfire", &entries, &fake);
        assert_eq!(rows.len(), 2);
        let hermes = row(&rows, "hermes-gateway.service");
        assert_eq!(hermes.id, "user:doubtfire/hermes-gateway.service");
        assert_eq!(
            (hermes.state, hermes.memory, hermes.owner.as_deref()),
            (ProcessState::Running, Some(7), Some("landmass-host"))
        );
        assert_eq!(
            hermes.description,
            "from /srv/landmass-host/units/doubtfire/hermes-gateway.service"
        );
        assert!(!hermes.controllable);
        assert_eq!(row(&rows, "idle.service").state, ProcessState::Unknown);
    }

    #[test]
    fn a_service_is_its_process_with_the_unit_doing_its_work() {
        let units = vec![unit(
            "web.service",
            "active",
            &format!("{HOME}/web.service"),
        )];
        let p = rows(
            &ProcessManager::User,
            &units,
            &BTreeMap::new(),
            &Fake::default(),
        )
        .remove(0);
        let s = service(&p);
        assert_eq!(
            (s.id.as_str(), s.state.as_str()),
            ("user/web.service", "running")
        );
        assert_eq!(s.components[0].unit, "web.service");
        assert_eq!(s.components[0].state, "active");
    }

    /// A unit file that links into a repository in a private workspace:
    /// no owner, and nothing there read, neither the repository nor the
    /// file; while the roots are not known, not even the link.
    #[cfg(unix)]
    #[test]
    fn a_unit_file_linking_into_a_private_repository_has_no_owner() {
        let dir = std::env::temp_dir().join(format!("ahjo-live-private-{}", std::process::id()));
        let root = dir.join("hideaway");
        let repo = root.join("tools");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("units")).unwrap();
        let file = repo.join("units/sweep.service");
        std::fs::write(&file, "[Unit]\nDescription=Sweep the hideaway\n").unwrap();
        let units = dir.join("units");
        std::fs::create_dir_all(&units).unwrap();
        std::os::unix::fs::symlink(&file, units.join("sweep.service")).unwrap();
        let live = |roots: Option<Vec<PathBuf>>| Live {
            roots,
            setup: None,
            cgroups: dir.join("cgroups"),
            home_units: None,
        };
        let sweep = unit(
            "sweep.service",
            "active",
            &units.join("sweep.service").display().to_string(),
        );

        let open = live(Some(Vec::new()));
        assert_eq!(owner(&sweep, None, &open).as_deref(), Some("tools"));
        assert!(open.description_in(&file).is_some());

        let private = live(Some(private::with_real(vec![root.clone()])));
        assert_eq!(owner(&sweep, None, &private), None);
        assert_eq!(private.description_in(&file), None);

        let unknown = live(None);
        assert_eq!(unknown.link(&units.join("sweep.service")), None);
        assert_eq!(owner(&sweep, None, &unknown), None);
        assert_eq!(unknown.description_in(&file), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
