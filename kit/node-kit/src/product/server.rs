//! Serving one instance of a product.

use std::fs::{File, TryLockError};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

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

use super::{Instance, SECTION, SERVER};
use crate::config::NodeSection;
use crate::events::{self, Log};
use crate::identity::Identity;
use crate::mcp::{self, Commands, Mcp};
use crate::serve::trust::guard;
use crate::serve::{self, Liveness, Serving, Shared, Trust};
use crate::{Failure, Listing, Provided, Setup, address, listing};

/// The file in an instance's data folder its server holds while it runs.
const LOCK: &str = "lock";

/// An instance's server, serving until stopped.
pub struct Server {
    pub address: SocketAddr,
    shared: Arc<Shared>,
    serving: Serving,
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
    instance.config.known(&names)?;
    let lock = take(instance)?;
    let listener = TcpListener::bind(instance.listen)
        .await
        .with_context(|| format!("listening on {}", instance.listen))?;
    let address = listener.local_addr()?;
    let node = Identity::load(&instance.data, None)?;
    let setup = Setup {
        node: node.clone(),
        dir: instance.data.clone(),
        home: std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from),
        apps: None,
        config: instance.config.clone(),
        address,
        events: Arc::new(Log::default()),
        provided: Provided::default(),
        commands: Commands::default(),
    };
    let (built, off) = serve::build(&setup, areas)?;
    let mcp = Arc::new(Mcp::new(
        mcp::Server::Product {
            product: instance.product,
            instance: instance.name.clone(),
        },
        node.id.clone(),
        serve::groups(&built)?,
        off.clone(),
        &[],
        &NodeSection::default(),
    ));
    serve::fill(&setup, &mcp, areas, &off);
    let shared = Arc::new(Shared {
        node,
        off,
        areas: built,
        views: None,
        liveness: Liveness::default(),
        _mcp: mcp.clone(),
    });
    let label: Arc<str> = instance.label().into();
    let trust = Trust::only(&instance.hosts)?;
    let (under_way, drained) = oneshot::channel::<()>();
    let routes = Router::new()
        .route("/api/health", get(health))
        .with_state((shared.clone(), instance.product.name, instance.name.clone()))
        .merge(shared.routes(&mcp))
        .layer(middleware::from_fn_with_state(label.clone(), meant))
        .layer(middleware::from_fn_with_state(Arc::new(trust), guard))
        .layer(Extension(Arc::new(under_way)));
    let recorded = address::record(&instance.data, address)?;
    setup.events.record(
        events::NODE,
        false,
        format!("{} {} started", instance.product.title, crate::VERSION),
    );
    eprintln!(
        "{}: {label} {} serving http://{address}",
        instance.product.name,
        crate::VERSION
    );
    Ok(Server {
        address,
        shared,
        serving: Serving::start(listener, routes),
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
        self.serving.stop().await?;
        let Server {
            shared,
            recorded,
            lock,
            drained,
            ..
        } = self;
        let ending = tokio::spawn(async move {
            let _ = drained.await;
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

/// Takes the instance's data folder, until the file is dropped or the
/// process ends, however it ends.
fn take(instance: &Instance) -> Result<File> {
    let data = &instance.data;
    std::fs::create_dir_all(data).with_context(|| format!("creating {}", data.display()))?;
    let path = data.join(LOCK);
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .with_context(|| format!("opening {}", path.display()))?;
    match lock.try_lock() {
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
                    instance.product.title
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

/// `GET /api/health`: which server answers, which areas it turned off and
/// its process id.
async fn health(
    State((shared, product, instance)): State<(Arc<Shared>, &'static str, String)>,
) -> Response {
    Json(serde_json::json!({
        "status": "ok",
        "product": product,
        "instance": instance,
        "version": crate::VERSION,
        "protocol": PROTOCOL,
        "off": shared.off,
        "pid": std::process::id(),
    }))
    .into_response()
}
