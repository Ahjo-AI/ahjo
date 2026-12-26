//! The node-side relay service.
mod channel;
mod commands;
mod created_card;
pub use commands::DOCUMENT_FILE_ARGUMENTS;

/// Puts back the old copy of every stored relay, layout and comments file
/// the last start of this build upgraded, for the build `ahjo upgrade`
/// returns to when this one fails its health check. Answers how many.
pub fn put_back_upgrades(node_dir: &std::path::Path) -> Result<usize, ahjo_core::Error> {
    Store::put_back_upgrades_in(node_dir).map(|back| back.len())
}
mod handover;
mod notify;
mod outside;
mod run_commands;
mod sketch;

use ahjo_node_kit::{Area, BoxFuture, Built, Channel, Client, Listing, Setup, Unopened};
use ahjo_relay_engine::{
    Coordinator, LocalSeats, RunSettings, SeatExecutor, Store, TranscriptRoots,
};
use ahjo_term::Sessions;
use anyhow::{Context, Result};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::broadcast;

pub const LISTING: Listing = Listing {
    name: "relays",
    kinds: ahjo_relays_contract::KINDS,
    commands: commands::NAMES,
    build: &build,
};

/// The relays' own verbs: a comment and an annotation are written with them.
pub const COMMENT_VERBS: &[&str] = &["comment", "annotate"];

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Section {
    repositories: BTreeMap<String, PathBuf>,
    run_workspace_root: Option<PathBuf>,
    /// A program run with each ask that needs the user (a run waiting on
    /// them, a run blocked) as JSON on stdin. Relays mail no one unless the
    /// user names one here: sending mail is a separate system they add
    /// where they choose (ahjo-jdvz).
    notify_command: Option<PathBuf>,
}

#[derive(Clone)]
struct Relays {
    store: Store,
    coordinator: Coordinator,
    changes: broadcast::Sender<()>,
    resolver: Arc<dyn ahjo_issue_contract::Resolver>,
    node: String,
    /// Where this node's harnesses keep their conversations.
    roots: TranscriptRoots,
    notify_task: Option<Arc<tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>>>,
    /// Tells the pages of a relay file written outside Ahjo, while held.
    _outside: Option<Arc<outside::Watch>>,
}
impl Relays {
    fn changed(&self) {
        let _ = self.changes.send(());
    }
}

/// The error that closes this area alone; the relays read the saved agents.
fn unopened(dir: &std::path::Path, error: ahjo_relay_engine::Error) -> Unopened {
    Unopened::new("relays and runs", Store::unopened_in(dir, &error)).passing(Store::passes(&error))
}

pub fn build(setup: &Setup) -> Result<Built> {
    build_with_executor(setup, None)
}

/// Inject an executor for isolated test nodes.
pub fn build_with_executor(
    setup: &Setup,
    override_executor: Option<Box<dyn ahjo_relay_engine::Executor>>,
) -> Result<Built> {
    let section: Section = setup.config.section("relays")?;
    let repositories: BTreeMap<String, PathBuf> = section
        .repositories
        .into_iter()
        .map(|(name, path)| (name, setup.config.path(&path)))
        .collect();
    let run_workspace_root = section
        .run_workspace_root
        .map(|path| setup.config.path(&path));
    let notify_command = section
        .notify_command
        .filter(|path| !path.as_os_str().is_empty())
        .map(|path| setup.config.path(&path));
    let stuck = Store::upgrade_in(&setup.dir, ahjo_node_kit::VERSION)
        .map_err(|error| unopened(&setup.dir, error))?;
    for stuck in &stuck {
        eprintln!("ahjo: {stuck}");
    }
    let root = Store::root_in(&setup.dir);
    let dir = setup.dir.clone();
    let node = setup.node.id.to_string();
    let environment = format!("{}/{}", setup.node.device, setup.node.environment.name());
    let events = setup.events.clone();
    Built::then(move |provided| {
        let sessions = provided
            .get::<dyn Sessions>()
            .context("relays needs sessions")?;
        let resolver = provided
            .get::<dyn ahjo_issue_contract::Resolver>()
            .context("relays needs Work reference resolution")?;
        let roots = TranscriptRoots::from_host();
        let seats = LocalSeats::new(sessions, &root, node.clone(), roots.clone())
            .with_repositories(repositories.clone());
        let executor = SeatExecutor::new(Arc::new(seats), tokio::runtime::Handle::current());
        let blocked_events = events.clone();
        let watch_events = events.clone();
        let settings = RunSettings {
            environment,
            repositories,
            run_workspace_root,
            on_block: Some(ahjo_relay_engine::OnBlock(Arc::new(move |run, reason| {
                blocked_events.record(
                    "relay",
                    true,
                    format!(
                        "run blocked: {} of {}: {reason}",
                        run.run_id, run.relay_slug
                    ),
                )
            }))),
            ..Default::default()
        };
        let executor = override_executor.unwrap_or_else(|| Box::new(executor));
        let store = Store::new(&root);
        store
            .saved_agents()
            .upgrade()
            .map_err(|error| unopened(&dir, error))?;
        let coordinator = Coordinator::open(&root, settings, executor).map_err(|error| {
            // Another node runs these relays, or a setting is wrong: neither
            // is data that does not open.
            match error.code.as_str() {
                "coordinator_held" | "invalid_input" => anyhow::Error::from(error),
                _ => unopened(&dir, error).into(),
            }
        })?;
        // What did not upgrade or was set aside is said where the host's
        // health is read (host show --full lists the node's events), once the
        // relays are open: a start may build this area more than once.
        let stuck = stuck.iter().map(|stuck| stuck.to_string());
        for reason in stuck.chain(coordinator.set_aside()) {
            events.record("relays", true, reason);
        }
        let notify_task = Some(Arc::new(tokio::sync::Mutex::new(Some(notify::start(
            coordinator.clone(),
            root.clone(),
            notify_command,
            events,
        )))));
        let changes = broadcast::channel(32).0;
        let outside = match outside::watch(&store, changes.clone()) {
            Ok(watch) => Some(Arc::new(watch)),
            Err(error) => {
                watch_events.record(
                    "relays",
                    true,
                    format!("relay files written outside Ahjo show after Ahjo's next own change: their folder is not watched ({error})"),
                );
                None
            }
        };
        Ok(Arc::new(Relays {
            store,
            coordinator,
            _outside: outside,
            changes,
            resolver,
            node,
            roots,
            notify_task,
        }))
    })
}
impl Area for Relays {
    fn commands(&self) -> Vec<ahjo_node_kit::Command> {
        commands::commands(self)
    }
    fn channel(&self, _: Client) -> Option<Box<dyn Channel>> {
        Some(Box::new(channel::Connection::new(self.clone())))
    }
    fn stop(&self) -> BoxFuture<'_, ()> {
        let task = self.notify_task.clone();
        let coordinator = self.coordinator.clone();
        Box::pin(async move {
            if let Some(task) = task
                && let Some(handle) = task.lock().await.take()
            {
                handle.abort();
                let _ = handle.await;
            }
            let _ = tokio::task::spawn_blocking(move || {
                coordinator.shutdown(Instant::now() + Duration::from_secs(10))
            })
            .await;
        })
    }
}
