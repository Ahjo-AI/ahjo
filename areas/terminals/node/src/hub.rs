//! Several tmux servers as one (issue #39): the service user's own, and one
//! per Unix user the host gives Ahjo access to. Each is followed by its own
//! [`Engine`]; the hub gives clients one list and one set of ids.
//!
//! The first server keeps tmux's ids, so a host with one server sees no
//! change and saved workspaces keep working. Another server's panes carry its
//! index in the top 8 bits of the pane id, and its sessions carry the user:
//! `$3@alice`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use tokio::sync::{mpsc, watch};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{Instant, timeout, timeout_at};

use crate::agent_events::hooks::Hooks;
use crate::agent_events::{Answer, Event, Events, Kind};
use crate::launch::{self, Config, Launch};
use crate::long_sends::LongSends;
use crate::place::{Found, Place, Places};
use crate::private::{self, PrivateWorkspaces};
use crate::projects::Projects;
use ahjo_term::backend::Backend;
use ahjo_term::control::PaneId;
use ahjo_term::engine::{
    Delivering, Engine, PaneStream, Sent, SessionInfo, Thumbnail, Typed, Typist, Untaken,
};
use ahjo_terminals_contract::commands::UnlistedServer;

/// Bits of a pane id that are tmux's own; the rest say which server.
const PANE_BITS: u32 = 24;
const PANE_MASK: u32 = (1 << PANE_BITS) - 1;

/// How long a server may take to be listed for a command, and a launched or
/// renamed session to show in the list.
const LISTED_WITHIN: Duration = Duration::from_secs(5);

/// How long a command waits for a server that did not answer the last time:
/// enough for one that answers again, and little for the others' sake.
const SILENT_WAIT: Duration = Duration::from_millis(250);

/// How long what a client typed waits to know which program its pane runs:
/// all else that client types waits behind it.
const PROGRAM_WAIT: Duration = Duration::from_millis(500);

/// The most servers one hub follows.
pub const MAX_SERVERS: usize = 1 << (32 - PANE_BITS);

pub use ahjo_term::Renames;

/// One tmux server and who owns it.
pub struct Server {
    /// `None` for the service user's own server.
    pub user: Option<String>,
    pub engine: Arc<Engine>,
}

impl Server {
    /// The backend its engine follows, for one-shot commands.
    pub fn backend(&self) -> &dyn Backend {
        self.engine.backend().as_ref()
    }

    /// What is told of it when its last listing failed.
    fn unlisted(&self) -> Option<UnlistedServer> {
        let failed = self.engine.unlisted()?;
        let listed = failed.listed_at;
        let listed = listed.and_then(|at| at.duration_since(UNIX_EPOCH).ok());
        Some(UnlistedServer {
            user: self.user.clone(),
            why: failed.why,
            last_listed: listed.map(|since| since.as_secs()),
        })
    }

    /// Whether it did not answer its last listing. What is asked of it then
    /// is not answered either, or much later.
    pub fn is_silent(&self) -> bool {
        self.engine.unlisted().is_some_and(|it| it.is_silent)
    }

    /// Refuses, saying so, when it [`Server::is_silent`], and has it asked
    /// again, so the next command knows if it answers.
    pub fn answers(&self) -> Result<()> {
        match self.unlisted().filter(|_| self.is_silent()) {
            Some(unlisted) => {
                self.engine.relist();
                bail!("{unlisted}")
            }
            None => Ok(()),
        }
    }
}

/// A tmux window and the pane it currently shows, with that pane's folder.
#[derive(Debug, serde::Serialize)]
pub struct WindowInfo {
    pub index: u32,
    pub name: String,
    pub pane: u32,
    pub cwd: String,
}

/// What a delivery finds in its pane.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Meets {
    /// A program that reads: with Enter, nothing goes in where it asks
    /// something.
    Open,
    /// One that may still be starting: the text waits until it is ready.
    Starting,
    /// The question that the text answers, always with Enter.
    Question,
}

pub struct Hub {
    servers: Vec<Server>,
    generation: watch::Sender<u64>,
    forwarders: Vec<JoinHandle<()>>,
    events: Arc<Events>,
    /// How launches install completion hooks, or why they can't.
    hooks: Result<Hooks, String>,
    /// The folder `~` names for the node's own user.
    home: Option<std::path::PathBuf>,
    /// Where text too long to paste goes; a hub built without (a test's)
    /// pastes all of it.
    long_sends: Option<LongSends>,
    /// Which sessions are in a private workspace; a hub built without (a
    /// test's) has none.
    private: Option<PrivateWorkspaces>,
    /// Which project each session belongs to; a hub built without (a
    /// test's) knows none.
    places: Option<Arc<Places>>,
}

/// How a mouse change went: on how many servers, and why not on the rest.
#[derive(Debug)]
pub struct Mouse {
    pub total: usize,
    pub failures: Vec<String>,
}

impl Mouse {
    pub fn applied(&self) -> usize {
        self.total - self.failures.len()
    }
}

impl Hub {
    /// Follows these servers, the service user's own first. Needs a Tokio
    /// runtime: it forwards each engine's changes.
    pub fn new(servers: Vec<Server>) -> Result<Hub> {
        if servers.is_empty() || servers.len() > MAX_SERVERS {
            bail!("between 1 and {MAX_SERVERS} tmux servers");
        }
        let (generation, _) = watch::channel(0);
        let forwarders = servers
            .iter()
            .map(|server| {
                let mut changes = server.engine.watch();
                let generation = generation.clone();
                tokio::spawn(async move {
                    while changes.changed().await.is_ok() {
                        generation.send_modify(|n| *n += 1);
                    }
                })
            })
            .collect();
        Ok(Hub {
            servers,
            generation,
            forwarders,
            events: Arc::default(),
            hooks: Err("this node was started without completion hooks".into()),
            home: None,
            long_sends: None,
            private: None,
            places: None,
        })
    }

    /// Launches asked to notify install these hooks, or are told why not.
    pub fn with_hooks(mut self, hooks: Result<Hooks, String>) -> Hub {
        self.hooks = hooks;
        self
    }

    /// The folder `~` names for the node's own user.
    pub fn with_home(mut self, home: Option<std::path::PathBuf>) -> Hub {
        self.home = home;
        self
    }

    /// Text longer than its threshold goes into a pane as a file.
    pub fn with_long_sends(mut self, long_sends: LongSends) -> Hub {
        self.long_sends = Some(long_sends);
        self
    }

    /// Sessions in these private workspaces are listed as private.
    pub fn with_private(mut self, private: PrivateWorkspaces) -> Hub {
        self.private = Some(private);
        self
    }

    /// Sessions are listed with the project they belong to, and again when
    /// that may have changed.
    pub fn with_projects(mut self, projects: Arc<Projects>) -> Hub {
        let mut found = projects.watch();
        let generation = self.generation.clone();
        self.forwarders.push(tokio::spawn(async move {
            while found.changed().await.is_ok() {
                generation.send_modify(|n| *n += 1);
            }
        }));
        self.places = Some(Arc::new(Places::new(projects)));
        self
    }

    /// Where a session stands. It is private when the folder it was started
    /// in, any that one stands for ([`ahjo_node_kit::copied::origins`]), its
    /// active pane's or its project's is in a private workspace, or while any
    /// of them is not known and there are some.
    pub fn place(&self, session: &SessionInfo) -> Place {
        let launch_folder = launch_folder(session);
        let facts = session.facts.as_ref();
        let now = facts.map(|f| f.path.as_str()).filter(|f| !f.is_empty());
        let found = match (&self.places, &launch_folder) {
            (Some(places), Some(folder)) => places.of(&session.id, folder),
            _ => Some(Found {
                ways: Some(Vec::new()),
                project: None,
            }),
        };
        let private = self.private.as_ref().is_some_and(|private| {
            let roots = private.now();
            let holds = |folder: Option<&str>| private::holds(&roots, folder);
            holds(launch_folder.as_deref())
                || holds(now)
                || match &found {
                    None => holds(None),
                    Some(Found { ways, project }) => {
                        (ways.as_ref()).map_or_else(
                            || holds(None),
                            |ways| ways.iter().any(|way| roots.holds(way)),
                        ) || (project.as_ref()).is_some_and(|p| roots.holds(p.folder.as_ref()))
                    }
                }
        });
        Place {
            private,
            launch_folder,
            project: found.and_then(|found| found.project),
        }
    }

    /// Whether a session is in a private workspace as asked: by its
    /// [`Self::place`], or because any of its panes is in one now, which the
    /// session list says only once it has read the pane's folder again. When
    /// the list of private workspaces changed since this was last asked,
    /// every client is sent its sessions again.
    pub async fn is_private_now(&self, session: &str) -> Result<bool> {
        let Some(private) = &self.private else {
            return Ok(false);
        };
        let known = (self.sessions().into_iter())
            .find(|s| s.id == session)
            .context("session no longer exists")?;
        let (server, id) = self.session(session)?;
        self.read_places(std::slice::from_ref(&known)).await;
        let folders = server
            .backend()
            .command(&["list-panes", "-s", "-t", id, "-F", "#{pane_current_path}"])
            .await?;
        let mut folders = folders.lines().map(|f| Some(f).filter(|f| !f.is_empty()));
        let roots = private.now();
        let is_private =
            self.place(&known).private || folders.any(|folder| private::holds(&roots, folder));
        if private.has_changed() {
            self.generation.send_modify(|n| *n += 1);
        }
        Ok(is_private)
    }

    /// Reads where `sessions` were started, so [`Self::place`] knows it.
    pub async fn read_places(&self, sessions: &[SessionInfo]) {
        if let Some(places) = &self.places {
            let folders = sessions.iter().filter_map(launch_folder).collect();
            places.read(folders).await;
        }
    }

    pub fn home(&self) -> Option<&std::path::Path> {
        self.home.as_deref()
    }

    /// The engine following the service user's own server.
    pub fn own_engine(&self) -> Arc<Engine> {
        self.servers[0].engine.clone()
    }

    /// The users whose servers are followed, besides the service user.
    pub fn users(&self) -> Vec<String> {
        self.servers.iter().filter_map(|s| s.user.clone()).collect()
    }

    /// The server for a user; `""` is the service user's own.
    pub fn server(&self, user: &str) -> Result<&Server> {
        self.servers
            .iter()
            .find(|s| s.user.as_deref().unwrap_or("") == user)
            .with_context(|| format!("no tmux server for user {user:?}"))
    }

    /// The server and tmux's own id for a hub pane id.
    pub fn pane(&self, pane: PaneId) -> Option<(&Server, PaneId)> {
        let server = self.servers.get((pane >> PANE_BITS) as usize)?;
        Some((server, pane & PANE_MASK))
    }

    /// The server and tmux's own id for a hub session id. Refused when that
    /// server does not answer ([`Server::answers`]).
    pub fn session<'a>(&self, session: &'a str) -> Result<(&Server, &'a str)> {
        let (server, id) = match session.split_once('@') {
            Some((id, user)) if !user.is_empty() => (self.server(user)?, id),
            Some(_) => bail!("{session:?} is not a session id"),
            None => (&self.servers[0], session),
        };
        server.answers()?;
        Ok((server, id))
    }

    /// Windows and their active panes for one session, read when its picker opens.
    pub async fn windows(&self, session: &str) -> Result<Vec<WindowInfo>> {
        let (server, id) = self.session(session)?;
        if !self.sessions().iter().any(|s| s.id == session) {
            bail!("session no longer exists");
        }
        let output = server
            .backend()
            .command(&[
                "list-windows",
                "-t",
                id,
                "-F",
                "#{window_index}\t#{pane_id}\t#{pane_current_path}\t#{window_name}",
            ])
            .await?;
        output
            .lines()
            .map(|line| {
                let mut fields = line.splitn(4, '\t');
                let index = fields.next().context("missing window index")?.parse()?;
                let pane: u32 = fields
                    .next()
                    .context("missing pane")?
                    .strip_prefix('%')
                    .context("invalid pane")?
                    .parse()?;
                let cwd = fields.next().context("missing pane folder")?.to_owned();
                let name = fields.next().context("missing window name")?.to_owned();
                let pane = self.pane_id(server, pane).context("pane id too large")?;
                Ok(WindowInfo {
                    index,
                    name,
                    pane,
                    cwd,
                })
            })
            .collect()
    }

    /// Whether the shell `pane` started with runs nothing now: what was
    /// typed into it (a harness, or the program it was started through) has
    /// ended. `None` where that cannot be read: off Linux, as with the
    /// Windows holder's panes, or when tmux does not answer, which is
    /// logged.
    pub async fn shell_runs_nothing(&self, pane: PaneId) -> Option<bool> {
        let shell = async {
            let (server, pane) = self.pane(pane).context("unknown pane")?;
            let target = format!("%{pane}");
            server
                .backend()
                .command(&["display-message", "-p", "-t", &target, "#{pane_pid}"])
                .await
        };
        match shell.await {
            Ok(pid) => runs_nothing(pid.trim()),
            Err(error) => {
                eprintln!("ahjo: the shell of %{pane}: {error:#}");
                None
            }
        }
    }

    /// The program in the pane's foreground now, as tmux names it
    /// (`#{pane_current_command}`) or, for a Python script, as the kernel
    /// does ([`ahjo_term::engine::program`]), asked at the time rather than read
    /// from the last listing, which lags a program just started.
    pub async fn foreground(&self, pane: PaneId) -> Result<String> {
        let (server, local) = self.pane(pane).context("unknown pane")?;
        let target = format!("%{local}");
        let command = server
            .backend()
            .command(&[
                "display-message",
                "-p",
                "-t",
                &target,
                "#{pane_pid} #{pane_current_command}",
            ])
            .await
            .with_context(|| format!("the program in %{local}"))?;
        Ok(ahjo_term::engine::pid_program(command.trim()))
    }

    /// Every pane of a session with the program in its foreground, asked now
    /// as [`Hub::foreground`] is.
    pub async fn programs(&self, session: &str) -> Result<Vec<(PaneId, String)>> {
        let (server, id) = self.session(session)?;
        let format = "#{pane_id} #{pane_pid} #{pane_current_command}";
        let listed = server
            .backend()
            .command(&["list-panes", "-s", "-t", id, "-F", format])
            .await
            .context("the programs in its panes")?;
        let panes: Vec<_> = (listed.lines())
            .map(|line| {
                let (pane, program) = line.split_once(' ').context("missing program")?;
                let pane = pane.strip_prefix('%').context("invalid pane")?.parse()?;
                let pane = self.pane_id(server, pane).context("pane id too large")?;
                anyhow::Ok((pane, ahjo_term::engine::pid_program(program)))
            })
            .collect::<Result<_>>()?;
        if panes.is_empty() {
            bail!("the session's panes are not listed");
        }
        Ok(panes)
    }

    /// The pane an unattended send or read goes to (CHROTE's rule): the
    /// session's one pane, or else the active pane of its active window.
    /// Refused when none is clearly active, rather than guessing a pane
    /// where the text might run as a command.
    pub async fn active_pane(&self, session: &str) -> Result<PaneId> {
        let listed = self.sessions();
        let info = listed
            .iter()
            .find(|s| s.id == session)
            .with_context(|| format!("no session {session}"))?;
        if let [pane] = info.panes.as_slice() {
            return Ok(pane.id);
        }
        let (server, id) = self.session(session)?;
        if info.panes.is_empty() {
            let why = server.unlisted().map(|why| format!(": {why}"));
            bail!(
                "{} has no panes known yet{}",
                info.name,
                why.unwrap_or_default()
            );
        }
        let panes = server
            .backend()
            .command(&[
                "list-panes",
                "-s",
                "-t",
                id,
                "-F",
                "#{pane_id} #{window_active} #{pane_active}",
            ])
            .await
            .with_context(|| info.name.clone())?;
        let pane = active(&panes).with_context(|| {
            format!(
                "{} has {} panes and no active one; give a pane",
                info.name,
                info.panes.len()
            )
        })?;
        self.pane_id(server, pane)
            .with_context(|| format!("{}: pane %{pane} is out of range", info.name))
    }

    /// A hub session id for a server's own.
    pub fn session_id(&self, server: &Server, session: &str) -> String {
        match &server.user {
            Some(user) => format!("{session}@{user}"),
            None => session.to_owned(),
        }
    }

    fn index(&self, server: &Server) -> u32 {
        self.servers
            .iter()
            .position(|s| std::ptr::eq(s, server))
            .expect("a server of this hub") as u32
    }

    /// A hub pane id for a server's own. `None` past the ids it can carry,
    /// 16 million panes into a server's life.
    pub fn pane_id(&self, server: &Server, pane: PaneId) -> Option<PaneId> {
        (pane <= PANE_MASK).then(|| (self.index(server) << PANE_BITS) | pane)
    }

    /// Returns once every server's sessions are listed afresh with their
    /// panes ([`Engine::fresh`], [`Engine::ready`]), so a command sees the
    /// sessions there are now, though nobody looks at the list meanwhile. One
    /// that does not answer in time holds nobody up again: [`Hub::unlisted`]
    /// has it, and [`Hub::session`] refuses its sessions.
    pub async fn ready(&self) -> Result<()> {
        let mut asked = JoinSet::new();
        for server in &self.servers {
            let (engine, was_silent) = (server.engine.clone(), server.is_silent());
            let by = Instant::now() + LISTED_WITHIN;
            asked.spawn(async move {
                let is_silent = || engine.unlisted().is_some_and(|it| it.is_silent);
                let is_fresh = was_silent && timeout(SILENT_WAIT, engine.fresh()).await.is_ok();
                // The listing that found it answering again may have begun
                // before the command did.
                if !is_fresh && !is_silent() {
                    engine.fresh_within(by - Instant::now()).await;
                }
                is_silent() || (timeout_at(by, engine.ready()).await).is_ok()
            });
        }
        while let Some(listed) = asked.join_next().await {
            if !listed? {
                bail!("the sessions were not listed in time");
            }
        }
        Ok(())
    }

    /// Refuses when a server's last listing failed: its sessions here are
    /// then not known to be those it holds now ([`Engine::unlisted`]).
    pub fn all_listed(&self) -> Result<()> {
        match self.servers.iter().find_map(|s| s.engine.unlisted()) {
            Some(failed) => bail!("the sessions could not be listed: {}", failed.why),
            None => Ok(()),
        }
    }

    /// The servers whose last listing failed: what is said of their sessions
    /// is from an earlier one.
    pub fn unlisted(&self) -> Vec<UnlistedServer> {
        self.servers.iter().filter_map(Server::unlisted).collect()
    }

    /// Every server's sessions, with hub ids.
    pub fn sessions(&self) -> Vec<SessionInfo> {
        let mut all = Vec::new();
        for server in &self.servers {
            for mut session in server.engine.sessions() {
                session.id = self.session_id(server, &session.id);
                session.user = server.user.clone();
                session.panes = session
                    .panes
                    .into_iter()
                    .filter_map(|mut pane| {
                        pane.id = self.pane_id(server, pane.id)?;
                        Some(pane)
                    })
                    .collect();
                session.waiting = session
                    .waiting
                    .into_iter()
                    .filter_map(|(id, question)| Some((self.pane_id(server, id)?, question)))
                    .collect();
                all.push(session);
            }
        }
        all
    }

    /// Keeps a hook's report as the session's last event and tells every
    /// client. Refused for a session the hub doesn't list.
    pub fn record_event(
        &self,
        session: &str,
        kind: Kind,
        summary: String,
        answer: Option<String>,
    ) -> Result<()> {
        if !self.sessions().iter().any(|s| s.id == session) {
            bail!("no session {session:?}");
        }
        self.events.record(session, kind, summary, answer);
        self.generation.send_modify(|n| *n += 1);
        Ok(())
    }

    /// Someone looked at the session while its event was the one heard at
    /// `at`: that event is no longer news, for anyone. A newer one stays news.
    /// True if it was news and is now seen.
    pub fn event_seen(&self, session: &str, at: u64) -> bool {
        let marked = self.events.seen(session, at);
        if marked {
            self.generation.send_modify(|n| *n += 1);
        }
        marked
    }

    /// The whole last answer of the session's agent, while it is kept.
    pub fn answer(&self, session: &str) -> Option<Answer> {
        self.events.answer(session)
    }

    /// The session's agent was seen at work, or at rest.
    pub fn observed(&self, session: &str, is_working: bool) {
        self.events.observed(session, is_working);
    }

    /// What to do once a turn has been begun or gone on with in `pane`, if an answer of its agent
    /// is kept: that answer is over. In a session of several panes the
    /// agent's is the one that runs a harness. When its server does not say
    /// which that is, the answer is over: better none than an old one told as
    /// the last.
    async fn new_turn(&self, pane: PaneId) -> Option<impl FnOnce() + Send + Sync + use<>> {
        let sessions = self.sessions();
        let session = (sessions.into_iter()).find(|s| s.panes.iter().any(|p| p.id == pane))?;
        let at = self.events.answer(&session.id)?.at;
        if session.panes.len() > 1 {
            let program = timeout(PROGRAM_WAIT, self.foreground(pane)).await;
            if let Ok(Ok(program)) = program {
                crate::agent::kind_of(&program)?;
            }
        }
        let events = self.events.clone();
        Some(move || events.new_turn(&session.id, at))
    }

    /// As [`Hub::new_turn`], for `data` as typed.
    async fn typed_turn(
        &self,
        pane: PaneId,
        data: &[u8],
    ) -> Option<impl FnOnce() + Send + Sync + use<>> {
        if !data.contains(&b'\r') {
            return None;
        }
        self.new_turn(pane).await
    }

    /// The last event of each listed session that has one.
    pub fn events(&self, sessions: &[SessionInfo]) -> HashMap<String, Event> {
        self.events.of(sessions)
    }

    /// How launches install completion hooks, if they can here.
    pub fn hooks(&self) -> Option<&Hooks> {
        self.hooks.as_ref().ok()
    }

    /// Why launches asked to notify get no completion hooks here, if they
    /// don't: every launcher says so.
    pub fn notify_off(&self) -> Option<&str> {
        self.hooks.as_ref().err().map(String::as_str)
    }

    /// Launches the session on the chosen user's server and returns its hub
    /// id once the list has it with a pane, so a caller can use it straight
    /// away, with what did not go as asked.
    pub async fn launch(
        &self,
        launcher: &Config,
        launch: &Launch,
    ) -> Result<(String, Option<String>)> {
        let mut changes = self.watch();
        let server = self.server(&launch.user)?;
        server.answers()?;
        let hooks = self.hooks.as_ref().map_err(String::as_str);
        if let Ok(hooks) = hooks
            && launch.install_completion_hooks
        {
            let live: Vec<String> = self.sessions().into_iter().map(|s| s.id).collect();
            hooks.prune(&live);
        }
        let launch::Launched { id, warning } =
            launch::launch(&server.engine, launcher, launch, hooks, self.home()).await?;
        let session = self.session_id(server, &id);
        let listed = async {
            while !self
                .sessions()
                .iter()
                .any(|s| s.id == session && !s.panes.is_empty())
            {
                if changes.changed().await.is_err() {
                    break;
                }
            }
        };
        timeout(LISTED_WITHIN, listed)
            .await
            .context("the new session did not show up")?;
        Ok((session, warning))
    }

    /// Marks a session, by its hub id, with the issue it works on, and
    /// answers whether it is dedicated to it, once the list shows both.
    /// Only the issue it was started for leaves it dedicated; another takes
    /// that mark off for good.
    pub async fn set_issue(&self, session: &str, issue: Option<&str>) -> Result<bool> {
        let mut changes = self.watch();
        let (server, id) = self.session(session)?;
        // What the session holds now, not what the list last read of it.
        let (now, mut dedicated) = launch::marks(server.backend(), id).await?;
        if now.as_deref() != issue {
            dedicated = false;
            // The old mark goes before the issue does: whatever stops this
            // half way, or crosses it, the mark never meets its issue again.
            let changed = async {
                launch::dedicate(server.backend(), id, None).await?;
                launch::mark(server.backend(), id, issue).await
            };
            let changed = changed.await;
            server.engine.refresh_facts();
            changed?;
        }
        let listed = async {
            while !self.sessions().iter().any(|s| {
                let facts = s.facts.as_ref().filter(|_| s.id == session);
                facts.is_some_and(|f| f.issue.as_deref() == issue && f.dedicated == dedicated)
            }) {
                // A busy session can miss the ask, so it is asked again.
                server.engine.refresh_facts();
                let changed = timeout(Duration::from_millis(250), changes.changed());
                if let Ok(changed) = changed.await {
                    changed.context("the node is stopping")?;
                }
            }
            anyhow::Ok(dedicated)
        };
        timeout(LISTED_WITHIN, listed)
            .await
            .context("the session's issue did not show up")?
    }

    /// Renames a session by its hub id, on its own server, and answers once
    /// the list has the new name, so a caller can use it straight away.
    pub async fn rename(&self, session: &str, name: &str) -> Result<()> {
        let mut changes = self.watch();
        let (server, id) = self.session(session)?;
        launch::rename(server.backend(), id, name).await?;
        server.engine.fresh().await;
        let listed = async {
            while !self
                .sessions()
                .iter()
                .any(|s| s.id == session && s.name == name)
            {
                if changes.changed().await.is_err() {
                    break;
                }
            }
        };
        timeout(LISTED_WITHIN, listed)
            .await
            .context("the new name did not show up")?;
        Ok(())
    }

    /// Turns tmux's mouse mode on or off on every server this hub follows
    /// (CHROTE's toggle, across its terminal users' sockets), then reads the
    /// sessions' facts again so their mouse badges show the change.
    pub async fn mouse(&self, on: bool) -> Mouse {
        let mut failures = Vec::new();
        for server in &self.servers {
            let set = async {
                server.answers()?;
                launch::mouse(server.backend(), on).await
            };
            if let Err(error) = set.await {
                let whose = match &server.user {
                    Some(user) => format!("{user}'s server"),
                    None => "the service user's server".to_string(),
                };
                failures.push(format!("{whose}: {error:#}"));
            }
        }
        self.refresh_facts();
        Mouse {
            total: self.servers.len(),
            failures,
        }
    }

    /// Someone looks at every server's session list until these are
    /// dropped ([`Engine::look`]).
    pub fn look(&self) -> Vec<ahjo_term::engine::Looking> {
        self.servers.iter().map(|s| s.engine.look()).collect()
    }

    /// A receiver that changes whenever any server's sessions or panes do.
    pub fn watch(&self) -> watch::Receiver<u64> {
        self.generation.subscribe()
    }

    /// Each server's session renames, as (old name, new name), with whose
    /// server it is (`None` for the service user's own).
    pub fn renames(&self) -> Vec<(Option<String>, Renames)> {
        (self.servers.iter())
            .map(|server| (server.user.clone(), server.engine.renames()))
            .collect()
    }

    pub fn refresh_facts(&self) {
        for server in &self.servers {
            server.engine.refresh_facts();
        }
    }

    pub fn subscribe(&self, pane: PaneId) -> Option<PaneStream> {
        let (server, pane) = self.pane(pane)?;
        server.engine.subscribe(pane)
    }

    /// Asks for a pane's history, which its subscribers get among its
    /// updates ([`Engine::history`]).
    pub async fn history(&self, pane: PaneId) -> Result<()> {
        let (server, pane) = self.pane(pane).context("unknown pane")?;
        server.engine.history(pane).await
    }

    /// A pane's visible cells and cursor, once seeded.
    pub fn read_screen(&self, pane: PaneId) -> Option<ahjo_term::Screen> {
        let (server, pane) = self.pane(pane)?;
        server.engine.read_screen(pane)
    }

    /// When Ahjo last typed into the pane, or last finished a send into it.
    pub fn input_at(&self, pane: PaneId) -> Option<std::time::Instant> {
        let (server, pane) = self.pane(pane)?;
        server.engine.input_at(pane)
    }

    pub fn text(&self, pane: PaneId) -> Option<String> {
        let (server, pane) = self.pane(pane)?;
        server.engine.text(pane)
    }

    pub async fn send_input(&self, pane: PaneId, data: Vec<u8>) -> Result<()> {
        let turn = self.typed_turn(pane, &data).await;
        let (server, pane) = self.pane(pane).context("unknown pane")?;
        server.engine.send_input(pane, data).await?;
        if let Some(turn) = turn {
            turn();
        }
        Ok(())
    }

    /// Presses the keys that choose an option of the menu the pane's agent
    /// shows: it goes on, so its last answer is over though no Enter went in.
    pub async fn choose(&self, pane: PaneId, keys: Vec<u8>) -> Result<()> {
        let turn = self.new_turn(pane).await;
        self.send_input(pane, keys).await?;
        if let Some(turn) = turn {
            turn();
        }
        Ok(())
    }

    /// What a client typed into the pane, told to `untaken` with the pane's
    /// id and why if it goes nowhere ([`Engine::type_input`]).
    pub async fn type_input(
        &self,
        pane: PaneId,
        data: Typed,
        untaken: mpsc::UnboundedSender<(PaneId, Untaken)>,
    ) -> Result<()> {
        let turn = match &data {
            Typed::Keys(keys) => self.typed_turn(pane, keys).await,
            Typed::Paste(_) => None,
        };
        let by = Typist { pane, untaken };
        let (server, pane) = self.pane(pane).context("unknown pane")?;
        server.engine.type_input(pane, data, by).await?;
        if let Some(turn) = turn {
            turn();
        }
        Ok(())
    }

    /// Pastes `text` into the pane, then presses Enter if asked; text
    /// longer than the node's threshold goes as a file ([`LongSends`]).
    pub async fn deliver(&self, pane: PaneId, text: String, enter: bool) -> Result<Delivering> {
        self.deliver_as(pane, text, enter, Meets::Open, None).await
    }

    /// As [`Hub::deliver`] with Enter, into the question the pane asks.
    pub async fn answer_question(&self, pane: PaneId, text: String) -> Result<Delivering> {
        self.deliver_as(pane, text, true, Meets::Question, None)
            .await
    }

    /// As [`Hub::answer_question`], with `text` as it is; refused where it is so long
    /// that it would go as a file.
    pub async fn answer_whole(&self, pane: PaneId, text: String) -> Result<Delivering> {
        if let Some(above) = self.long_sends.as_ref().map(LongSends::above)
            && text.len() > above
        {
            bail!("this answer goes in as it is, and more than {above} bytes are not pasted");
        }
        self.deliver_as(pane, text, true, Meets::Question, Some(usize::MAX))
            .await
    }

    /// A brief and its Enter for the harness just launched in the pane, once
    /// it is ready for a paste (#242): never typed into the shell it ran in.
    pub async fn deliver_brief(&self, pane: PaneId, text: String) -> Result<Delivering> {
        let (server, pane) = self.pane(pane).context("unknown pane")?;
        let text = self.pasted(server, text, None).await?;
        (server.engine)
            .deliver_brief(pane, text, ahjo_term::engine::READY_WAIT)
            .await
    }

    /// What is pasted for `text`: itself, or where the file it became is.
    async fn pasted(&self, server: &Server, text: String, above: Option<usize>) -> Result<String> {
        match &self.long_sends {
            Some(long) => {
                let user = server.user.as_deref().unwrap_or("");
                long.pasted(text, user, above).await
            }
            None => Ok(text),
        }
    }

    /// Every delivery, to what `meets` says it finds in the pane;
    /// text longer than `above` bytes (the node's threshold when `None`)
    /// goes as a file. The file is written before the paste is queued, so
    /// the paste keeps its place among the keys that follow it.
    pub async fn deliver_as(
        &self,
        pane: PaneId,
        text: String,
        enter: bool,
        meets: Meets,
        above: Option<usize>,
    ) -> Result<Delivering> {
        let (server, own) = self.pane(pane).context("unknown pane")?;
        let text = self.pasted(server, text, above).await?;
        let turn = match enter {
            true => self.new_turn(pane).await,
            false => None,
        };
        let delivering = match meets {
            Meets::Starting => {
                (server.engine)
                    .deliver_when_ready(own, text, enter, ahjo_term::engine::READY_WAIT)
                    .await
            }
            Meets::Open => server.engine.deliver(own, text, enter).await,
            Meets::Question => server.engine.deliver_answer(own, text).await,
        }?;
        Ok(match turn {
            Some(turn) => delivering.then(turn),
            None => delivering,
        })
    }

    pub async fn claim(&self, pane: PaneId, holder: u64, cols: u16, rows: u16) -> Result<()> {
        let (server, pane) = self.pane(pane).context("unknown pane")?;
        server.engine.claim(pane, holder, cols, rows).await
    }

    pub async fn release(&self, pane: PaneId, holder: u64) -> Result<()> {
        let (server, pane) = self.pane(pane).context("unknown pane")?;
        server.engine.release(pane, holder).await
    }

    pub async fn release_all(&self, holder: u64) {
        for server in &self.servers {
            server.engine.release_all(holder).await;
        }
    }

    /// Changed first panes across every server, at most `limit`. Each look
    /// starts at the next server, so a busy one can't starve the rest.
    pub fn thumbnails(&self, seen: &mut HubSent, limit: usize) -> Vec<Thumbnail> {
        seen.sent.resize_with(self.servers.len(), Sent::default);
        seen.start = (seen.start + 1) % self.servers.len();
        let mut all = Vec::new();
        for i in 0..self.servers.len() {
            let at = (seen.start + i) % self.servers.len();
            let server = &self.servers[at];
            let left = limit - all.len();
            if left == 0 {
                break;
            }
            for mut thumb in server.engine.thumbnails(&mut seen.sent[at], left) {
                if let Some(id) = self.pane_id(server, thumb.pane) {
                    thumb.pane = id;
                    all.push(thumb);
                }
            }
        }
        all
    }

    /// Stops following every server, all at once: one that hangs takes its
    /// time, and holds up none of the others.
    pub async fn stop(&self) {
        futures_util::future::join_all(self.servers.iter().map(|s| s.engine.stop())).await;
    }
}

/// The folder a session was started in, once its server said.
fn launch_folder(session: &SessionInfo) -> Option<String> {
    let folder = &session.facts.as_ref()?.launch_folder;
    (!folder.is_empty()).then(|| folder.clone())
}

impl Drop for Hub {
    fn drop(&mut self) {
        for forwarder in &self.forwarders {
            forwarder.abort();
        }
    }
}

/// What one overview has been sent, per server.
#[derive(Debug, Default)]
pub struct HubSent {
    sent: Vec<Sent>,
    start: usize,
}

/// The active pane of the active window in `list-panes` lines of
/// `#{pane_id} #{window_active} #{pane_active}`.
fn active(listed: &str) -> Option<PaneId> {
    listed.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let pane = parts.next()?.strip_prefix('%')?.parse().ok()?;
        (parts.next()? == "1" && parts.next()? == "1").then_some(pane)
    })
}

/// Whether process `pid` has no child left, as `/proc` lists them.
#[cfg(target_os = "linux")]
fn runs_nothing(pid: &str) -> Option<bool> {
    let pid: u32 = pid.parse().ok()?;
    let children = std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).ok()?;
    Some(children.trim().is_empty())
}

#[cfg(not(target_os = "linux"))]
fn runs_nothing(_: &str) -> Option<bool> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review 13: the first pane was used, so a shell beside the agent got
    /// the prompt and its Enter.
    #[test]
    fn the_active_pane_of_the_active_window_is_chosen() {
        let listed = "%3 0 1\n%4 1 0\n%5 1 1\n%6 0 0\n";
        assert_eq!(active(listed), Some(5));
        assert_eq!(active("%3 0 1\n%4 1 0\n"), None, "none clear: refused");
        assert_eq!(active(""), None);
    }
    use ahjo_term::backend::tmux::Socket;

    #[tokio::test]
    async fn the_first_server_keeps_tmux_ids_and_the_rest_carry_their_own() {
        // Sockets in a directory of its own, where no server runs.
        let dir = std::env::temp_dir().join(format!("ahjo-hub-test-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let server = |user: Option<&str>, name: &str| Server {
            user: user.map(str::to_owned),
            engine: Arc::new(Engine::start(Socket::Path(dir.join(name)))),
        };
        let hub = Hub::new(vec![server(None, "a"), server(Some("alice"), "b")]).unwrap();
        let (own, alice) = (&hub.servers[0], &hub.servers[1]);
        assert_eq!(hub.session_id(own, "$3"), "$3");
        assert_eq!(hub.session_id(alice, "$3"), "$3@alice");
        assert_eq!(hub.pane_id(own, 7), Some(7));
        assert_eq!(hub.pane_id(alice, 7), Some((1 << 24) | 7));
        assert_eq!(hub.pane_id(alice, 1 << 24), None);

        let (found, id) = hub.session("$3@alice").unwrap();
        assert!(std::ptr::eq(found, alice) && id == "$3");
        let (found, id) = hub.session("$3").unwrap();
        assert!(std::ptr::eq(found, own) && id == "$3");
        assert!(hub.session("$3@bob").is_err());
        assert!(hub.session("$3@").is_err());
        let (found, pane) = hub.pane((1 << 24) | 7).unwrap();
        assert!(std::ptr::eq(found, alice) && pane == 7);
        assert!(hub.pane(5 << 24).is_none());
        assert_eq!(hub.users(), ["alice"]);
        hub.stop().await;
        std::fs::remove_dir(dir).unwrap();
    }
}
