//! Keeps the configured projects' snapshot current while anyone watches
//! it: one poller per node, started by the first watcher and stopped with
//! the last, so an unwatched Issues tab costs nothing (AGENTS.md: timers run
//! only while something subscribes). A Beads store is read as soon as
//! watching starts and then again only when its Dolt manifest changed since
//! the last attempt. One whose read failed is tried again by itself too,
//! after waits that grow from [`AGAIN`] to [`LONGEST`], or shows at once what
//! another read of it found meanwhile. A store without a manifest Ahjo can
//! read is, once read, not read again until watching starts anew, and says
//! so. GitHub
//! is read when watching starts (unless it was read less than [`EVERY`]
//! ago, across watches) and again only when a watcher asks for it with
//! [`Issues::refresh`]: nothing rereads a remote store on a timer
//! (`/srv/AGENTS.md`, Background work). A refresh, as a Refresh press or
//! `ahjo issue list` asks, reads a Beads store only if its marker moved or
//! it has none. Each read is kept beside the node's configuration with its
//! marker, so a node that starts again shows the stores at once.

use std::collections::HashMap;
use std::io::Write as _;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use ahjo_node_kit::whole_file;
use anyhow::Result;
use futures_util::{StreamExt, stream};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::beads::{self, Bd};
use super::config::{Config, Project};
use super::github::Gh;
use super::item::Item;
use super::model::{ProjectView, RepoView, Snapshot, StoreView};

/// How often a watched store's manifest is looked at: a few small file
/// reads, so a change made in a shell shows within seconds. A Beads store
/// is read only when its manifest changed.
pub const LOOK: Duration = Duration::from_secs(3);
/// How long after a store's read failed it is tried again: bd may only have
/// been busy. Each failure after it, of a store that did not change, doubles
/// the wait up to [`LONGEST`], so one that is broken costs little.
const AGAIN: Duration = Duration::from_secs(10);
const LONGEST: Duration = Duration::from_secs(30 * 60);
/// How recent a GitHub read a new watcher takes as it is.
pub const EVERY: Duration = Duration::from_secs(60);
/// Limit tracker processes while letting independent projects overlap.
const READ_CONCURRENCY: usize = 8;

/// The Issues module's state on this node. Cheap to clone.
#[derive(Clone)]
pub struct Issues(pub(super) Arc<Inner>);

pub(super) struct Inner {
    pub(super) config: Config,
    /// This node's id, which its stores' references name.
    pub(super) node: String,
    pub(super) gh: Gh,
    pub(super) bd: Bd,
    snapshot: watch::Sender<Arc<Snapshot>>,
    poll: Mutex<Poll>,
    /// Each store's Beads as last read, with the manifest they were read at.
    stores: Mutex<HashMap<String, Read>>,
    /// Where each store's last read is kept across restarts, with its
    /// marker, so a node that starts again reads only what changed.
    kept: Option<std::path::PathBuf>,
    /// Each store's id prefix, once asked: it does not change, so it is
    /// kept beside the reads and a node that starts again asks bd for none.
    pub(super) prefixes: Mutex<HashMap<String, String>>,
    /// A watcher asked to read everything again now.
    refresh: tokio::sync::Notify,
    /// The latest requested refresh whose entire round has completed.
    refreshed: watch::Sender<u64>,
}

struct Read {
    marker: Option<Vec<u8>>,
    items: Arc<Vec<Item>>,
}

/// Every project as one answer tells it.
pub struct Reading {
    pub snapshot: Arc<Snapshot>,
    /// The stores still being read, told as last read: they changed since,
    /// or, without a manifest Ahjo can read, may have.
    pub earlier: Vec<String>,
}

#[derive(Default)]
struct Poll {
    watchers: usize,
    task: Option<JoinHandle<()>>,
    /// When GitHub was last read, so a watcher who comes back soon gets
    /// the repositories as they were without spending the rate limit again.
    last_github: Option<Instant>,
    /// The latest refresh requested, including one currently being read.
    refresh: u64,
}

impl Default for Issues {
    /// No projects.
    fn default() -> Issues {
        Issues::new(Config::default(), "node", Gh::default(), Bd::default())
    }
}

impl Issues {
    pub fn new(config: Config, node: impl Into<String>, gh: Gh, bd: Bd) -> Issues {
        Issues::keeping(config, node, gh, bd, None)
    }

    /// As [`Issues::new`], keeping each store's last read in `kept`.
    pub fn keeping(
        config: Config,
        node: impl Into<String>,
        gh: Gh,
        bd: Bd,
        kept: Option<std::path::PathBuf>,
    ) -> Issues {
        let snapshot = Snapshot {
            refreshed: 0,
            waits_on_user: config.waits_on_user.clone(),
            projects: config
                .projects
                .iter()
                .map(|project| match project {
                    Project::GitHub(repo) => ProjectView::Github(RepoView {
                        name: repo.name.clone(),
                        checkout: repo.checkout.clone(),
                        ..RepoView::default()
                    }),
                    Project::Beads(store) => ProjectView::Beads(StoreView {
                        folder: store.folder.clone(),
                        ..StoreView::default()
                    }),
                })
                .collect(),
        };
        Issues(Arc::new(Inner {
            config,
            node: node.into(),
            gh,
            bd,
            snapshot: watch::Sender::new(Arc::new(snapshot)),
            poll: Mutex::default(),
            stores: Mutex::default(),
            prefixes: Mutex::new(kept_prefixes(kept.as_deref())),
            kept,
            refresh: tokio::sync::Notify::new(),
            refreshed: watch::Sender::new(0),
        }))
    }

    /// The configured project `written` names: its full name as `ahjo issue
    /// list` shows it (a store's folder, `owner/name`), or the last part of
    /// that name when only one project ends so (`ahjo` for `/srv/ahjo`).
    pub fn project(&self, written: &str) -> Result<&Project, ahjo_core::Error> {
        use ahjo_core::Error;
        let projects = &self.0.config.projects;
        if let Some(project) = projects.iter().find(|p| p.name() == written) {
            return Ok(project);
        }
        let last = |name: &str| {
            name.trim_end_matches('/')
                .rsplit('/')
                .next()
                .map(str::to_owned)
        };
        let ending: Vec<_> = projects
            .iter()
            .filter(|p| last(p.name()).as_deref() == Some(written.trim_end_matches('/')))
            .collect();
        let names = |projects: &[&Project]| {
            projects
                .iter()
                .map(|p| p.name())
                .collect::<Vec<_>>()
                .join(", ")
        };
        match ending.as_slice() {
            [project] => Ok(project),
            [] => {
                let all: Vec<_> = projects.iter().collect();
                let known = if all.is_empty() {
                    format!("this node has no projects; {}", super::config::ADDING)
                } else {
                    format!("the projects are: {}", names(&all))
                };
                Err(Error::new(
                    "unknown_project",
                    format!("unknown project: {written}; {known}"),
                ))
            }
            several => Err(Error::new(
                "ambiguous_project",
                format!(
                    "{written} names {} projects; give the full name: {}",
                    several.len(),
                    names(several)
                ),
            )),
        }
    }

    /// Whether `project`, as `issue_create` takes it, is a GitHub repository.
    pub fn is_on_github(&self, project: &str) -> Result<bool, ahjo_core::Error> {
        Ok(matches!(self.project(project)?, Project::GitHub(_)))
    }

    /// File an item and return its canonical reference.
    pub async fn create(
        &self,
        request: &ahjo_issue_contract::Create,
    ) -> Result<String, ahjo_core::Error> {
        use ahjo_core::Error;
        if !["bug", "task", "feature", "chore"].contains(&request.kind.as_str()) {
            return Err(Error::new(
                "bad_request",
                "type must be `bug`, `task`, `feature` or `chore`",
            ));
        }
        let project = self.project(&request.project)?;
        let reference = match project {
            Project::Beads(store) => self
                .0
                .bd
                .create(&store.folder, request)
                .await
                .map(|id| format!("bead:{}:{}#{id}", self.0.node, store.folder)),
            Project::GitHub(repo) => {
                super::edit::github_lacks(&[
                    ("acceptance", request.acceptance.is_some()),
                    ("notes", request.notes.is_some()),
                    ("design", request.design.is_some()),
                ])?;
                self.0
                    .gh
                    .create(repo, &request.title, &request.description)
                    .await
            }
        }
        .map_err(|e| {
            let code = if beads::change_unknown(&e) {
                ahjo_issue_contract::CHANGE_UNKNOWN
            } else {
                ahjo_issue_contract::TRACKER_ERROR
            };
            Error::new(code, format!("{e:#}"))
        })?;
        self.refresh();
        Ok(reference)
    }

    /// Reads every project again now, GitHub too, for the watchers: what a
    /// Refresh press asks. Only while some watcher keeps the poller running.
    pub fn refresh(&self) -> u64 {
        let mut poll = self.0.poll.lock().unwrap();
        poll.refresh += 1;
        let requested = poll.refresh;
        drop(poll);
        self.0.refresh.notify_one();
        requested
    }

    /// Waits for the requested refresh, then returns its completed snapshot.
    pub async fn refreshed(&self, requested: u64) -> Arc<Snapshot> {
        if !self.0.config.projects.is_empty() {
            let mut done = self.0.refreshed.subscribe();
            let _ = done.wait_for(|generation| *generation >= requested).await;
        }
        self.0.snapshot.borrow().clone()
    }

    /// Every project for one answer: read again where it changed, or, once
    /// that takes longer than an answer waits, as last read, with the stores
    /// it is behind on named. The reading goes on for the next answer. A
    /// `later_page` goes with the page before it, so it waits for nothing
    /// that was read before.
    pub async fn reading(&self, later_page: bool) -> Reading {
        let watching = self.subscribe();
        let requested = self.refresh();
        let work = self.clone();
        // Of its own, so an answer that does not wait does not stop it: the
        // poller stops with its last watcher, and bd with it.
        let mut read = tokio::spawn(async move {
            let _watching = watching;
            work.refreshed(requested).await
        });
        let patience = match later_page {
            true => Duration::ZERO,
            false => self.0.bd.patience(),
        };
        if let Ok(snapshot) = tokio::time::timeout(patience, &mut read).await {
            return Reading {
                snapshot: snapshot.expect("waiting for a refresh does not panic"),
                earlier: Vec::new(),
            };
        }
        match self.as_last_read() {
            Some(reading) => reading,
            None => Reading {
                snapshot: read.await.expect("waiting for a refresh does not panic"),
                earlier: Vec::new(),
            },
        }
    }

    /// The projects as last read. None while a store has never been read,
    /// and where there is a GitHub repository, which does not say that it
    /// changed.
    fn as_last_read(&self) -> Option<Reading> {
        let snapshot = self.last();
        let mut earlier = Vec::new();
        for project in &snapshot.projects {
            let ProjectView::Beads(view) = project else {
                return None;
            };
            if view.items.is_none() && view.error.is_none() {
                return None;
            }
            let marker = beads::marker(&view.folder).ok();
            let stores = self.0.stores.lock().unwrap();
            // The items too: a store just read may not be in the snapshot.
            let is_current = stores.get(&view.folder).is_some_and(|read| {
                marker.is_some()
                    && read.marker == marker
                    && view.items.as_deref() == Some(read.items.as_slice())
            });
            if !is_current {
                earlier.push(view.folder.clone());
            }
        }
        Some(Reading { snapshot, earlier })
    }

    /// The snapshot as last read, which is what watchers were last sent.
    pub fn last(&self) -> Arc<Snapshot> {
        self.0.snapshot.borrow().clone()
    }

    /// Starts watching: the snapshot now, and again each time it changes.
    /// The poller runs while any subscription lives.
    pub fn subscribe(&self) -> Subscription {
        let mut changes = self.0.snapshot.subscribe();
        changes.mark_changed();
        let mut poll = self.0.poll.lock().unwrap();
        poll.watchers += 1;
        if poll.task.is_none() && !self.0.config.projects.is_empty() {
            poll.task = Some(tokio::spawn(rounds(self.0.clone())));
        }
        Subscription {
            work: self.0.clone(),
            changes,
        }
    }
}

impl Inner {
    /// The store's Beads: as last read if its manifest has not changed
    /// since, else read now, as always when it has no manifest. Also says
    /// whether this read them.
    pub(super) async fn store(&self, folder: &str) -> Result<(Arc<Vec<Item>>, bool)> {
        let marker = beads::marker(folder).ok();
        if let Some(items) = self.read_at(folder, marker.as_deref()) {
            return Ok((items, false));
        }
        let parse = |json: &str| super::beads_parse::parse(json, &self.node, folder);
        let kept = marker.as_deref().and_then(|m| self.kept_read(folder, m));
        let items = match kept.and_then(|json| parse(&json).ok()) {
            Some(items) => items,
            None => {
                let json = self.bd.list(folder).await?;
                // One that makes no sense is not kept: bd is asked again.
                let items = parse(&json)?;
                if let Some(marker) = &marker
                    && let Err(e) = self.keep_read(folder, marker, &json)
                {
                    // Only a node that starts again misses it: it asks bd.
                    eprintln!("work: keeping the last read of {folder}: {e}");
                }
                items
            }
        };
        let items = Arc::new(items);
        self.stores.lock().unwrap().insert(
            folder.to_owned(),
            Read {
                marker,
                items: items.clone(),
            },
        );
        Ok((items, true))
    }

    /// The store's Beads, if they were read at this marker.
    fn read_at(&self, folder: &str, marker: Option<&[u8]>) -> Option<Arc<Vec<Item>>> {
        let stores = self.stores.lock().unwrap();
        let read = stores.get(folder)?;
        (marker.is_some() && read.marker.as_deref() == marker).then(|| read.items.clone())
    }

    /// The file a store's last read is kept in.
    fn kept_file(&self, folder: &str) -> Option<std::path::PathBuf> {
        let name: String = folder
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        Some(self.kept.as_ref()?.join(format!("{name}.json")))
    }

    /// The kept read of a store, if it was kept at this marker.
    fn kept_read(&self, folder: &str, marker: &[u8]) -> Option<String> {
        let text = std::fs::read_to_string(self.kept_file(folder)?).ok()?;
        let (kept_marker, json) = text.split_once('\n')?;
        (kept_marker == hex(marker)).then(|| json.to_owned())
    }

    /// Keeps a store's read. Its watchers and an answer may do so at once.
    fn keep_read(&self, folder: &str, marker: &[u8], json: &str) -> std::io::Result<()> {
        let Some(file) = self.kept_file(folder) else {
            return Ok(());
        };
        let dir = file.parent().expect("kept reads have a folder");
        std::fs::create_dir_all(dir)?;
        whole_file::replace(&file, None, |out| write!(out, "{}\n{json}", hex(marker)))
    }
}

impl Inner {
    /// Every store's Beads as last read, in no order.
    pub(super) fn read_stores(&self) -> Vec<Arc<Vec<Item>>> {
        self.stores
            .lock()
            .unwrap()
            .values()
            .map(|r| r.items.clone())
            .collect()
    }

    /// Keeps the prefixes known, beside the kept reads. A prefix not kept is
    /// asked again next time, so failing to keep it only costs time.
    pub(super) fn keep_prefixes(&self) {
        let Some(dir) = &self.kept else {
            return;
        };
        let json = serde_json::to_string(&*self.prefixes.lock().unwrap())
            .expect("a map of strings is JSON");
        let file = dir.join(PREFIXES);
        let kept = std::fs::create_dir_all(dir)
            .and_then(|()| whole_file::replace(&file, None, |out| out.write_all(json.as_bytes())));
        if let Err(e) = kept {
            eprintln!("work: keeping store prefixes in {}: {e}", file.display());
        }
    }
}

/// The file the stores' prefixes are kept in, beside their reads.
const PREFIXES: &str = "prefixes.json";

fn kept_prefixes(kept: Option<&std::path::Path>) -> HashMap<String, String> {
    kept.and_then(|dir| std::fs::read_to_string(dir.join(PREFIXES)).ok())
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// One watcher. Dropping it stops the poller if it was the last.
pub struct Subscription {
    work: Arc<Inner>,
    changes: watch::Receiver<Arc<Snapshot>>,
}

impl Subscription {
    /// The snapshot, first as it is and then each time it changes.
    /// Cancel-safe.
    pub async fn next(&mut self) -> Arc<Snapshot> {
        // Never an error: the sender lives in `work`, which this holds.
        let _ = self.changes.changed().await;
        self.changes.borrow_and_update().clone()
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let mut poll = self.work.poll.lock().unwrap();
        poll.watchers -= 1;
        if poll.watchers == 0
            && let Some(task) = poll.task.take()
        {
            // Kills a read in flight too: gh and bd are kill_on_drop.
            task.abort();
        }
    }
}

/// Looks at every project concurrently, at once and then each [`LOOK`] or
/// when a refresh is asked, publishing each as it arrives, until aborted.
/// The stores' manifests are looked at every round; GitHub is read in the
/// first round (unless read within [`EVERY`]) and in a refresh's.
async fn rounds(work: Arc<Inner>) {
    let mut attempts: HashMap<usize, Attempt> = HashMap::new();
    let mut github = github_wait(&work).is_zero();
    loop {
        let requested = work.poll.lock().unwrap().refresh;
        let refreshing = requested > *work.refreshed.borrow();
        if refreshing {
            github = true;
            // Every store is looked at again: one whose marker moved, or
            // that has none, or that failed, is read, and its failures
            // before this count no more.
            attempts.clear();
        }
        let mut jobs = Vec::new();
        let mut due_stores = Vec::new();
        for (index, project) in work.config.projects.iter().enumerate() {
            match project {
                Project::GitHub(_) if !github => {}
                Project::GitHub(_) => jobs.push((index, project, None)),
                Project::Beads(store) => {
                    let marker = beads::marker(&store.folder);
                    let unseen = marker.as_ref().err().cloned();
                    let last = attempts.get(&index);
                    let due = is_due(last, &marker, Instant::now())
                        || last.is_some_and(|last| last.failures > 0)
                            && (work.read_at(&store.folder, marker.as_deref().ok())).is_some();
                    let attempt = Attempt::after(attempts.remove(&index), marker);
                    attempts.insert(index, attempt);
                    if !due {
                        work.snapshot.send_if_modified(|snapshot| {
                            let ProjectView::Beads(view) =
                                &mut Arc::make_mut(snapshot).projects[index]
                            else {
                                unreachable!("views follow the configuration")
                            };
                            let changed = view.unwatched != unseen;
                            view.unwatched = unseen;
                            changed
                        });
                        continue;
                    }
                    due_stores.push(index);
                    jobs.push((index, project, unseen));
                }
            }
        }
        stream::iter(jobs)
            .for_each_concurrent(READ_CONCURRENCY, |(index, project, unseen)| {
                let work = &work;
                async move {
                    match project {
                        Project::GitHub(repo) => {
                            let read = work.gh.read(repo).await;
                            work.snapshot.send_modify(|snapshot| {
                                let ProjectView::Github(view) =
                                    &mut Arc::make_mut(snapshot).projects[index]
                                else {
                                    unreachable!("views follow the configuration")
                                };
                                match read {
                                    Ok(fresh) => {
                                        view.issues = Some(fresh);
                                        view.synced = Some(unix_ms());
                                        view.error = None;
                                    }
                                    Err(error) => view.error = Some(format!("{error:#}")),
                                }
                            });
                        }
                        Project::Beads(store) => {
                            let read = work.store(&store.folder).await;
                            work.snapshot.send_if_modified(|snapshot| {
                                let ProjectView::Beads(view) =
                                    &mut Arc::make_mut(snapshot).projects[index]
                                else {
                                    unreachable!("views follow the configuration")
                                };
                                let unwatched_changed = view.unwatched != unseen;
                                view.unwatched = unseen;
                                match read {
                                    Ok((items, false))
                                        if view.error.is_none()
                                            && view.items.as_deref() == Some(items.as_slice()) =>
                                    {
                                        unwatched_changed
                                    }
                                    Ok((items, _)) => {
                                        view.items = Some(items.to_vec());
                                        view.synced = Some(unix_ms());
                                        view.error = None;
                                        true
                                    }
                                    Err(error) => {
                                        let error = Some(format!("{error:#}"));
                                        let changed = view.error != error;
                                        view.error = error;
                                        unwatched_changed || changed
                                    }
                                }
                            });
                        }
                    }
                }
            })
            .await;
        let snapshot = work.snapshot.borrow().clone();
        for index in due_stores {
            let view = &snapshot.projects[index];
            let failed = matches!(view, ProjectView::Beads(view) if view.error.is_some());
            let attempt = attempts.get_mut(&index).expect("a store due was attempted");
            attempt.ended(failed, Instant::now());
        }
        if github {
            work.poll.lock().unwrap().last_github = Some(Instant::now());
        }
        if refreshing {
            // Published even when nothing changed: the press is answered.
            work.snapshot
                .send_modify(|snapshot| Arc::make_mut(snapshot).refreshed = requested);
            work.refreshed.send_replace(requested);
        }
        // A refresh is only ever asked for; GitHub is not read on a timer.
        tokio::select! {
            () = tokio::time::sleep(LOOK) => {}
            () = work.refresh.notified() => {}
        }
        github = false;
    }
}

/// How long until GitHub may be read again.
fn github_wait(work: &Inner) -> Duration {
    work.poll
        .lock()
        .unwrap()
        .last_github
        .map_or(Duration::ZERO, |at| EVERY.saturating_sub(at.elapsed()))
}

/// This session's last attempt to read a store.
struct Attempt {
    /// The store's marker then.
    marker: Result<Vec<u8>, String>,
    /// How often in a row its reads at that marker failed.
    failures: u32,
    /// When it is read again although it did not change, after a failure.
    again: Option<Instant>,
}

impl Attempt {
    /// The attempt that follows `last`, at `marker`.
    fn after(last: Option<Attempt>, marker: Result<Vec<u8>, String>) -> Attempt {
        let same = last.filter(|last| last.marker == marker);
        let (failures, again) = same.map_or((0, None), |last| (last.failures, last.again));
        Attempt {
            marker,
            failures,
            again,
        }
    }

    fn ended(&mut self, failed: bool, now: Instant) {
        if !failed {
            (self.failures, self.again) = (0, None);
            return;
        }
        let wait = AGAIN.saturating_mul(1 << self.failures.min(16));
        self.failures += 1;
        self.again = Some(now + wait.min(LONGEST));
    }
}

/// Whether a store is read this round, given this session's last attempt and
/// its marker now: always at a session's first round, then when the marker
/// changed, or once the wait after a failure is over. One without a marker
/// that was read waits for the next session.
fn is_due(last: Option<&Attempt>, marker: &Result<Vec<u8>, String>, now: Instant) -> bool {
    let Some(last) = last else {
        return true;
    };
    let changed = marker.is_ok() && last.marker != *marker;
    changed || last.again.is_some_and(|again| again <= now)
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(all(test, unix))]
pub(super) mod tests {
    use std::path::PathBuf;

    use super::super::beads::PATIENCE;
    use super::*;
    use crate::issues::config::{Repo, Store};

    /// A scratch folder with stand-ins for gh and bd that log their
    /// arguments and answer with a recorded fixture, or fail as the real
    /// ones do, and a project folder holding a store whose manifest a test
    /// can change.
    pub(in crate::issues) struct Fake {
        pub dir: PathBuf,
    }

    impl Fake {
        pub fn new(test: &str, gh: &str, bd: &str) -> Fake {
            let dir = std::env::temp_dir().join(format!("ahjo-179-{test}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            ahjo_testkit::beads::store(&dir.join("store"), "tst");
            let fake = Fake { dir };
            for (name, log, answer) in [("gh", "$4 $6", gh), ("bd", "$*", bd)] {
                ahjo_testkit::tmux::write_script(
                    &fake.dir.join(name),
                    format!(
                        "#!/bin/sh\necho \"{log}\" >> '{}/{name}.runs'\n{answer}\n",
                        fake.dir.display()
                    ),
                );
            }
            fake
        }

        fn with_held_github(test: &str, gh: &str, bd: &str) -> Fake {
            let gate = r#"while [ ! -f "${0%/*}/release-gh" ]; do sleep 0.01; done"#;
            Fake::new(test, &format!("{gate}\n{gh}"), bd)
        }

        fn release_github(&self) {
            std::fs::write(self.dir.join("release-gh"), "").unwrap();
        }

        /// The store changes, as a write through bd changes it.
        pub fn touch(&self) {
            ahjo_testkit::beads::changed(&self.dir.join("store"));
        }

        pub fn store(&self) -> String {
            self.dir.join("store").display().to_string()
        }

        pub fn work(&self, projects: Vec<Project>) -> Issues {
            Issues::new(
                Config {
                    projects,
                    ..Config::default()
                },
                "n1",
                Gh::new(self.dir.join("gh").display().to_string()),
                Bd::new(self.dir.join("bd").display().to_string()),
            )
        }

        pub fn runs(&self, tool: &str) -> Vec<String> {
            std::fs::read_to_string(self.dir.join(format!("{tool}.runs")))
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    pub(in crate::issues) fn fixture(name: &str) -> String {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/work/");
        format!("cat '{path}{name}'")
    }

    fn ahjo() -> Project {
        Project::GitHub(Repo {
            name: "example-owner/ahjo".into(),
            checkout: Some("~/ahjo".into()),
        })
    }

    fn repo(snapshot: &Snapshot, index: usize) -> &RepoView {
        match &snapshot.projects[index] {
            ProjectView::Github(view) => view,
            ProjectView::Beads(_) => panic!("not a repository"),
        }
    }

    fn store(snapshot: &Snapshot, index: usize) -> &StoreView {
        match &snapshot.projects[index] {
            ProjectView::Beads(view) => view,
            ProjectView::Github(_) => panic!("not a store"),
        }
    }

    #[tokio::test]
    async fn twenty_one_slow_stores_overlap_with_a_bounded_number_of_processes() {
        let fixture = fixture("beads.json");
        let fake = Fake::new(
            "parallel-stores",
            "exit 1",
            &format!(
                "echo start >> \"$(dirname \"$0\")/overlap\"; sleep 1; echo end >> \"$(dirname \"$0\")/overlap\"; {fixture}"
            ),
        );
        let mut projects = Vec::new();
        for i in 0..21 {
            let folder = fake.dir.join(format!("store-{i}"));
            ahjo_testkit::beads::store(&folder, "tst");
            projects.push(Project::Beads(Store {
                folder: folder.display().to_string(),
            }));
        }
        let work = fake.work(projects);
        let mut watching = work.subscribe();
        let start = Instant::now();
        tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                let snapshot = watching.next().await;
                if snapshot
                    .projects
                    .iter()
                    .all(|p| matches!(p, ProjectView::Beads(s) if s.items.is_some()))
                {
                    break;
                }
            }
        })
        .await
        .expect("21 one-second stores should not read serially");
        let elapsed = start.elapsed();
        let log = std::fs::read_to_string(fake.dir.join("overlap")).unwrap();
        let (mut running, mut peak, mut finished) = (0, 0, 0);
        for line in log.lines() {
            match line {
                "start" => {
                    running += 1;
                    peak = peak.max(running);
                }
                "end" => {
                    running -= 1;
                    finished += 1;
                }
                _ => panic!("unexpected fake-bd event: {line}"),
            }
        }
        assert_eq!(finished, 21);
        assert!(
            peak > 1 && peak <= READ_CONCURRENCY,
            "peak {peak}, elapsed {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn reads_only_while_watched() {
        let fake = Fake::with_held_github("watched", &fixture("ahjo.json"), &fixture("beads.json"));
        let work = fake.work(vec![
            ahjo(),
            Project::Beads(Store {
                folder: fake.store(),
            }),
        ]);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            fake.runs("gh").is_empty() && fake.runs("bd").is_empty(),
            "read with nobody watching"
        );

        let mut watching = work.subscribe();
        let first = watching.next().await;
        assert_eq!(repo(&first, 0).checkout.as_deref(), Some("~/ahjo"));
        assert_eq!(store(&first, 1).items, None);
        let mut read = watching.next().await;
        // The store can publish on its own while the repo is still reading.
        // Exercise that order every time.
        while store(&read, 1).items.is_none() {
            read = watching.next().await;
        }
        assert_eq!(repo(&read, 0).synced, None);
        fake.release_github();
        while repo(&read, 0).synced.is_none() {
            read = watching.next().await;
        }
        assert_eq!(fake.runs("gh"), vec!["owner=example-owner name=ahjo"]);
        assert_eq!(fake.runs("bd"), vec!["--json list --status all --limit 0"]);
        assert!(repo(&read, 0).synced.is_some());
        assert_eq!(repo(&read, 0).issues.as_ref().unwrap().open_issues, 15);
        assert_eq!(store(&read, 1).items.as_ref().unwrap().len(), 4);

        drop(watching);
        assert!(work.0.poll.lock().unwrap().task.is_none());
        // Back within a round: the snapshot at once, GitHub not again until
        // due, and the store, unchanged, not read again.
        let mut again = work.subscribe();
        let snapshot = again.next().await;
        assert_eq!(repo(&snapshot, 0).issues.as_ref().unwrap().open_issues, 15);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(fake.runs("gh").len(), 1);
        assert_eq!(fake.runs("bd").len(), 1);
    }

    #[tokio::test]
    async fn reads_a_store_again_only_after_it_changed() {
        let fake = Fake::new("changed", "exit 1", &fixture("beads.json"));
        let folder = fake.store();
        let work = fake.work(vec![Project::Beads(Store {
            folder: folder.clone(),
        })]);
        let (items, read) = work.0.store(&folder).await.unwrap();
        assert!(read && items.len() == 4);
        assert!(
            !work.0.store(&folder).await.unwrap().1,
            "unchanged: no read"
        );
        fake.touch();
        assert!(
            work.0.store(&folder).await.unwrap().1,
            "changed: read again"
        );
        assert_eq!(fake.runs("bd").len(), 2);
    }

    /// ahjo-2czp: a comment's answer and the watchers' round read a store at
    /// once, and the read that could not be kept was lost.
    #[tokio::test]
    async fn a_read_that_cannot_be_kept_is_told_and_two_at_once_are_both_kept() {
        let fake = Fake::new("unkept", "exit 1", &fixture("beads.json"));
        let keeping = |kept: PathBuf| {
            Issues::keeping(
                Config::default(),
                "n1",
                Gh::new("/nonexistent/gh-must-not-run"),
                Bd::new(fake.dir.join("bd").display().to_string()),
                Some(kept),
            )
        };
        let blocked = fake.dir.join("a-file");
        std::fs::write(&blocked, "").unwrap();
        let (items, read) = keeping(blocked).0.store(&fake.store()).await.unwrap();
        assert!(read && items.len() == 4);

        let work = keeping(fake.dir.join("kept"));
        let together = std::sync::Barrier::new(4);
        // Looked at after all of them: one that stops leaves the rest waiting.
        let failed = Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..25 {
                        together.wait();
                        let kept = work.0.keep_read("a", b"m", "[]");
                        failed.lock().unwrap().extend(kept.err());
                    }
                });
            }
        });
        let failed = failed.into_inner().unwrap();
        assert!(failed.is_empty(), "{failed:?}");
        assert_eq!(work.0.kept_read("a", b"m").as_deref(), Some("[]"));
    }

    #[tokio::test]
    async fn a_refresh_or_a_restart_reads_only_the_stores_that_changed() {
        let fake = Fake::new("kept", "exit 1", &fixture("beads.json"));
        let projects = vec![Project::Beads(Store {
            folder: fake.store(),
        })];
        let start = || {
            Issues::keeping(
                Config {
                    projects: projects.clone(),
                    ..Config::default()
                },
                "n1",
                Gh::new(fake.dir.join("gh").display().to_string()),
                Bd::new(fake.dir.join("bd").display().to_string()),
                Some(fake.dir.join("kept")),
            )
        };
        let read = |work: &Issues| {
            let work = work.clone();
            async move {
                let _watching = work.subscribe();
                let requested = work.refresh();
                let snapshot = work.refreshed(requested).await;
                assert_eq!(snapshot.refreshed, requested, "the press is answered");
                store(&snapshot, 0).items.as_ref().map(Vec::len)
            }
        };
        let work = start();
        assert_eq!(read(&work).await, Some(4));
        assert_eq!(read(&work).await, Some(4));
        assert_eq!(fake.runs("bd").len(), 1, "an unchanged store is not read");
        fake.touch();
        assert_eq!(read(&work).await, Some(4));
        assert_eq!(fake.runs("bd").len(), 2, "a changed store is read");
        drop(work);
        // A node that starts again takes the kept read while it holds.
        assert_eq!(read(&start()).await, Some(4));
        assert_eq!(fake.runs("bd").len(), 2, "a restart reads nothing new");
        fake.touch();
        assert_eq!(read(&start()).await, Some(4));
        assert_eq!(fake.runs("bd").len(), 3, "nor misses a change");
    }

    /// ahjo-k1dq.18: bd takes a second and more to print a large store, so
    /// an answer that waited for it took as long.
    #[tokio::test]
    async fn an_answer_does_not_wait_out_a_changed_store_and_says_it_is_behind() {
        let fake = Fake::new(
            "held-store",
            "exit 1",
            r#"while [ -f "${0%/*}/hold" ]; do sleep 0.01; done; cat items.json"#,
        );
        let write = |status: &str| {
            let item = format!(
                r#"[{{"id":"tst-1","title":"Task","status":"{status}","created_at":"2026-11-01T00:00:00Z","updated_at":"2026-11-01T00:00:00Z"}}]"#
            );
            std::fs::write(fake.dir.join("store/items.json"), item).unwrap();
        };
        let hold = fake.dir.join("hold");
        let work = fake.work(vec![Project::Beads(Store {
            folder: fake.store(),
        })]);
        let told = |reading: &Reading| {
            let items = store(&reading.snapshot, 0).items.as_ref().unwrap();
            (items[0].status.clone(), reading.earlier.clone())
        };
        // Nothing earlier to tell: the first answer waits, a later page's too.
        write("open");
        std::fs::write(&hold, "").unwrap();
        let mut first = Box::pin(work.reading(true));
        let waited = tokio::time::timeout(PATIENCE * 2, &mut first).await;
        assert!(waited.is_err(), "answered from a store never read");
        std::fs::remove_file(&hold).unwrap();
        assert_eq!(told(&first.await), ("open".into(), vec![]));

        write("closed");
        fake.touch();
        std::fs::write(&hold, "").unwrap();
        let behind = ("open".to_owned(), vec![fake.store()]);
        for later_page in [false, true, false] {
            assert_eq!(told(&work.reading(later_page).await), behind);
        }
        // The reading the first of them began goes on, and is the only one.
        assert_eq!(fake.runs("bd").len(), 2);
        std::fs::remove_file(&hold).unwrap();
        let now = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let reading = work.reading(false).await;
                if reading.earlier.is_empty() {
                    break told(&reading);
                }
            }
        });
        assert_eq!(now.await.unwrap(), ("closed".into(), vec![]));
        assert_eq!(fake.runs("bd").len(), 2);
    }

    #[tokio::test]
    async fn an_answer_with_a_repository_waits_for_github() {
        let fake = Fake::with_held_github("answer", &fixture("ahjo.json"), "exit 1");
        let work = fake.work(vec![ahjo()]);
        let mut answer = Box::pin(work.reading(false));
        let waited = tokio::time::timeout(PATIENCE * 2, &mut answer).await;
        assert!(waited.is_err(), "answered before GitHub did");
        fake.release_github();
        let reading = answer.await;
        assert!(repo(&reading.snapshot, 0).synced.is_some());
        assert_eq!(reading.earlier, Vec::<String>::new());
    }

    #[tokio::test]
    async fn a_changed_marker_publishes_even_if_an_item_lookup_already_filled_the_cache() {
        let fake = Fake::new("marker-after-lookup", "exit 1", "cat items.json");
        let items = fake.dir.join("store/items.json");
        let data = |status: &str| {
            format!(
                r#"[{{"id":"tst-1","title":"Task","status":"{status}","created_at":"2026-11-01T00:00:00Z","updated_at":"2026-11-01T00:00:00Z"}}]"#
            )
        };
        std::fs::write(&items, data("open")).unwrap();
        let work = fake.work(vec![Project::Beads(Store {
            folder: fake.store(),
        })]);
        let mut watching = work.subscribe();
        while store(&*watching.next().await, 0).items.is_none() {}
        tokio::task::yield_now().await;
        tokio::time::pause();
        tokio::time::advance(LOOK).await;
        tokio::task::yield_now().await;
        assert_eq!(
            fake.runs("bd").len(),
            1,
            "unchanged marker does not read bd"
        );
        std::fs::write(&items, data("closed")).unwrap();
        fake.touch();
        let snapshot = watching.changes.borrow_and_update().clone();
        let mut fresh = store(&snapshot, 0).items.as_ref().unwrap().clone();
        fresh[0].status = "closed".into();
        work.0.stores.lock().unwrap().insert(
            fake.store(),
            Read {
                marker: Some(beads::marker(&fake.store()).unwrap()),
                items: Arc::new(fresh),
            },
        );
        tokio::time::advance(LOOK).await;
        tokio::time::timeout(LOOK * 2, async {
            loop {
                let changed = watching.next().await;
                if store(&changed, 0).items.as_ref().unwrap()[0].status == "closed" {
                    break;
                }
            }
        })
        .await
        .expect("the marker publishes the cached change");
        assert_eq!(
            fake.runs("bd").len(),
            1,
            "the cached lookup supplies the changed snapshot without another read"
        );
        tokio::time::resume();
    }

    #[tokio::test]
    async fn a_failed_read_keeps_what_was_read_and_says_why() {
        let fake = Fake::with_held_github(
            "failed",
            "echo 'gh: HTTP 504' >&2; exit 1",
            "echo 'Error: database locked' >&2; exit 1",
        );
        let work = fake.work(vec![
            ahjo(),
            Project::Beads(Store {
                folder: fake.store(),
            }),
        ]);
        let mut watching = work.subscribe();
        let mut read = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let snapshot = watching.next().await;
                if store(&snapshot, 1).error.is_some() {
                    break snapshot;
                }
            }
        })
        .await
        .expect("the Beads error is published while GitHub is still reading");
        assert_eq!(repo(&read, 0).error, None);
        fake.release_github();
        while repo(&read, 0).error.is_none() {
            read = watching.next().await;
        }
        assert_eq!(repo(&read, 0).error.as_deref(), Some("HTTP 504"));
        assert_eq!(repo(&read, 0).synced, None);
        // A store that failed shows as failed, never as an empty store.
        assert_eq!(store(&read, 1).error.as_deref(), Some("database locked"));
        assert_eq!(store(&read, 1).items, None);
    }

    #[test]
    fn a_store_is_read_again_when_its_marker_changes_or_after_a_failure() {
        let one: Result<Vec<u8>, String> = Ok(b"one".to_vec());
        let two: Result<Vec<u8>, String> = Ok(b"two".to_vec());
        let none: Result<Vec<u8>, String> = Err("no manifest".into());
        let start = Instant::now();
        let read = |marker: &Result<Vec<u8>, String>| Attempt::after(None, marker.clone());
        let due = |last: &Attempt, marker| is_due(Some(last), marker, start + LONGEST);
        assert!(
            is_due(None, &one, start) && is_due(None, &none, start),
            "a session's first round"
        );
        assert!(!due(&read(&one), &one), "unchanged");
        assert!(due(&read(&one), &two), "written");
        assert!(due(&read(&none), &one), "a manifest appeared");
        assert!(!due(&read(&none), &none), "no marker: never by itself");
        assert!(!due(&read(&one), &none));

        // One that always fails is tried ever more seldom, but never given up.
        let (mut last, mut now, mut waits) = (read(&one), start, vec![]);
        for _ in 0..40 {
            last.ended(true, now);
            let wait = last.again.unwrap() - now;
            assert!(!is_due(Some(&last), &one, now + wait - LOOK));
            now += wait;
            assert!(is_due(Some(&last), &one, now));
            last = Attempt::after(Some(last), one.clone());
            waits.push(wait);
        }
        assert_eq!(waits[..3], [AGAIN, AGAIN * 2, AGAIN * 4]);
        assert!(waits.is_sorted() && waits[39] == LONGEST, "{waits:?}");
        // Another change starts over, and so does a read that succeeds.
        let mut changed = Attempt::after(Some(last), two.clone());
        assert!(!is_due(Some(&changed), &two, now + LONGEST));
        changed.ended(true, now);
        assert_eq!(changed.again, Some(now + AGAIN));
        changed.ended(false, now);
        assert!(!is_due(Some(&changed), &two, now + LONGEST));
    }

    /// ahjo-d3he: bd was only busy, and the page kept the error and the old
    /// Beads until the store changed.
    #[tokio::test]
    async fn a_store_whose_read_failed_is_read_again_or_taken_from_another_read() {
        for another_reads in [false, true] {
            let answer = format!(
                r#"if [ -f "${{0%/*}}/busy" ]; then echo 'Error: database locked' >&2; exit 1; fi; {}"#,
                fixture("beads.json")
            );
            let fake = Fake::new(&format!("again-{another_reads}"), "exit 1", &answer);
            std::fs::write(fake.dir.join("busy"), "").unwrap();
            let work = fake.work(vec![Project::Beads(Store {
                folder: fake.store(),
            })]);
            let mut watching = work.subscribe();
            while store(&*watching.next().await, 0).error.is_none() {}
            std::fs::remove_file(fake.dir.join("busy")).unwrap();
            if another_reads {
                work.0.store(&fake.store()).await.unwrap();
            }
            // The round's own look first notes that the read failed.
            tokio::task::yield_now().await;
            tokio::time::pause();
            let paused = Instant::now();
            if !another_reads {
                // bd is run, which takes real time.
                tokio::time::advance(AGAIN + LOOK).await;
                tokio::time::resume();
            }
            let shown = tokio::time::timeout(Duration::from_secs(8), async {
                loop {
                    let snapshot = watching.next().await;
                    if store(&snapshot, 0).items.is_some() {
                        break snapshot;
                    }
                }
            })
            .await
            .expect("the page kept the failed read");
            // The paused clock goes from one timer to the next.
            assert!(!another_reads || paused.elapsed() <= LOOK);
            assert_eq!(store(&shown, 0).error, None);
            assert_eq!(store(&shown, 0).items.as_ref().unwrap().len(), 4);
            assert_eq!(fake.runs("bd").len(), 2, "{another_reads}");
        }
    }

    /// A refresh starts the waits over: one pressed during an outage does
    /// not put off the next try by itself.
    #[tokio::test]
    async fn a_refresh_while_reads_fail_lengthens_no_wait() {
        let fake = Fake::new("outage", "exit 1", "exit 1");
        let work = fake.work(vec![Project::Beads(Store {
            folder: fake.store(),
        })]);
        let mut watching = work.subscribe();
        while store(&*watching.next().await, 0).error.is_none() {}
        for _ in 0..2 {
            work.refreshed(work.refresh()).await;
        }
        assert_eq!(fake.runs("bd").len(), 3);
        tokio::task::yield_now().await;
        tokio::time::pause();
        tokio::time::advance(AGAIN + LOOK).await;
        tokio::time::resume();
        tokio::time::timeout(Duration::from_secs(8), async {
            while fake.runs("bd").len() < 4 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the refreshes put the next try off");
    }

    /// An answer that makes no sense was kept, and every read after it of the
    /// same store took it from there.
    #[tokio::test]
    async fn an_answer_that_does_not_parse_is_not_kept() {
        let answer = format!(
            r#"if [ -f "${{0%/*}}/odd" ]; then echo '[{{"id": 7}}]'; exit 0; fi; {}"#,
            fixture("beads.json")
        );
        let fake = Fake::new("odd-answer", "exit 1", &answer);
        let work = Issues::keeping(
            Config::default(),
            "n1",
            Gh::new("/nonexistent/gh-must-not-run"),
            Bd::new(fake.dir.join("bd").display().to_string()),
            Some(fake.dir.join("kept")),
        );
        std::fs::write(fake.dir.join("odd"), "").unwrap();
        assert!(work.0.store(&fake.store()).await.is_err());
        std::fs::remove_file(fake.dir.join("odd")).unwrap();
        // One that an older node kept is passed over too.
        let marker = beads::marker(&fake.store()).unwrap();
        assert_eq!(work.0.kept_read(&fake.store(), &marker), None);
        work.0.keep_read(&fake.store(), &marker, "[{").unwrap();
        let (items, read) = work.0.store(&fake.store()).await.unwrap();
        assert!(read && items.len() == 4);
        assert_eq!(fake.runs("bd").len(), 2);
    }

    #[tokio::test]
    async fn a_store_without_a_manifest_is_read_once_per_watch_and_says_so() {
        let fake = Fake::new("unwatched", "exit 1", &fixture("beads.json"));
        std::fs::remove_dir_all(fake.dir.join("store/.beads/embeddeddolt")).unwrap();
        let work = fake.work(vec![Project::Beads(Store {
            folder: fake.store(),
        })]);
        let mut watching = work.subscribe();
        let mut read = watching.next().await;
        while store(&read, 0).items.is_none() {
            read = watching.next().await;
        }
        let unwatched = store(&read, 0).unwatched.as_deref().unwrap();
        assert!(unwatched.contains("no Dolt manifest"), "{unwatched}");
        assert_eq!(fake.runs("bd").len(), 1);
        // A store that keeps its manifest beside a Dolt server is watched.
        std::fs::create_dir_all(fake.dir.join("store/.beads/dolt/tst/.dolt/noms")).unwrap();
        std::fs::write(
            fake.dir.join("store/.beads/dolt/tst/.dolt/noms/manifest"),
            "m",
        )
        .unwrap();
        assert!(beads::marker(&fake.store()).is_ok());
    }

    /// Watching anew reads a store at once, even right after GitHub was
    /// read, which waits for its round.
    #[tokio::test]
    async fn a_new_watch_reads_the_stores_at_once() {
        let fake = Fake::new("rewatch", &fixture("ahjo.json"), &fixture("beads.json"));
        std::fs::remove_dir_all(fake.dir.join("store/.beads/embeddeddolt")).unwrap();
        let work = fake.work(vec![
            ahjo(),
            Project::Beads(Store {
                folder: fake.store(),
            }),
        ]);
        let mut watching = work.subscribe();
        let mut read = watching.next().await;
        while store(&read, 1).items.is_none() || repo(&read, 0).synced.is_none() {
            read = watching.next().await;
        }
        drop(watching);

        let mut again = work.subscribe();
        again.next().await;
        // Waiting for GitHub's round would take the rest of its minute.
        let read_again = async {
            while fake.runs("bd").len() < 2 {
                again.next().await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), read_again)
            .await
            .expect("the store was not read when watching started");
        assert_eq!(fake.runs("bd").len(), 2);
        assert_eq!(fake.runs("gh").len(), 1, "GitHub read again before due");
    }

    #[tokio::test]
    async fn github_is_read_again_on_a_refresh_and_never_on_a_timer() {
        let fake = Fake::new("refresh", &fixture("ahjo.json"), &fixture("beads.json"));
        let work = fake.work(vec![ahjo()]);
        let mut watching = work.subscribe();
        let mut read = watching.next().await;
        while repo(&read, 0).synced.is_none() {
            read = watching.next().await;
        }
        assert_eq!(fake.runs("gh").len(), 1);

        // Rounds pass while the tab stays open: GitHub is not read again.
        tokio::time::pause();
        for _ in 0..3 {
            tokio::time::advance(EVERY).await;
            tokio::task::yield_now().await;
        }
        tokio::time::resume();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(fake.runs("gh").len(), 1, "GitHub read on a timer");

        work.refresh();
        let read_again = async {
            while fake.runs("gh").len() < 2 {
                watching.next().await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), read_again)
            .await
            .expect("a refresh did not read GitHub");
    }

    #[tokio::test]
    async fn no_projects_means_no_poller() {
        let work = Issues::default();
        let mut watching = work.subscribe();
        assert!(watching.next().await.projects.is_empty());
        assert!(work.0.poll.lock().unwrap().task.is_none());
    }
}

#[cfg(all(test, unix))]
mod create_tests {
    use super::super::config::Repo;
    use super::tests::Fake;
    use super::*;
    use ahjo_issue_contract::Create;

    #[tokio::test]
    async fn creates_github_and_reports_tracker_and_project_errors() {
        let fake = Fake::new(
            "create",
            "printf '%s\\n' \"$@\" > \"$(dirname \"$0\")/args\"; cat > \"$(dirname \"$0\")/body\"; echo https://github.com/o/r/issues/42",
            "echo database-broken >&2; exit 1",
        );
        let work = fake.work(vec![
            Project::GitHub(Repo {
                name: "o/r".into(),
                checkout: None,
            }),
            Project::Beads(super::super::config::Store {
                folder: fake.store(),
            }),
        ]);
        let mut request = Create {
            project: "o/r".into(),
            title: "T".into(),
            description: "D".into(),
            kind: "task".into(),
            acceptance: None,
            notes: None,
            design: None,
        };
        assert_eq!(work.create(&request).await.unwrap(), "gh:o/r#42");
        assert_eq!(
            std::fs::read_to_string(fake.dir.join("args")).unwrap(),
            "issue\ncreate\n--repo\no/r\n--title\nT\n--body-file\n-\n"
        );
        assert_eq!(std::fs::read_to_string(fake.dir.join("body")).unwrap(), "D");
        request.project = "missing".into();
        assert_eq!(
            work.create(&request).await.unwrap_err().code,
            "unknown_project"
        );
        request.project = fake.store();
        let error = work.create(&request).await.unwrap_err();
        assert_eq!(error.code, "tracker_error");
        assert!(error.message.contains("database-broken"));
    }

    #[test]
    fn a_project_is_found_by_its_name_or_an_unambiguous_last_part() {
        let fake = Fake::new("project-names", "exit 1", "exit 1");
        let beads = |folder: &str| {
            Project::Beads(super::super::config::Store {
                folder: folder.into(),
            })
        };
        let github = |name: &str| {
            Project::GitHub(Repo {
                name: name.into(),
                checkout: None,
            })
        };
        let work = fake.work(vec![
            beads("/srv/ahjo"),
            beads("/srv/games/korpi"),
            beads("/srv/korpi-old/korpi"),
            github("o/r"),
        ]);
        let found = |written: &str| work.project(written).map(|p| p.name().to_owned());
        assert_eq!(found("/srv/ahjo").unwrap(), "/srv/ahjo");
        assert_eq!(found("ahjo").unwrap(), "/srv/ahjo");
        assert_eq!(found("ahjo/").unwrap(), "/srv/ahjo");
        assert_eq!(found("r").unwrap(), "o/r");
        assert_eq!(found("/srv/games/korpi").unwrap(), "/srv/games/korpi");
        let ambiguous = found("korpi").unwrap_err();
        assert_eq!(ambiguous.code, "ambiguous_project");
        assert!(
            ambiguous.message.contains("/srv/korpi-old/korpi"),
            "{ambiguous}"
        );
        let unknown = found("hj").unwrap_err();
        assert_eq!(unknown.code, "unknown_project");
        assert!(unknown.message.contains("/srv/ahjo, "), "{unknown}");
    }
}
