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
mod bounded;
pub mod followers;
mod hello;
mod socket;
pub(crate) mod trust;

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
pub(crate) use hello::hello;
pub use trust::Trust;

use crate::closed::Closed;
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
pub(crate) struct Shared {
    pub(crate) node: Identity,
    pub(crate) off: Vec<&'static str>,
    pub(crate) closed: Vec<Closed>,
    /// Each built area, with how it is listed.
    pub(crate) areas: BuiltAreas,
    /// View control's side of every connection; a product's server has none.
    pub(crate) views: Option<Arc<Views>>,
    pub(crate) liveness: Liveness,
    /// Kept here for the areas' own handles ([`crate::Commands`]), which do
    /// not keep it.
    pub(crate) _mcp: Arc<Mcp>,
}

pub(crate) type BuiltAreas = Vec<(Listing, Arc<dyn Area>)>;

impl Shared {
    /// Every area's routes, the commands' and `/ws`: what Swarm's node and a
    /// product's server both answer.
    pub(crate) fn routes(self: &Arc<Self>, mcp: &Arc<Mcp>) -> Router {
        let mut routes = Router::new()
            .route("/ws", get(upgrade))
            .route("/api/version", get(version))
            .with_state(self.clone())
            .merge(mcp.clone().routes());
        for (_, area) in &self.areas {
            routes = routes.merge(area.routes());
        }
        routes
    }

    /// Tells each area that it is to stop soon.
    pub(crate) fn areas_stopping(&self) {
        for (_, area) in &self.areas {
            area.stopping();
        }
    }

    /// Stops each area.
    pub(crate) async fn stop_areas(&self) {
        for (_, area) in &self.areas {
            area.stop().await;
        }
    }
}

/// Routes answering on one listener until stopped.
pub(crate) struct Serving {
    stop: oneshot::Sender<()>,
    task: JoinHandle<std::io::Result<()>>,
}

impl Serving {
    pub(crate) fn start(listener: TcpListener, routes: Router) -> Serving {
        let (stop, stopped) = oneshot::channel::<()>();
        let task = tokio::spawn(
            axum::serve(
                listener,
                routes.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(async {
                let _ = stopped.await;
            })
            .into_future(),
        );
        Serving { stop, task }
    }

    /// Answers nothing new, and waits a moment for the requests under way.
    /// Those that take longer, and open sockets, go on: each connection is a
    /// task of its own.
    pub(crate) async fn stop(self) -> Result<()> {
        let _ = self.stop.send(());
        if let Ok(served) = tokio::time::timeout(Duration::from_secs(2), self.task).await {
            served.context("serving")?.context("serving")?;
        }
        Ok(())
    }
}

/// A node serving until stopped.
pub struct Running {
    pub address: SocketAddr,
    pub node: Identity,
    /// What its areas provide one another.
    pub provided: Provided,
    shared: Arc<Shared>,
    events: Arc<Log>,
    serving: Serving,
    /// The connectors' door, if `[node] connectors` opens one.
    pub connectors: Option<SocketAddr>,
    connectors_serving: Option<Serving>,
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
    let home = home.or_else(crate::config::home);
    let apps_dir = match &section.apps {
        Some(dir) => Some(config.path(dir)),
        None => apps::in_data_home(
            std::env::var_os("XDG_DATA_HOME").as_deref(),
            home.as_deref(),
        ),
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
        home,
        apps: apps_dir.clone(),
        config,
        address,
        events: events.clone(),
        provided: Provided::default(),
        commands: Commands::default(),
    };
    let (built, off, closed) = build(&setup, areas).await?;
    let own = Arc::new(Own {
        config: setup.config.clone(),
        areas: names.clone(),
        built: built.clone(),
        closed: closed.clone(),
        node: node.id.clone(),
        views: Arc::default(),
        dir: dir.clone(),
    });
    let mut groups = groups(&built)?;
    groups.push(Group {
        name: mcp::NODE,
        commands: own::commands(&own),
        upstream: None,
        hint: None,
    });
    let here = format!("{} · {}", node.device, node.environment.name());
    events.record(
        events::NODE,
        false,
        format!("Ahjo {} started on {here}", crate::VERSION),
    );
    let mcp = Arc::new(
        Mcp::new(
            mcp::Server::Node,
            node.id.clone(),
            groups,
            off.clone(),
            &closed,
            sets,
            &told,
        )
        .configured(&setup.config, &section, &names)?
        .door(match &connectors {
            Some((_, notify)) => Some(
                crate::mcp::Door::open(&dir, node.id.as_str(), notify.clone()).with_context(
                    || format!("opening the connectors' door's record in {}", dir.display()),
                )?,
            ),
            None => None,
        }),
    );
    fill(&setup, &mcp, areas, &off);
    let shared = Arc::new(Shared {
        node: node.clone(),
        off,
        closed,
        areas: built,
        views: Some(own.views.clone()),
        liveness,
        _mcp: mcp.clone(),
    });
    let trust = Arc::new(Trust::local(section.names));
    let named: Arc<str> = mcp::Server::Node.name().into();
    let app = Router::new()
        .route("/api/health", get(health))
        .route("/api/versions", get(versions))
        .with_state(shared.clone())
        .merge(apps::routes(apps_dir, section.desk.clone()))
        .merge(followers::routes(dir.clone()))
        .merge(shared.routes(&mcp))
        .layer(middleware::from_fn_with_state(
            node.id.clone(),
            addressed::guard,
        ))
        .layer(middleware::from_fn_with_state(named, crate::product::meant))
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
    let serving = Serving::start(listener, app);
    let (mut connectors, mut connectors_serving) = (None, None);
    if let Some((listener, routes)) = door {
        let at = listener.local_addr()?;
        eprintln!("ahjo: connectors' door serving the tool sets on http://{at}");
        connectors = Some(at);
        connectors_serving = Some(Serving::start(listener, routes));
    }
    Ok(Running {
        address,
        node,
        provided: setup.provided.clone(),
        shared,
        events,
        serving,
        connectors,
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
        self.shared.areas_stopping();
        let door = async {
            if let Some(serving) = self.connectors_serving {
                let _ = serving.stop().await;
            }
        };
        let (served, ()) = tokio::join!(self.serving.stop(), door);
        served?;
        self.shared.stop_areas().await;
        Ok(())
    }

    /// The areas that were not built because their section turned them off.
    pub fn off(&self) -> &[&'static str] {
        &self.shared.off
    }
}

/// How long the start waits before each further try of the areas that failed
/// with an error that passes: one wait for all of them.
const TRIED_AGAIN_AFTER: [Duration; 3] = [
    Duration::from_millis(250),
    Duration::from_millis(500),
    Duration::from_millis(750),
];

/// Builds the areas the config leaves on, and names those it turns off and
/// those that closed ([`crate::closed`]). Each area is built and fills what
/// it provides, then those that read what others provide finish: the list's
/// order does not matter. Areas that failed with an error that passes are
/// then tried again together, both steps anew; they provide nothing, so the
/// others are whole without them.
pub(crate) async fn build(
    setup: &Setup,
    areas: &[Listing],
) -> Result<(BuiltAreas, Vec<&'static str>, Vec<Closed>)> {
    let closes = |listed: &Listing, error: anyhow::Error| {
        Closed::by(&error, listed, &setup.dir)
            .ok_or_else(|| error.context(format!("starting {}", listed.name)))
    };
    let mut started = Vec::new();
    let mut off = Vec::new();
    let mut failed = Vec::new();
    for &listed in areas {
        if !setup.config.enabled(listed.name)? {
            off.push(listed.name);
            continue;
        }
        match (listed.build)(setup) {
            Ok(area) => started.push((listed, area)),
            Err(error) => failed.push((listed, closes(&listed, error)?)),
        }
    }
    setup.provided.seal();
    let mut built = Vec::new();
    for (listed, area) in started {
        match finish(setup, area) {
            Ok(area) => built.push((listed, area)),
            Err(error) => failed.push((listed, closes(&listed, error)?)),
        }
    }
    for wait in TRIED_AGAIN_AFTER {
        let (again, stay): (Vec<_>, Vec<_>) =
            (failed.into_iter()).partition(|(_, closed)| closed.said.passes);
        failed = stay;
        if again.is_empty() {
            break;
        }
        for (_, closed) in &again {
            eprintln!(
                "ahjo: the area {} is tried again in {} ms. {}.",
                closed.area,
                wait.as_millis(),
                closed.said.why
            );
        }
        tokio::time::sleep(wait).await;
        for (listed, _) in again {
            match (listed.build)(setup).and_then(|area| finish(setup, area)) {
                Ok(area) => {
                    eprintln!("ahjo: the area {} opened when tried again.", listed.name);
                    built.push((listed, area));
                }
                Err(error) => failed.push((listed, closes(&listed, error)?)),
            }
        }
    }
    // One that opened late stands where the list has it.
    built.sort_by_key(|(listed, _)| areas.iter().position(|area| area.name == listed.name));
    let closed: Vec<Closed> = failed.into_iter().map(|(_, closed)| closed).collect();
    for area in &closed {
        eprintln!("ahjo: the area {} is closed. {}", area.area, area.said);
        (setup.events).record(area.area, true, area.said.to_string());
    }
    Ok((built, off, closed))
}

/// The second step of building an area, for one that has it.
fn finish(setup: &Setup, area: Built) -> anyhow::Result<Arc<dyn Area>> {
    match area {
        Built::Now(area) => Ok(area),
        Built::Then(finish) => finish(&setup.provided),
    }
}

/// Lets areas run one another's commands through the same calls, once every
/// command is known.
pub(crate) fn fill(setup: &Setup, mcp: &Arc<Mcp>, areas: &[Listing], off: &[&'static str]) {
    let turned_off = areas.iter().filter(|listed| off.contains(&listed.name));
    setup.commands.fill(
        mcp,
        turned_off
            .flat_map(|listed| listed.commands.iter().map(|&name| (name, listed.name)))
            .collect(),
    );
}

/// Every built area's commands, one MCP server each, refusing an area whose
/// commands are not those it lists.
pub(crate) fn groups(areas: &[(Listing, Arc<dyn Area>)]) -> Result<Vec<Group>, Error> {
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
            hint: area.hint(),
        });
    }
    Ok(all)
}

/// `GET /api/health`: this node answers, saying what it is, which areas it
/// turned off, which it closed and why, and its process id, by which an installer tells its own unit's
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
        "closed": crate::closed::said(&shared.closed),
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
#[derive(Debug)]
pub struct Failure(pub StatusCode, pub Error);

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let body = serde_json::json!({ "error": self.1 });
        (self.0, axum::Json(body)).into_response()
    }
}

/// Waits until this process is asked to stop: Ctrl-C or SIGTERM.
pub async fn stopped() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate()).expect("SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}
