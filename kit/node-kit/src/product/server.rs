//! Serving one instance of a product.

use std::fs::{File, TryLockError};
use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ahjo_core::{Error, PROTOCOL};
use anyhow::{Context, Result};
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Json, Router};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

use super::chats::{self, Chats};
use super::{Instance, Product, SECTION, SERVER};
use crate::config::NodeSection;
use crate::connection;
use crate::events::{self, Log};
use crate::identity::Identity;
use crate::mcp::{self, Commands, Group, Mcp};
use crate::serve::trust::guard;
use crate::serve::{self, Liveness, Serving, Shared, Trust};
use crate::{Failure, Listing, Provided, Setup, address, listing};

/// The file in an instance's data folder its server holds while it runs.
const LOCK: &str = "lock";

/// An instance's server, serving until stopped.
pub struct Server {
    pub address: SocketAddr,
    /// Where chats are answered ([`chats`]), when its file opens that door.
    pub connectors: Option<SocketAddr>,
    chats: Option<Arc<Chats>>,
    shared: Arc<Shared>,
    serving: Serving,
    connectors_serving: Option<Serving>,
    recorded: address::Recorded,
    lock: File,
    /// Ends once no connection or request is left: each holds the sender,
    /// through the routes.
    drained: oneshot::Receiver<()>,
}

/// How long [`Server::stop`] waits for requests under way.
const DRAIN: Duration = Duration::from_secs(3);

/// Takes the instance's data folder, builds the areas its file leaves on
/// and serves them. Refused as `data_in_use` while another server has the
/// folder.
pub async fn serve(instance: &Instance, areas: &[Listing]) -> Result<Server> {
    listing::check(areas)?;
    let names: Vec<&str> = areas.iter().map(|area| area.name).collect();
    anyhow::ensure!(
        !names.contains(&SECTION),
        "an area is named {SECTION}, which is the server's own section"
    );
    anyhow::ensure!(
        !names.contains(&connection::GROUP),
        "an area is named {}, which is the server's connections",
        connection::GROUP
    );
    anyhow::ensure!(
        !names.contains(&mcp::AGENT) && !names.contains(&mcp::READ),
        "an area is named {} or {}, which are the tools for agents",
        mcp::AGENT,
        mcp::READ
    );
    anyhow::ensure!(
        !names.contains(&chats::GROUP),
        "an area is named {}, which is the server's connectors",
        chats::GROUP
    );
    instance.config.known(&names)?;
    let here = instance.here()?;
    let lock = take(instance.product, &here.data)?;
    let listener = TcpListener::bind(here.listen)
        .await
        .with_context(|| format!("listening on {}", here.listen))?;
    let address = listener.local_addr()?;
    let door = match here.connectors {
        Some(at) => Some(
            (TcpListener::bind(at).await)
                .with_context(|| format!("listening for chats on {at}"))?,
        ),
        None => None,
    };
    let node = Identity::load(&here.data, None)?;
    let setup = Setup {
        node: node.clone(),
        dir: here.data.clone(),
        home: crate::config::home(),
        apps: None,
        config: instance.config.clone(),
        address,
        events: Arc::new(Log::default()),
        provided: Provided::default(),
        commands: Commands::default(),
    };
    let (built, off, closed) = serve::build(&setup, areas).await?;
    let offered = || built.iter().filter_map(|(_, area)| area.agent_tools());
    let reading = offered().map(|mut area| {
        // An agent that answers a question from these is not to ask another.
        (area.tools).retain(|tool| tool.effect.reads() && !tool.open_world);
        area
    });
    let (offered, reading): (Vec<_>, _) = (offered().collect(), reading.collect());
    let chats = match instance.product.door {
        true => Some(Chats::open(
            instance.product,
            &instance.name,
            node.id.clone(),
            &here.data,
            offered.clone(),
        )?),
        false => None,
    };
    // Its own commands, beside its areas': its connections to the
    // products it uses.
    let mut groups = serve::groups(&built)?;
    groups.push(Group {
        name: connection::GROUP,
        commands: connection::commands(
            instance.product.title,
            here.data.clone(),
            instance.product.uses,
        ),
        upstream: None,
        hint: None,
    });
    let mcp = Mcp::new(
        mcp::Server::Product {
            product: instance.product,
            instance: instance.name.clone(),
        },
        node.id.clone(),
        groups,
        off.clone(),
        &closed,
        &[],
        &NodeSection::default(),
    )
    .untooled(chats.iter().flat_map(|chats| chats.commands()).collect());
    let mcp = Arc::new(mcp.offer(mcp::AGENT, offered)?.offer(mcp::READ, reading)?);
    serve::fill(&setup, &mcp, areas, &off);
    let shared = Arc::new(Shared {
        node,
        off,
        closed,
        areas: built,
        views: None,
        liveness: Liveness::default(),
        _mcp: mcp.clone(),
    });
    let label: Arc<str> = instance.label().into();
    let trust = Arc::new(Trust::only(&here.hosts)?);
    let (under_way, drained) = oneshot::channel::<()>();
    let under_way = Arc::new(under_way);
    let connectors = door.as_ref().map(TcpListener::local_addr).transpose()?;
    let connectors_serving = match (&chats, door, connectors) {
        (Some(chats), Some(door), Some(at)) => {
            let routes = chats
                .routes(at)
                .layer(middleware::from_fn_with_state(trust.clone(), guard))
                .layer(Extension(under_way.clone()));
            Some(Serving::bounded(
                door,
                routes,
                chats::MOST_CONNECTIONS,
                chats::COMES_WITHIN,
            ))
        }
        _ => None,
    };
    let routes = Router::new()
        .route("/api/health", get(health))
        .with_state(Arc::new(Health {
            shared: shared.clone(),
            chats: chats.clone(),
            product: instance.product,
            instance: instance.name.clone(),
        }))
        .merge(shared.routes(&mcp))
        .layer(middleware::from_fn_with_state(label.clone(), meant))
        .layer(middleware::from_fn_with_state(trust, guard))
        .layer(Extension(under_way));
    let version = instance.product.release.version;
    let recorded = address::record(&here.data, address)?;
    setup.events.record(
        events::NODE,
        false,
        format!("{} {version} started", instance.product.title),
    );
    eprintln!(
        "{}: {label} {version} serving http://{address}",
        instance.product.name,
    );
    if let Some(at) = connectors {
        eprintln!(
            "{}: {label} answers chats that have a token on http://{at}",
            instance.product.name,
        );
    }
    Ok(Server {
        address,
        connectors,
        chats,
        shared,
        serving: Serving::start(listener, routes),
        connectors_serving,
        recorded,
        lock,
        drained,
    })
}

impl Server {
    /// Stops serving. Once no request is left each area stops, and then the
    /// data folder is free: a request never meets a stopped area, nor
    /// another server on what it writes. This waits a moment for that, and
    /// leaves it under way past it; the process ending ends it all.
    pub async fn stop(self) -> Result<()> {
        self.shared.areas_stopping();
        if let Some(door) = self.connectors_serving {
            door.stop().await?;
        }
        self.serving.stop().await?;
        let Server {
            chats,
            shared,
            recorded,
            lock,
            drained,
            ..
        } = self;
        let ending = tokio::spawn(async move {
            let _ = drained.await;
            if let Some(chats) = chats {
                chats.rest().await;
            }
            shared.stop_areas().await;
            // Before the lock: the next server records its own.
            drop(recorded);
            drop(lock);
        });
        match tokio::time::timeout(DRAIN, ending).await {
            Ok(ended) => ended.context("stopping the areas"),
            Err(_) => Ok(()),
        }
    }
}

/// The instance's data folder, held with no server on it.
pub struct Held {
    _lock: File,
}

impl Instance {
    /// Holds the data folder for work that no server may be beside. Refused
    /// as `data_in_use` while one runs, which cannot start until this is
    /// dropped.
    pub fn hold(&self) -> Result<Held, Error> {
        let here = self.here()?;
        match take(self.product, &here.data) {
            Ok(_lock) => Ok(Held { _lock }),
            Err(error) => Err(error
                .downcast::<Error>()
                .unwrap_or_else(|error| Error::new("internal", format!("{error:#}")))),
        }
    }
}

/// How long a folder is waited for that is held while no server answers.
const LEFT: Duration = Duration::from_secs(3);

/// Whether a server answers where the one of `data` recorded it does. That
/// it takes a connection says nothing: whoever has a killed server's lock
/// has the socket it listened on, too.
fn is_answered(data: &Path) -> bool {
    let Some(at) = address::recorded(data).and_then(|at| at.parse().ok()) else {
        return false;
    };
    let answer = |at: SocketAddr| -> std::io::Result<()> {
        let most = Duration::from_millis(500);
        let mut server = TcpStream::connect_timeout(&at, most)?;
        server.set_write_timeout(Some(most))?;
        server.set_read_timeout(Some(most))?;
        write!(
            server,
            "GET /api/health HTTP/1.1\r\nHost: {at}\r\nConnection: close\r\n\r\n"
        )?;
        server.read_exact(&mut [0])
    };
    answer(at).is_ok()
}

/// Takes the instance's data folder, until the file is dropped or the
/// process ends, however it ends. A program that a server was just starting
/// when it was killed holds the lock too, until it has started: that is
/// waited for, or a server could not be started again at once. So is whoever
/// else has the folder and does not answer at a recorded address, such as a
/// server that is stopping or has not recorded one yet. When another program
/// answers at the address a killed server had, it is refused at once.
fn take(product: Product, data: &Path) -> Result<File> {
    std::fs::create_dir_all(data).with_context(|| format!("creating {}", data.display()))?;
    let path = data.join(LOCK);
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .with_context(|| format!("opening {}", path.display()))?;
    let since = Instant::now();
    let taken = loop {
        match lock.try_lock() {
            Err(TryLockError::WouldBlock) if since.elapsed() < LEFT && !is_answered(data) => {
                std::thread::sleep(Duration::from_millis(5));
            }
            taken => break taken,
        }
    };
    match taken {
        Ok(()) => {
            // What a server that was killed left says nothing now.
            address::forget(data)?;
            Ok(lock)
        }
        Err(TryLockError::WouldBlock) => {
            let at = address::recorded(data)
                .map(|at| format!(" at http://{at}"))
                .unwrap_or_default();
            Err(Error::new(
                "data_in_use",
                format!(
                    "{} is in use by the {} server{at}",
                    data.display(),
                    product.title
                ),
            )
            .into())
        }
        Err(TryLockError::Error(error)) => {
            Err(error).with_context(|| format!("locking {}", path.display()))
        }
    }
}

/// Refuses a request that names another server ([`SERVER`]).
pub(crate) async fn meant(State(label): State<Arc<str>>, request: Request, next: Next) -> Response {
    match request.headers().get(SERVER) {
        Some(named) if named.as_bytes() != label.as_bytes() => Failure(
            StatusCode::MISDIRECTED_REQUEST,
            Error::new(
                "wrong_server",
                format!(
                    "this is {label}, not {}",
                    String::from_utf8_lossy(named.as_bytes())
                ),
            ),
        )
        .into_response(),
        _ => next.run(request).await,
    }
}

/// What `GET /api/health` tells of.
struct Health {
    shared: Arc<Shared>,
    chats: Option<Arc<Chats>>,
    product: Product,
    instance: String,
}

/// `GET /api/health`: which server answers, its release and the oldest it
/// works with, which areas it turned off, what needs a person and its
/// process id. A command asks it first on every connection (`call`).
async fn health(State(told): State<Arc<Health>>) -> Response {
    let (shared, product) = (&told.shared, told.product);
    let needs: Vec<String> = (shared.areas.iter())
        .flat_map(|(_, area)| area.needs())
        .chain(told.chats.iter().flat_map(|chats| chats.needs()))
        .collect();
    Json(serde_json::json!({
        "status": "ok",
        "product": product.name,
        "instance": told.instance,
        "version": product.release.version,
        "serves": product.release.serves,
        "protocol": PROTOCOL,
        "off": shared.off,
        "closed": crate::closed::said(&shared.closed),
        "needs": needs,
        "pid": std::process::id(),
    }))
    .into_response()
}
