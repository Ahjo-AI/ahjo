//! Subscription to node-local relay changes; no timer is needed.
use super::Relays;
use ahjo_node_kit::{BoxFuture, Channel};
use ahjo_relay_engine::RunsHeld;
use ahjo_relays_contract::{
    RelaySnapshot, RelaysRead, RunProjection, RunsRead, UnreadRun, WATCH, WATCH_RUNS,
    runs_snapshot, snapshot,
};
use std::collections::{BTreeMap, HashMap};
use tokio::sync::broadcast;
pub struct Connection {
    relays: Relays,
    watching: Option<broadcast::Receiver<()>>,
    initial: bool,
    runs: Option<broadcast::Receiver<ahjo_relays_contract::RunProjection>>,
    runs_initial: bool,
    run_versions: HashMap<String, usize>,
    /// The runs that could not be read yet, with why. Each change of any run
    /// tries them again.
    unread: BTreeMap<String, String>,
    /// The runs could not be listed: the next change lists them again.
    unlisted: bool,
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
            unread: BTreeMap::new(),
            unlisted: false,
        }
    }
    pub fn receive(&mut self, frame: &[u8]) -> anyhow::Result<()> {
        match frame {
            [WATCH_RUNS, 0] => {
                self.runs = None;
                self.runs_initial = false;
                self.run_versions.clear();
                self.unread.clear();
                self.unlisted = false;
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
                    if let Some(projection) = projection && !self.unlisted {
                        let version = self.run_versions.entry(projection.run_id.clone()).or_default();
                        if projection.event_count <= *version {
                            continue;
                        }
                        *version = projection.event_count;
                        return self.run_changed(projection);
                    }
                    return self.runs_snapshot();
                },
            }
        }
        self.initial = false;
        snapshot(&match self.relays.store.list_boards() {
            Ok(relays) => RelaysRead::All(RelaySnapshot { relays }),
            Err(error) => RelaysRead::Failed {
                error: error.message,
            },
        })
    }
    /// A changed run, and any that can be read by now.
    fn run_changed(&mut self, changed: RunProjection) -> Vec<u8> {
        self.unread.remove(&changed.run_id);
        let mut runs = vec![changed];
        for id in std::mem::take(&mut self.unread).into_keys() {
            match self.relays.coordinator.run(&id) {
                Ok(run) => runs.push(run),
                Err(error) if error.code == "not_found" => {}
                Err(error) => {
                    self.unread.insert(id, error.message);
                }
            }
        }
        self.told(runs)
    }
    fn runs_snapshot(&mut self) -> Vec<u8> {
        let read = self.relays.coordinator.read_all();
        self.unlisted = read.is_err();
        match read {
            Ok(RunsHeld { runs, unread }) => {
                self.unread = (unread.into_iter())
                    .map(|(id, error)| (id, error.message))
                    .collect();
                self.told(runs)
            }
            Err(error) => runs_snapshot(&RunsRead::Failed {
                error: error.message,
            }),
        }
    }
    /// The frame of these runs, with those that still cannot be read.
    fn told(&mut self, runs: Vec<RunProjection>) -> Vec<u8> {
        for projection in &runs {
            let version = self
                .run_versions
                .entry(projection.run_id.clone())
                .or_default();
            *version = (*version).max(projection.event_count);
        }
        if self.unread.is_empty() {
            return runs_snapshot(&RunsRead::All(runs));
        }
        let unread = (self.unread.iter())
            .map(|(id, why)| UnreadRun {
                run_id: id.clone(),
                why: why.clone(),
            })
            .collect();
        runs_snapshot(&RunsRead::Part { runs, unread })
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
    /// A node over a folder of its own, a run that reads and what to change.
    fn lab(name: &str) -> (std::path::PathBuf, Relays) {
        let root = ahjo_testkit::fresh_dir(name);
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
        (root, relays)
    }
    fn write_run(root: &std::path::Path, id: &str) -> RunProjection {
        use ahjo_relay_engine::{Ledger, RunEvent, project_run};
        let ledger = Ledger::new(root.join(format!("runs/{id}.ndjson")), id);
        let started = RunEvent {
            kind: "run_started".into(),
            timestamp: "2026-01-01T00:00:00Z".into(),
            actor: "test".into(),
            relay_id: "relay".into(),
            ..Default::default()
        };
        ledger.create(started).unwrap();
        project_run(&ledger.read().unwrap(), id).unwrap()
    }
    async fn told_runs(channel: &mut Connection) -> RunsRead {
        let second = std::time::Duration::from_secs(1);
        let frame = tokio::time::timeout(second, Connection::next(channel))
            .await
            .unwrap();
        assert_eq!(frame[0], RUNS_SNAPSHOT);
        RunsRead::decode(&frame[1..]).unwrap()
    }
    #[tokio::test]
    async fn runs_that_cannot_be_listed_are_told_until_they_can() {
        let (root, relays) = lab("relays-runs-unlisted");
        let run = write_run(&root, "run_test");
        // A file where the folder belongs cannot be listed, for any user.
        std::fs::rename(root.join("runs"), root.join("aside")).unwrap();
        std::fs::write(root.join("runs"), "").unwrap();
        let (tx, rx) = broadcast::channel(2);
        let mut channel = Connection::new(relays);
        channel.runs = Some(rx);
        channel.runs_initial = true;
        let RunsRead::Failed { error } = told_runs(&mut channel).await else {
            panic!("the failure is told");
        };
        assert!(error.starts_with("runs: "), "{error}");
        // `run list` tells a chat the same, without where the folder is.
        let listed = channel.relays.coordinator.list(None, false).unwrap_err();
        assert_eq!(listed.message, error);
        assert!(!error.contains(root.to_str().unwrap()), "{error}");
        // The next change lists them again, all of them.
        std::fs::remove_file(root.join("runs")).unwrap();
        std::fs::rename(root.join("aside"), root.join("runs")).unwrap();
        write_run(&root, "run_other");
        tx.send(run).unwrap();
        let RunsRead::All(runs) = told_runs(&mut channel).await else {
            panic!("all are read");
        };
        assert_eq!(runs.len(), 2);
        drop(channel);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[tokio::test]
    async fn a_run_that_cannot_be_read_is_told_with_the_others_until_it_can() {
        let (root, relays) = lab("relays-run-unread");
        let run = write_run(&root, "run_test");
        write_run(&root, "run_torn");
        let torn = root.join("runs/run_torn.ndjson");
        let whole = std::fs::read(&torn).unwrap();
        std::fs::write(&torn, "not a run\n").unwrap();
        let (tx, rx) = broadcast::channel(2);
        let mut channel = Connection::new(relays);
        channel.runs = Some(rx);
        channel.runs_initial = true;
        let mut change = run.clone();
        for _ in 0..2 {
            // At first, and with a change while it still cannot be read.
            let RunsRead::Part { runs, unread } = told_runs(&mut channel).await else {
                panic!("the unread run is told");
            };
            assert_eq!(runs.len(), 1);
            assert_eq!(runs[0].run_id, "run_test");
            assert_eq!(unread.len(), 1);
            assert_eq!(unread[0].run_id, "run_torn");
            assert!(!unread[0].why.is_empty());
            change.event_count += 1;
            tx.send(change.clone()).unwrap();
        }
        // The change already sent finds it readable.
        std::fs::write(&torn, whole).unwrap();
        let RunsRead::All(runs) = told_runs(&mut channel).await else {
            panic!("all are read");
        };
        let ids: Vec<_> = runs.iter().map(|r| r.run_id.as_str()).collect();
        assert_eq!(ids, ["run_test", "run_torn"]);
        drop(channel);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[tokio::test]
    async fn a_run_whose_file_cannot_be_looked_at_is_unread_not_gone() {
        let (root, relays) = lab("relays-run-unseen");
        // A link to itself cannot be followed, for any user.
        let file = root.join("runs/run_loop.ndjson");
        std::os::unix::fs::symlink(&file, &file).unwrap();
        let frozen = relays.coordinator.frozen_relay("run_loop").unwrap_err();
        assert_ne!(frozen.code, "not_found");
        let mut channel = Connection::new(relays);
        channel.receive(&[WATCH_RUNS, 1]).unwrap();
        let RunsRead::Part { runs, unread } = told_runs(&mut channel).await else {
            panic!("the run is named");
        };
        assert!(runs.is_empty());
        assert_eq!(unread[0].run_id, "run_loop");
        drop(channel);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[tokio::test]
    async fn no_folder_of_runs_is_no_runs() {
        let (root, relays) = lab("relays-runs-no-folder");
        std::fs::remove_dir_all(root.join("runs")).unwrap();
        let mut channel = Connection::new(relays);
        channel.receive(&[WATCH_RUNS, 1]).unwrap();
        let RunsRead::All(runs) = told_runs(&mut channel).await else {
            panic!("nothing failed");
        };
        assert!(runs.is_empty());
        drop(channel);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[tokio::test]
    async fn relays_that_cannot_be_listed_are_told() {
        let (root, relays) = lab("relays-unlisted");
        let _ = std::fs::remove_dir_all(root.join("relays"));
        std::fs::write(root.join("relays"), "").unwrap();
        let mut channel = Connection::new(relays);
        channel.receive(&[WATCH, 1]).unwrap();
        let frame = channel.next().await;
        assert!(matches!(
            RelaysRead::decode(&frame[1..]).unwrap(),
            RelaysRead::Failed { .. }
        ));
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
