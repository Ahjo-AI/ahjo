//! Subscription to node-local relay changes; no timer is needed.
use super::Relays;
use ahjo_node_kit::{BoxFuture, Channel};
use ahjo_relays_contract::{RelaySnapshot, WATCH, WATCH_RUNS, runs_snapshot, snapshot};
use std::collections::HashMap;
use tokio::sync::broadcast;
pub struct Connection {
    relays: Relays,
    watching: Option<broadcast::Receiver<()>>,
    initial: bool,
    runs: Option<broadcast::Receiver<ahjo_relays_contract::RunProjection>>,
    runs_initial: bool,
    run_versions: HashMap<String, usize>,
}

impl Connection {
    pub fn new(relays: Relays) -> Self {
        Self {
            relays,
            watching: None,
            initial: false,
            runs: None,
            runs_initial: false,
            run_versions: HashMap::new(),
        }
    }
    pub fn receive(&mut self, frame: &[u8]) -> anyhow::Result<()> {
        match frame {
            [WATCH_RUNS, 0] => {
                self.runs = None;
                self.runs_initial = false;
                self.run_versions.clear();
            }
            [WATCH_RUNS, _] => {
                if self.runs.is_none() {
                    self.runs = Some(self.relays.coordinator.subscribe());
                    self.runs_initial = true;
                }
            }
            [WATCH, 0] => {
                self.watching = None;
                self.initial = false;
            }
            [WATCH, _] => {
                if self.watching.is_none() {
                    self.watching = Some(self.relays.changes.subscribe());
                    self.initial = true;
                }
            }
            _ => anyhow::bail!("watch-relays frame needs one byte"),
        }
        Ok(())
    }
    pub async fn next(&mut self) -> Vec<u8> {
        if self.runs_initial {
            self.runs_initial = false;
            return self.runs_snapshot();
        }
        while !self.initial {
            let relays = async {
                match &mut self.watching {
                    Some(rx) => {
                        let _ = rx.recv().await;
                    }
                    None => std::future::pending().await,
                }
            };
            let runs = async {
                match &mut self.runs {
                    Some(rx) => rx.recv().await.ok(),
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                _ = relays => break,
                projection = runs => {
                    if let Some(projection) = projection {
                        let version = self.run_versions.entry(projection.run_id.clone()).or_default();
                        if projection.event_count <= *version {
                            continue;
                        }
                        *version = projection.event_count;
                        return runs_snapshot(&[projection]);
                    }
                    return self.runs_snapshot();
                },
            }
        }
        self.initial = false;
        snapshot(&RelaySnapshot {
            relays: self.relays.store.list_relays().unwrap_or_default(),
        })
    }
    fn runs_snapshot(&mut self) -> Vec<u8> {
        let data: Vec<_> = self
            .relays
            .coordinator
            .list(None, false)
            .ok()
            .map(|runs| {
                runs.into_iter()
                    .filter_map(|run| self.relays.coordinator.run(&run.run_id).ok())
                    .collect()
            })
            .unwrap_or_default();
        for projection in &data {
            let version = self
                .run_versions
                .entry(projection.run_id.clone())
                .or_default();
            *version = (*version).max(projection.event_count);
        }
        runs_snapshot(&data)
    }
}

impl Channel for Connection {
    fn receive(&mut self, frame: Vec<u8>) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let _ = Connection::receive(self, &frame);
        })
    }
    fn next(&mut self) -> BoxFuture<'_, Option<Vec<u8>>> {
        Box::pin(async move { Some(Connection::next(self).await) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_relay_engine::{Coordinator, LabExecutor, RunSettings, Store};
    use ahjo_relays_contract::{RUNS_SNAPSHOT, SNAPSHOT};
    struct NoResolver;
    impl ahjo_issue_contract::Resolver for NoResolver {
        fn resolve<'a>(&'a self, _: &'a str) -> ahjo_issue_contract::Resolving<'a> {
            Box::pin(async { Err(ahjo_core::Error::new("bad_request", "unused")) })
        }
        fn existing<'a>(
            &'a self,
            _: &'a str,
        ) -> ahjo_issue_contract::Resolving<'a, ahjo_issue_contract::Found> {
            Box::pin(async { Err(ahjo_core::Error::new("bad_request", "unused")) })
        }
    }
    #[tokio::test]
    async fn watches_relays_and_unsubscribes() {
        let root = ahjo_testkit::fresh_dir("relays-channel");
        let coordinator =
            Coordinator::open(&root, RunSettings::default(), Box::new(LabExecutor)).unwrap();
        let relays = Relays {
            store: Store::new(&root),
            coordinator,
            notify_task: None,
            _outside: None,
            changes: broadcast::channel(32).0,
            resolver: std::sync::Arc::new(NoResolver),
            node: "test".into(),
            roots: Default::default(),
        };
        let mut socket = Connection::new(relays.clone());
        socket.receive(&[WATCH, 1]).unwrap();
        let first = socket.next().await;
        assert_eq!(first[0], SNAPSHOT);
        let value: ahjo_relays_contract::RelaySnapshot =
            serde_json::from_slice(&first[1..]).unwrap();
        assert!(value.relays.is_empty());
        relays
            .store
            .create_relay("example", "Example", "user")
            .unwrap();
        relays.changed();
        let next = socket.next().await;
        let value: ahjo_relays_contract::RelaySnapshot =
            serde_json::from_slice(&next[1..]).unwrap();
        assert_eq!(value.relays[0].slug, "example");
        socket.receive(&[WATCH, 0]).unwrap();
        assert!(socket.watching.is_none());
        drop(socket);
        drop(relays);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[tokio::test]
    async fn an_older_apps_run_changes_watch_is_ignored() {
        // 0xaa was Operations' watch for a word of each run's change; an
        // app from before its retirement still sends it.
        let root = ahjo_testkit::fresh_dir("relays-retired-watch");
        let coordinator =
            Coordinator::open(&root, RunSettings::default(), Box::new(LabExecutor)).unwrap();
        let relays = Relays {
            store: Store::new(&root),
            coordinator,
            notify_task: None,
            _outside: None,
            changes: broadcast::channel(32).0,
            resolver: std::sync::Arc::new(NoResolver),
            node: "test".into(),
            roots: Default::default(),
        };
        let mut channel = Connection::new(relays);
        // Refused, and Channel::receive drops the refusal without a log:
        // an arm that took it again would answer Ok.
        assert!(channel.receive(&[0xaa, 1]).is_err(), "no arm takes it");
        Channel::receive(&mut channel, vec![0xaa, 1]).await;
        assert!(channel.runs.is_none() && channel.watching.is_none());
        let quiet = std::time::Duration::from_millis(100);
        assert!(
            tokio::time::timeout(quiet, Connection::next(&mut channel))
                .await
                .is_err(),
            "nothing is sent for it"
        );
        drop(channel);
        std::fs::remove_dir_all(root).unwrap();
    }
    async fn snapshot_discards_older_updates(lagged: bool) {
        use ahjo_relay_engine::{Ledger, RunEvent, project_run};
        let root = ahjo_testkit::fresh_dir("relays-channel-order");
        let coordinator =
            Coordinator::open(&root, RunSettings::default(), Box::new(LabExecutor)).unwrap();
        let relays = Relays {
            store: Store::new(&root),
            coordinator,
            notify_task: None,
            _outside: None,
            changes: broadcast::channel(32).0,
            resolver: std::sync::Arc::new(NoResolver),
            node: "test".into(),
            roots: Default::default(),
        };
        let ledger = Ledger::new(root.join("runs/run_test.ndjson"), "run_test");
        let event = |kind: &str| RunEvent {
            kind: kind.into(),
            timestamp: "2026-01-01T00:00:00Z".into(),
            actor: "test".into(),
            relay_id: "relay".into(),
            ..Default::default()
        };
        ledger.create(event("run_started")).unwrap();
        let projection = || project_run(&ledger.read().unwrap(), "run_test").unwrap();
        let old = projection();
        let (tx, rx) = broadcast::channel(2);
        let mut channel = Connection::new(relays);
        channel.runs = Some(rx);
        channel.runs_initial = !lagged;
        tx.send(old.clone()).unwrap();
        if lagged {
            tx.send(old.clone()).unwrap();
            tx.send(old).unwrap();
        }
        ledger.append(event("card_started")).unwrap();
        let frame = channel.next().await;
        assert_eq!(frame[0], RUNS_SNAPSHOT);
        let snapshot: serde_json::Value = serde_json::from_slice(&frame[1..]).unwrap();
        assert_eq!(snapshot[0]["event_count"], 2);
        ledger.append(event("run_succeeded")).unwrap();
        tx.send(projection()).unwrap();
        let frame = tokio::time::timeout(std::time::Duration::from_secs(1), channel.next())
            .await
            .unwrap();
        let update: serde_json::Value = serde_json::from_slice(&frame[1..]).unwrap();
        assert_eq!(update[0]["event_count"], 3);
        assert_eq!(update[0]["status"], "succeeded");
        drop(channel);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[tokio::test]
    async fn initial_snapshot_does_not_regress_to_queued_updates() {
        snapshot_discards_older_updates(false).await;
    }
    #[tokio::test]
    async fn lag_snapshot_does_not_regress_to_queued_updates() {
        snapshot_discards_older_updates(true).await;
    }
}
