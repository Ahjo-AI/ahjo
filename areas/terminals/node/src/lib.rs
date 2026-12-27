//! The terminals area: every session on the tmux servers the node follows
//! (the service user's own and other Unix users'), on the socket, as
//! commands and through [`ahjo_term::Sessions`] for other areas.
//!
//! Its config section, `[terminals]`:
//!
//! ```toml
//! [terminals]
//! socket = "/run/tmux/default"   # the tmux server's socket path, or
//! socket_name = "work"           # its socket name (tmux -L)
//! users = { alice = "/tmp/tmux-1001/default" }  # other users' servers
//! launch = "launch.conf"         # the launcher's file
//! holder = "scratch"             # Windows: a scratch holder by this name
//! bd = "/usr/local/bin/bd"       # what reads the projects' stores; bd on the path
//! send_file_above_kib = 16       # longer text goes into a pane as a file
//! keep_sends_days = 7            # such files older than this go at the next
//! private_workspaces = "~/private-workspaces.json"
//!                                # the shared list of private workspaces;
//!                                # unset, no session is private
//! ```

#[cfg(all(test, unix))]
mod against_tmux;
mod agent;
mod agent_events;
mod channel;
mod commands;
mod flags;
mod frames;
mod hub;
mod launch;
mod launcher;
mod long_sends;
mod place;
mod private;
mod projects;
mod sessions;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use ahjo_node_kit::private::PrivateList;
use ahjo_node_kit::{Area, BoxFuture, Built, Channel, Client, Command, Listing, Setup};
use ahjo_term::backend::tmux::Socket;
use ahjo_term::{Engine, Sessions};
use anyhow::{Context, Result, bail};
use axum::Router;
use serde::Deserialize;

pub use agent::AgentTimings;
use agent_events::hooks::{self, Hooks};
pub use ahjo_term::engine::EngineTimings;
use commands::Ctx;
use hub::{Hub, Server};
use launcher::Launcher;

/// The area's name and config section.
pub const NAME: &str = "terminals";

/// How `bin/ahjo` lists the area.
pub const LISTING: Listing = Listing {
    name: NAME,
    kinds: ahjo_terminals_contract::KINDS,
    commands: ahjo_terminals_contract::commands::NAMES,
    build: &build,
};

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Section {
    /// The tmux server's socket path (`-S`).
    socket: Option<PathBuf>,
    /// Or its socket name (`-L`).
    socket_name: Option<String>,
    /// Other Unix users' tmux servers: `name = socket path`.
    users: BTreeMap<String, PathBuf>,
    /// The launcher's file; `launch.conf` in the config folder if absent.
    launch: Option<PathBuf>,
    /// On Windows, a scratch session holder by this name instead of the
    /// user's own.
    holder: Option<String>,
    /// The program that reads the projects' Beads stores; `bd` on the path
    /// if absent.
    bd: Option<String>,
    /// Text longer than this many KiB is written to a file in the node's
    /// `sends` folder and its path pasted instead ([`long_sends`]); 16 if
    /// absent. The app's Send passes its own.
    send_file_above_kib: Option<u32>,
    /// A long send's file older than this many days is removed when the
    /// next one is written; 7 if absent.
    keep_sends_days: Option<u32>,
    /// The shared list of private workspaces, whose sessions the list
    /// marks private ([`private`]); absent, no session is private.
    private_workspaces: Option<PathBuf>,
}

struct Terminals {
    ctx: Arc<Ctx>,
}

/// The area's waits that a test may want shorter than a person needs; a
/// node's are the defaults.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timings {
    pub engine: EngineTimings,
    pub agent: AgentTimings,
}

/// Builds the area from `[terminals]`, and provides the node's
/// [`ahjo_term::Sessions`].
pub fn build(setup: &Setup) -> Result<Built> {
    build_timed(setup, Timings::default())
}

/// [`build`] with waits of the caller's: a test lists the area with a
/// `build` of its own that calls this.
pub fn build_timed(setup: &Setup, timings: Timings) -> Result<Built> {
    let section: Section = setup.config.section(NAME)?;
    if section.socket.is_some() && section.socket_name.is_some() {
        bail!("{NAME}: give socket or socket_name, not both");
    }
    if section.send_file_above_kib == Some(0) {
        bail!("{NAME}.send_file_above_kib: at least 1");
    }
    if section.keep_sends_days == Some(0) {
        bail!("{NAME}.keep_sends_days: at least 1");
    }
    for name in section.users.keys() {
        launch::check_user(name).with_context(|| format!("{NAME}.users"))?;
    }
    let launch_path = match &section.launch {
        Some(path) => setup.config.path(path),
        None => setup.dir.join("launch.conf"),
    };
    let launcher = Arc::new(Launcher::load(launch_path)?);
    let hub = Hub::new(servers(&section, setup, timings.engine)?)?;
    let hooks = std::env::current_exe()
        .context("finding this binary")
        .and_then(|exe| {
            Hooks::new(
                &exe,
                setup.address,
                setup.dir.join("agent-hooks"),
                hooks::codex_config().context("no home folder for Codex's config")?,
            )
        })
        .map_err(|error| format!("{error:#}"));
    if let Err(error) = &hooks {
        eprintln!("ahjo: launches run without completion hooks: {error}");
    }
    let long_sends = long_sends::LongSends::new(
        setup.dir.join("sends"),
        hub.users(),
        (section.send_file_above_kib).unwrap_or(ahjo_terminals_contract::SEND_FILE_ABOVE_KIB),
        (section.keep_sends_days).unwrap_or(long_sends::KEEP_SENDS_DAYS),
    );
    let projects = Arc::new(projects::Projects::new(
        launcher.clone(),
        section.bd.clone().unwrap_or_else(|| "bd".into()),
        setup.home.clone(),
    ));
    let hub = hub
        .with_hooks(hooks)
        .with_home(setup.home.clone())
        .with_long_sends(long_sends)
        .with_projects(projects.clone());
    // No list named, no session is private.
    let hub = Arc::new(match &section.private_workspaces {
        Some(path) => hub.with_private(private::PrivateWorkspaces::new(PrivateList {
            list: Some(setup.config.path(path)),
            home: setup.home.clone(),
        })),
        None => hub,
    });
    agent_events::asking::follow(&hub);
    setup
        .provided
        .provide::<dyn Sessions>(Arc::new(sessions::Provided {
            hub: hub.clone(),
            launcher: launcher.clone(),
        }))?;
    let (node, files) = (setup.node.id.clone(), setup.commands.clone());
    Built::then(move |provided| {
        Ok(Arc::new(Terminals {
            ctx: Arc::new(Ctx {
                node,
                hub,
                projects,
                flags: Arc::new(flags::Catalogue::new(launcher.clone())),
                launcher,
                timings,
                files,
                // None while Issues is off.
                issues: provided.get::<dyn ahjo_issue_contract::Resolver>().ok(),
            }),
        }))
    })
}

/// The servers `[terminals]` names, the service user's own first.
fn servers(section: &Section, setup: &Setup, timings: EngineTimings) -> Result<Vec<Server>> {
    let socket = match (&section.socket, &section.socket_name) {
        (Some(path), _) => Socket::Path(setup.config.path(path)),
        (None, Some(name)) => Socket::Name(name.clone()),
        (None, None) => Socket::Default,
    };
    if cfg!(windows) {
        if !section.users.is_empty() || !matches!(socket, Socket::Default) {
            bail!("{NAME}: tmux sockets and users are unavailable on Windows");
        }
        return Ok(vec![Server {
            user: None,
            engine: Arc::new(own_engine(section.holder.as_deref())?),
        }]);
    }
    if section.holder.is_some() {
        bail!("{NAME}: a holder is only for Windows");
    }
    let users = section
        .users
        .iter()
        .map(|(user, path)| (Some(user.clone()), Socket::Path(setup.config.path(path))));
    Ok(std::iter::once((None, socket))
        .chain(users)
        .map(|(user, socket)| Server {
            user,
            engine: Arc::new(Engine::start_lazy_timed(socket, timings)),
        })
        .collect())
}

#[cfg(windows)]
fn own_engine(holder: Option<&str>) -> Result<Engine> {
    use ahjo_term::backend::holder::Holder;
    let holder = match holder {
        Some(name) => Holder::scratch(name)?,
        None => Holder::for_user()?,
    };
    Ok(Engine::start(holder))
}

#[cfg(not(windows))]
fn own_engine(_holder: Option<&str>) -> Result<Engine> {
    Ok(Engine::start(Socket::Default))
}

impl Area for Terminals {
    fn routes(&self) -> Router {
        agent_events::routes(self.ctx.hub.clone())
    }

    fn commands(&self) -> Vec<Command> {
        commands::commands(&self.ctx)
    }

    fn channel(&self, client: Client) -> Option<Box<dyn Channel>> {
        let (hub, launcher) = (self.ctx.hub.clone(), self.ctx.launcher.clone());
        Some(Box::new(channel::Terminal::new(client, hub, launcher)))
    }

    fn stop(&self) -> BoxFuture<'_, ()> {
        Box::pin(self.ctx.hub.stop())
    }
}
