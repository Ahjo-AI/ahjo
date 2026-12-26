//! Reports the node's agent tools and skills, starts checkout syncs and
//! mirrors a checkout's skills selected in ~/.agents/skills into other folders missing them.
mod agents;
mod checkout;
mod home;
mod link;
mod quota;
mod report;
mod run;
pub mod shape;
mod skills;
mod sync;
mod tools;

use ahjo_core::Error;
use ahjo_harness_contract::commands::*;
use ahjo_harness_contract::quota::ShowQuota;
use ahjo_harness_contract::{FAILED, FETCH_FAILED, WATCH};
use ahjo_node_kit::{
    Area, BoxFuture, Built, Channel, Client, Command, Effect, Listing, Setup, Unopened,
};
use ahjo_term::Sessions;
use anyhow::{Context, Result};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{Mutex, broadcast, mpsc};
use tokio::task::JoinHandle;

pub use checkout::Fetch;
pub use home::Home;
pub use report::{Report, gather};
pub use sync::sync;

pub const NAME: &str = "harness";
pub const LISTING: Listing = Listing {
    name: NAME,
    kinds: &[0x80..=0x8f],
    commands: ahjo_core::command_names!(
        ahjo_harness_contract::commands::NAMES,
        ahjo_harness_contract::agents::NAMES,
    ),
    build: &build,
};

struct HarnessArea {
    home: Option<Home>,
    sessions: Arc<dyn Sessions>,
    node: String,
    agents: Arc<agents::Service>,
    sync_state: Arc<SyncState>,
    shapes: Option<Arc<shape::Roots>>,
    /// The node's commands, which a chat's harness read asks Files through.
    files: ahjo_node_kit::mcp::Commands,
    /// The harnesses whose quota the node reads, in order; `None` reads
    /// those installed here ([`quota::installed`]), looked up at each read.
    quota: Option<Vec<String>>,
    /// The providers that said they were asked too often.
    quota_rests: Arc<quota::Rests>,
}

struct SyncState {
    results: Mutex<HashMap<PathBuf, Fetch>>,
    serial: Mutex<()>,
    changes: broadcast::Sender<()>,
}
impl Default for SyncState {
    fn default() -> Self {
        Self {
            results: Mutex::new(HashMap::new()),
            serial: Mutex::new(()),
            changes: broadcast::channel(32).0,
        }
    }
}
impl SyncState {
    async fn report(&self, home: &Home) -> Report {
        let mut report = gather(home, Fetch::Local).await;
        let results = self.results.lock().await.clone();
        for checkout in &mut report.checkouts {
            checkout.fetch = results.get(&checkout.path).cloned().unwrap_or(Fetch::Local);
        }
        report
    }

    async fn sync(
        &self,
        home: &Home,
        sessions: &dyn Sessions,
        shown: &str,
    ) -> Result<String, Error> {
        let path = sync::checkout(home, shown).map_err(|e| Error::new(FAILED, format!("{e:#}")))?;
        let _serial = self.serial.lock().await;
        self.results
            .lock()
            .await
            .insert(path.clone(), Fetch::Fetching);
        let _ = self.changes.send(());
        let result = run::fetch(home, &path).await;
        self.results.lock().await.insert(
            path.clone(),
            match &result {
                Ok(()) => Fetch::Fetched,
                Err(error) => Fetch::Failed(error.clone()),
            },
        );
        let _ = self.changes.send(());
        result.map_err(|error| Error::new(FETCH_FAILED, error))?;
        sync::sync_fetched(sessions, &path)
            .await
            .map_err(|e| Error::new(FAILED, format!("{e:#}")))
    }
}

impl SyncState {
    /// Mirrors the checkout's skills selected in ~/.agents/skills into other
    /// folders missing them, then tells the watchers.
    async fn link(&self, home: &Home, shown: &str) -> Result<Vec<Linked>, Error> {
        let made = link::link(home, shown).map_err(|e| Error::new(FAILED, format!("{e:#}")));
        let _ = self.changes.send(());
        made
    }
}

/// `[harness]`: overrides the probed home and executable path for a node
/// environment; `quota` names the harnesses whose quota the node reads
/// (`claude`, `openai`, `codex`, `agy`, `grok`; when left out, all except `openai`
/// whose program is installed), so a harness the user has no plan for stays
/// off the Sessions rail.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Section {
    home: Option<PathBuf>,
    path: Option<Vec<PathBuf>>,
    quota: Option<Vec<String>>,
}

pub fn build(setup: &Setup) -> Result<Built> {
    let section: Section = setup.config.section(NAME)?;
    let quota = section.quota.clone();
    if let Some(unknown) = (quota.iter().flatten()).find(|h| !quota::SOURCES.contains(&h.as_str()))
    {
        anyhow::bail!(
            "[harness] quota names {unknown}; the node reads the quota of {}",
            quota::SOURCES.join(", ")
        );
    }
    let fixture_codex = section
        .home
        .as_ref()
        .map(|p| setup.config.path(p).join(".codex"));
    let mut home = Home::from_env();
    let env = if section.home.is_some() {
        Default::default()
    } else {
        std::env::vars_os()
            .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
            .collect()
    };
    if let Some(dir) = section.home {
        home = Some(Home {
            dir: setup.config.path(&dir),
            path: home.map(|h| h.path).unwrap_or_default(),
        });
    }
    if let (Some(home), Some(path)) = (&mut home, section.path) {
        home.path = path.iter().map(|p| setup.config.path(p)).collect();
    }
    // Bringing the agents up to date reads the relays beside them.
    let unopened = |error: ahjo_relay_engine::Error| {
        Unopened::new(
            "harnesses",
            ahjo_relay_engine::Store::unopened_in(&setup.dir, &error),
        )
        .passing(ahjo_relay_engine::Store::passes(&error))
    };
    ahjo_relay_engine::Store::upgrade_agents_in(&setup.dir).map_err(unopened)?;
    let root = ahjo_relay_engine::Store::root_in(&setup.dir);
    let agents = Arc::new(agents::Service::new(root, fixture_codex).map_err(unopened)?);
    let node = setup.node.id.to_string();
    let sync_state = Arc::new(SyncState::default());
    let files = setup.commands.clone();
    let shapes = home
        .clone()
        .map(|h| Arc::new(shape::Roots::new(h, &setup.dir, env)));
    Built::then(move |provided| {
        Ok(Arc::new(HarnessArea {
            quota,
            quota_rests: Arc::default(),
            shapes,
            files,
            home,
            node,
            agents,
            sync_state,
            sessions: provided
                .get::<dyn Sessions>()
                .context("harness sync needs sessions")?,
        }))
    })
}

impl Area for HarnessArea {
    fn channel(&self, _: Client) -> Option<Box<dyn Channel>> {
        let (out, incoming) = mpsc::channel(32);
        Some(Box::new(Connection {
            home: self.home.clone(),
            out,
            incoming,
            watch: None,
            sync_state: self.sync_state.clone(),
        }))
    }
    fn commands(&self) -> Vec<Command> {
        let (home, node, sync_state) = (
            self.home.clone(),
            self.node.clone(),
            self.sync_state.clone(),
        );
        let show = Command::for_request(Effect::Reads, move |_: ShowHarness| {
            let (home, node, sync_state) = (home.clone(), node.clone(), sync_state.clone());
            async move {
                let home =
                    home.ok_or_else(|| Error::new(FAILED, "this node has no home folder"))?;
                let report = sync_state.report(&home).await;
                Ok(AtNode {
                    result: report.wire(&home),
                    node,
                })
            }
        });
        let (home, sessions, node, sync_state) = (
            self.home.clone(),
            self.sessions.clone(),
            self.node.clone(),
            self.sync_state.clone(),
        );
        let sync = Command::for_request(Effect::Writes, move |args: SyncSkills| {
            let (home, sessions, node, sync_state) = (
                home.clone(),
                sessions.clone(),
                node.clone(),
                sync_state.clone(),
            );
            async move {
                let home =
                    home.ok_or_else(|| Error::new(FAILED, "this node has no home folder"))?;
                // A caller can disconnect while git is running. Finish the
                // operation so its shared result cannot remain "fetching".
                let session = tokio::spawn(async move {
                    sync_state
                        .sync(&home, sessions.as_ref(), &args.checkout)
                        .await
                })
                .await
                .map_err(|error| Error::new(FAILED, error.to_string()))??;
                Ok(SyncStarted { node, session })
            }
        });
        let (home, node, sync_state) = (
            self.home.clone(),
            self.node.clone(),
            self.sync_state.clone(),
        );
        let link = Command::for_request(Effect::Sets, move |args: LinkSkills| {
            let (home, node, sync_state) = (home.clone(), node.clone(), sync_state.clone());
            async move {
                let home =
                    home.ok_or_else(|| Error::new(FAILED, "this node has no home folder"))?;
                let linked = sync_state.link(&home, &args.checkout).await?;
                Ok(LinksMade { node, linked })
            }
        });
        let (home, harnesses) = (self.home.clone(), self.quota.clone());
        let rests = self.quota_rests.clone();
        let quota = Command::for_request(Effect::Reads, move |request: ShowQuota| {
            let (home, harnesses) = (home.clone(), harnesses.clone());
            let rests = rests.clone();
            async move {
                let home =
                    home.ok_or_else(|| Error::new(FAILED, "this node has no home folder"))?;
                let harnesses = harnesses.unwrap_or_else(|| quota::installed(&home));
                let selected = match &request.refresh {
                    Some(name) if harnesses.contains(name) => std::slice::from_ref(name),
                    Some(name) => {
                        return Err(Error::new(
                            FAILED,
                            format!("Quota not configured for {name}"),
                        ));
                    }
                    None => &harnesses[..],
                };
                if request.names {
                    return Ok(quota::names(selected));
                }
                let fresh = request.refresh.is_some();
                Ok(quota::read(&home, selected, fresh, request.pressed, &rests).await)
            }
        });
        // A sync fetches the checkout's remote; Claude's quota is read
        // from its account on the web.
        let mut commands = vec![show, sync.open_world(), link, quota.open_world()];
        commands.extend(shape::commands::commands(
            self.shapes.clone(),
            self.node.clone(),
            self.files.clone(),
        ));
        commands.extend(agents::commands(self.agents.clone(), self.node.clone()));
        commands
    }
}
#[derive(Debug, PartialEq, Eq)]
enum Request {
    Watch(bool),
}

fn decode(frame: &[u8]) -> Option<Request> {
    match frame {
        [WATCH, on] => Some(Request::Watch(*on != 0)),
        _ => None,
    }
}

struct Connection {
    home: Option<Home>,
    out: mpsc::Sender<Vec<u8>>,
    incoming: mpsc::Receiver<Vec<u8>>,
    watch: Option<JoinHandle<()>>,
    sync_state: Arc<SyncState>,
}
impl Drop for Connection {
    fn drop(&mut self) {
        if let Some(task) = self.watch.take() {
            task.abort();
        }
    }
}
impl Channel for Connection {
    fn receive(&mut self, frame: Vec<u8>) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let Some(home) = self.home.clone() else {
                return;
            };
            match decode(&frame) {
                Some(Request::Watch(on)) => {
                    if let Some(task) = self.watch.take() {
                        task.abort();
                    }
                    if on {
                        let out = self.out.clone();
                        let sync_state = self.sync_state.clone();
                        let mut changes = sync_state.changes.subscribe();
                        self.watch = Some(tokio::spawn(async move {
                            loop {
                                let report = sync_state.report(&home).await;
                                if out
                                    .send(ahjo_harness_contract::report(&report.wire(&home)))
                                    .await
                                    .is_err()
                                {
                                    return;
                                }
                                match changes.recv().await {
                                    Ok(()) | Err(broadcast::error::RecvError::Lagged(_)) => (),
                                    Err(broadcast::error::RecvError::Closed) => return,
                                }
                            }
                        }));
                    }
                }
                None => {}
            }
        })
    }
    fn next(&mut self) -> BoxFuture<'_, Option<Vec<u8>>> {
        Box::pin(self.incoming.recv())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_watch() {
        assert_eq!(decode(&[WATCH, 1]), Some(Request::Watch(true)));
        assert_eq!(decode(&[WATCH, 0]), Some(Request::Watch(false)));
        assert_eq!(decode(&[WATCH]), None);
        assert_eq!(decode(b"\x81\x07\0\0\0~/kit"), None, "a sync is a command");
    }
}
