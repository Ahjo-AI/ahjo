//! Serving a node: its areas, built from the config, behind the trust check
//! and the refusal of requests for other nodes, with the node's own
//! `/api/health`, `/api/version`, `/ws` and `/mcp`, the apps
//! it hands out ([`apps`]), and its own commands ([`crate::own`]).
//! Areas are checked before anything is served: two that share a name, a
//! frame kind or a command refuse to start, naming both
//! ([`crate::listing::check`]), as does one whose commands are not those it
//! lists.

mod addressed;
pub mod apps;
mod authority;
mod hello;
mod socket;
mod trust;

use std::future::IntoFuture;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use ahjo_core::{Error, PROTOCOL};
use anyhow::{Context, Result};
use axum::Router;
use axum::extract::State;
use axum::extract::ws::WebSocketUpgrade;
use axum::http::StatusCode;
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

pub(crate) use addressed::elsewhere;
pub use hello::hello;
pub use trust::Trust;

use crate::config::{Config, NodeSection};
use crate::events::{self, Log};
use crate::identity::Identity;
use crate::mcp::{self, Commands, Group, Mcp};
use crate::own::{self, Own};
use crate::view::Views;
use crate::{Area, Built, Listing, Provided, Setup, address, listing};

/// How a node is started.
pub struct Options {
    /// The node's config folder: its id and recorded address live there.
    pub dir: PathBuf,
    pub config: Config,
    /// Overrides `[node] listen`.
    pub listen: Option<String>,
    /// The folder `~` names for the node's areas; the user's own (`HOME`,
    /// on Windows `USERPROFILE`) if none. A test's node has one of the
    /// test's own.
    pub home: Option<PathBuf>,
    /// How often a connection is pinged and how long a silent client is
    /// kept.
    pub liveness: Liveness,
}

/// How often a connection is pinged, and how long its client may stay
/// silent before it is taken for gone.
#[derive(Clone, Copy, Debug)]
pub struct Liveness {
    /// How long a connection may go without a ping from the node: one is
    /// sent each time this passes.
    pub ping_every: Duration,
    /// How long the client may say nothing, not even a pong, before the
    /// node closes its connection.
    pub silent_for: Duration,
}

impl Default for Liveness {
    fn default() -> Self {
        Liveness {
            ping_every: Duration::from_secs(15),
            silent_for: Duration::from_secs(45),
        }
    }
}

/// What every connection and request shares.
struct Shared {
    node: Identity,
    off: Vec<&'static str>,
    /// Each built area, with how it is listed.
    areas: Vec<(Listing, Arc<dyn Area>)>,
    /// View control's side of every connection.
    views: Arc<Views>,
    liveness: Liveness,
    /// Kept here for the areas' own handles ([`crate::Commands`]), which do
    /// not keep it.
    _mcp: Arc<Mcp>,
}

/// A node serving until stopped.
pub struct Running {
    pub address: SocketAddr,
    pub node: Identity,
    /// What its areas provide one another.
    pub provided: Provided,
    shared: Arc<Shared>,
    events: Arc<Log>,
    stop: oneshot::Sender<()>,
    serving: JoinHandle<std::io::Result<()>>,
    /// The connectors' door, if `[node] connectors` opens one.
    pub connectors: Option<SocketAddr>,
    connectors_stop: Option<oneshot::Sender<()>>,
    connectors_serving: Option<JoinHandle<std::io::Result<()>>>,
    _recorded: address::Recorded,
}

/// Builds the areas `config` leaves on, in `areas`' order, checks them and
/// serves them.
pub async fn start(options: Options, areas: &[Listing]) -> Result<Running> {
    start_with(options, areas, &[]).await
}

/// As [`start`], serving also the tool sets `sets` ([`mcp::ToolSet`]),
/// each at `/mcp/<name>`.
pub async fn start_with(
    options: Options,
    areas: &[Listing],
    sets: &[mcp::ToolSet],
) -> Result<Running> {
    start_with_config_commit(options, areas, sets, || Ok(())).await
}

/// Builds the node, commits a staged configuration change, then serves.
pub async fn start_with_config_commit(
    options: Options,
    areas: &[Listing],
    sets: &[mcp::ToolSet],
    commit: impl FnOnce() -> Result<(), Error>,
) -> Result<Running> {
    let Options {
        dir,
        config,
        listen,
        home,
        liveness,
    } = options;
    listing::check(areas)?;
    mcp::check(sets, areas)?;
    let names: Vec<&str> = areas.iter().map(|area| area.name).collect();
    config.known(&names)?;
    let section = config.node()?;
    let node = Identity::load(&dir, section.device.clone())?;
    let listen = match listen {
        Some(listen) => listen,
        None => section.address(node.environment)?,
    };
    let listener = TcpListener::bind(&listen)
        .await
        .with_context(|| format!("listening on {listen}"))?;
    let connectors = match &section.connectors {
        Some(door) => Some((
            TcpListener::bind(&door.listen)
                .await
                .with_context(|| format!("listening for connectors on {}", door.listen))?,
            door.notify_command.as_ref().map(|p| config.path(p)),
        )),
        None => None,
    };
    let address = listener.local_addr()?;
    let events = Arc::new(Log::default());
    let apps_dir = match &section.apps {
        Some(dir) => Some(config.path(dir)),
        None => std::env::current_exe()
            .ok()
            .and_then(|exe| apps::beside(&exe)),
    };
    // What the tool sets' instructions read: the node's section, its paths
    // as the file means them.
    let told = NodeSection {
        brief: section.brief.as_ref().map(|p| config.path(p)),
        ..section.clone()
    };
    let setup = Setup {
        node: node.clone(),
        dir: dir.clone(),
        home: home.or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(PathBuf::from)
        }),
        apps: apps_dir.clone(),
        config,
        address,
        events: events.clone(),
        provided: Provided::default(),
        commands: Commands::default(),
    };
    // Each area is built and fills what it provides, then those that read
    // what others provide finish: the list's order does not matter.
    let mut started = Vec::new();
    let mut off = Vec::new();
    for &listed in areas {
        if !setup.config.enabled(listed.name)? {
            off.push(listed.name);
            continue;
        }
        let name = listed.name;
        started.push((
            listed,
            (listed.build)(&setup).with_context(|| format!("starting {name}"))?,
        ));
    }
    setup.provided.seal();
    let mut built = Vec::new();
    for (listed, area) in started {
        let area = match area {
            Built::Now(area) => area,
            Built::Then(finish) => {
                finish(&setup.provided).with_context(|| format!("starting {}", listed.name))?
            }
        };
        built.push((listed, area));
    }
    let own = Arc::new(Own {
        config: setup.config.clone(),
        areas: names.clone(),
        node: node.id.clone(),
        views: Arc::default(),
    });
    let mut groups = groups(&built)?;
    groups.push(Group {
        name: mcp::NODE,
        commands: own::commands(&own),
        upstream: None,
    });
    let here = format!("{} · {}", node.device, node.environment.name());
    events.record(
        events::NODE,
        false,
        format!("Ahjo {} started on {here}", crate::VERSION),
    );
    let mcp = Arc::new(
        Mcp::new(node.id.clone(), groups, off.clone(), sets, &told).door(match &connectors {
            Some((_, notify)) => Some(
                crate::mcp::Door::open(&dir, node.id.as_str(), notify.clone()).with_context(
                    || format!("opening the connectors' door's record in {}", dir.display()),
                )?,
            ),
            None => None,
        }),
    );
    // Areas run one another's commands through the same calls, filled now
    // that every command is known.
    setup.commands.fill(
        &mcp,
        areas
            .iter()
            .filter(|listed| off.contains(&listed.name))
            .flat_map(|listed| {
                listed
                    .commands
                    .iter()
                    .map(|&command| (command, listed.name))
            })
            .collect(),
    );
    let shared = Arc::new(Shared {
        node: node.clone(),
        off,
        areas: built,
        views: own.views.clone(),
        liveness,
        _mcp: mcp.clone(),
    });
    let trust = Arc::new(Trust::local(section.names));
    let mut app = Router::new()
        .route("/ws", get(upgrade))
        .route("/api/health", get(health))
        .route("/api/version", get(version))
        .route("/api/versions", get(versions))
        .with_state(shared.clone())
        .merge(apps::routes(apps_dir, section.desk.clone()))
        .merge(mcp.clone().routes());
    for (_, area) in &shared.areas {
        app = app.merge(area.routes());
    }
    let app = app
        .layer(middleware::from_fn_with_state(
            node.id.clone(),
            addressed::guard,
        ))
        .layer(middleware::from_fn_with_state(trust.clone(), trust::guard));
    let door = connectors.map(|(listener, _)| {
        let routes = mcp
            .clone()
            .connector_routes()
            .layer(middleware::from_fn_with_state(
                node.id.clone(),
                addressed::guard,
            ))
            .layer(middleware::from_fn_with_state(trust.clone(), trust::guard));
        (listener, routes)
    });
    let recorded = address::record(&dir, address)?;
    commit()?;
    eprintln!(
        "ahjo: node {} ({}, {}) serving http://{address}",
        node.id,
        node.device,
        node.environment.name(),
    );
    let (stop, stopped) = oneshot::channel::<()>();
    let serving = tokio::spawn(
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async {
            let _ = stopped.await;
        })
        .into_future(),
    );
    let (mut connectors, mut connectors_stop, mut connectors_serving) = (None, None, None);
    if let Some((listener, routes)) = door {
        let at = listener.local_addr()?;
        eprintln!("ahjo: connectors' door serving the tool sets on http://{at}");
        let (stop, stopped) = oneshot::channel::<()>();
        connectors = Some(at);
        connectors_stop = Some(stop);
        connectors_serving = Some(tokio::spawn(
            axum::serve(
                listener,
                routes.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(async {
                let _ = stopped.await;
            })
            .into_future(),
        ));
    }
    Ok(Running {
        address,
        node,
        provided: setup.provided.clone(),
        shared,
        events,
        stop,
        serving,
        connectors,
        connectors_stop,
        connectors_serving,
        _recorded: recorded,
    })
}

impl Running {
    /// Stops serving, then stops each area. Clients still connected are
    /// cut off; an area's channel gives back what the client held.
    pub async fn stop(self) -> Result<()> {
        let here = format!("{} · {}", self.node.device, self.node.environment.name());
        self.events
            .record(events::NODE, false, format!("Ahjo stopping on {here}"));
        let _ = self.stop.send(());
        if let Some(stop) = self.connectors_stop {
            let _ = stop.send(());
        }
        if let Some(serving) = self.connectors_serving {
            let _ = tokio::time::timeout(Duration::from_secs(2), serving).await;
        }
        // Open sockets keep a graceful shutdown waiting; they are dropped
        // with the task.
        let served = tokio::time::timeout(Duration::from_secs(2), self.serving).await;
        if let Ok(served) = served {
            served.context("serving")?.context("serving")?;
        }
        for (_, area) in &self.shared.areas {
            area.stop().await;
        }
        Ok(())
    }

    /// The areas that were not built because their section turned them off.
    pub fn off(&self) -> &[&'static str] {
        &self.shared.off
    }
}

/// Every built area's commands, one MCP server each, refusing an area whose
/// commands are not those it lists.
fn groups(areas: &[(Listing, Arc<dyn Area>)]) -> Result<Vec<Group>, Error> {
    let mut all = Vec::new();
    for (listed, area) in areas {
        let commands = area.commands();
        let mut have: Vec<&str> = commands.iter().map(|c| c.name).collect();
        let mut listed_names = listed.commands.to_vec();
        have.sort();
        listed_names.sort();
        if have != listed_names {
            return Err(Error::new(
                "commands_unlisted",
                format!(
                    "area {} lists the commands {} but has {}",
                    listed.name,
                    listed_names.join(", "),
                    have.join(", ")
                ),
            ));
        }
        all.push(Group {
            name: listed.name,
            commands,
            upstream: area.upstream(),
        });
    }
    Ok(all)
}

/// `GET /api/health`: this node answers, saying what it is, which areas it
/// turned off and its process id, by which an installer tells its own unit's
/// node from another on the port. Installers and clients read it.
async fn health(State(shared): State<Arc<Shared>>) -> Response {
    axum::Json(serde_json::json!({
        "status": "ok",
        "version": crate::VERSION,
        "protocol": PROTOCOL,
        "node": shared.node.id,
        "device": shared.node.device,
        "environment": shared.node.environment.name(),
        "off": shared.off,
        "pid": std::process::id(),
        "timestamp": jiff::Timestamp::now().strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
    }))
    .into_response()
}

/// `GET /api/version`, as CHROTE's.
async fn version() -> Response {
    axum::Json(serde_json::json!({ "version": crate::VERSION })).into_response()
}

/// `GET /api/versions`: the versions this build reaches, with their notes
/// (`version_list`), for an app to show what moved.
async fn versions() -> Response {
    axum::Json(crate::own::listed()).into_response()
}

async fn upgrade(ws: WebSocketUpgrade, State(shared): State<Arc<Shared>>) -> Response {
    ws.on_upgrade(move |socket| socket::connection(socket, shared))
}

/// An HTTP route's failure: its status, and the error as
/// `{"error":{"code","message"}}`.
pub struct Failure(pub StatusCode, pub Error);

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let body = serde_json::json!({ "error": self.1 });
        (self.0, axum::Json(body)).into_response()
    }
}
