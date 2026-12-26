//! Owns the relay state directory and its concurrent runs.
use crate::{BindingsSnapshot, Executor, Harnesses, Ledger, RunEvent, Store, run_admission};
use ahjo_relay_model::{Finding, RunProjection, RunSessionSummary, RunStart, RunSummary};
use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Clone, Debug, Default)]
pub struct RunSettings {
    pub run_workspace_root: Option<PathBuf>,
    pub repositories: BTreeMap<String, PathBuf>,
    pub claude_transcripts: Option<PathBuf>,
    pub codex_transcripts: Option<PathBuf>,
    pub pi_transcripts: Option<PathBuf>,
    /// This node's environment as a step's `node` names it,
    /// `<node>/<environment>`; a step naming another runs there.
    pub environment: String,
    /// Told each time a run blocks, with the run as it then stands and why.
    pub on_block: Option<OnBlock>,
}
/// What a node does when a run blocks: a run waiting on the user is
/// news on its node.
/// It is told by the run's worker, before that ends, and a resume waits for
/// the end: what it calls never resumes the run itself.
#[derive(Clone)]
pub struct OnBlock(pub Arc<Tell>);
/// Hears a blocked run and the reason it blocked.
pub type Tell = dyn Fn(&RunProjection, &str) + Send + Sync;
impl std::fmt::Debug for OnBlock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OnBlock")
    }
}
#[derive(Debug)]
pub enum AdmissionFailure {
    NotFound(String),
    Conflict,
    Invalid(String),
    /// Refused with an error of its own code, such as `invalid_gate_kind`.
    Refused(ahjo_core::Error),
    Findings(Vec<Finding>),
    Io(io::Error),
}
impl From<io::Error> for AdmissionFailure {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl std::fmt::Display for AdmissionFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound(e) | Self::Invalid(e) => write!(f, "{e}"),
            Self::Refused(e) => write!(f, "{}", e.message),
            Self::Conflict => write!(f, "relay changed"),
            Self::Findings(v) => write!(f, "run admission found {} problem(s)", v.len()),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}
impl std::error::Error for AdmissionFailure {}
#[derive(Debug, Default)]
pub(crate) struct Control {
    pub canceled: Arc<AtomicBool>,
    pub stopping: Arc<AtomicBool>,
    pub actor: Mutex<String>,
    pub reason: Mutex<String>,
    pub done: Mutex<bool>,
    pub finished: Condvar,
    pub wake: Mutex<Option<std::sync::mpsc::Sender<()>>>,
    pub workspace: Mutex<()>,
    /// Held while a step's limits are read and its start recorded, so two
    /// starts never share a card's last round.
    pub starts: Mutex<()>,
    /// The relay tokens card's pool while the run's worker works.
    pub tokens: Mutex<Option<Arc<crate::attempt_limits::TokenPool>>>,
    /// Where a limit cut off a dispatch reattached before the worker began,
    /// the stop the worker ends the run with.
    pub limit: Mutex<Option<crate::run_limit::LimitStop>>,
    /// What the worker could not record of how the run ended, and why, for
    /// an abort waiting on it to answer with.
    pub unrecorded: Mutex<Option<String>>,
    /// The worker has nothing to do until it is woken (the run waits on a
    /// gate, say): it reads no flag again before then. Tests wait for it
    /// before they act on a run that waits.
    #[cfg(test)]
    pub idle: AtomicBool,
}
/// What the start could not take up. It refuses to open until a start takes
/// it up, and nothing else does.
#[derive(Default)]
pub(crate) struct SetAside {
    /// Why the `runs` folder could not be listed: then no run was taken up.
    pub folder: Option<String>,
    /// By run id, why its files could not be migrated (ledger_migrate.rs) or
    /// the run not recovered (run_recovery.rs).
    pub runs: BTreeMap<String, String>,
}
pub(crate) struct Inner {
    pub root: PathBuf,
    pub settings: RunSettings,
    lock: File,
    pub executor: Arc<dyn Executor>,
    pub admission: Mutex<()>,
    /// Folder snapshot and publication operations may share a user folder across runs.
    pub folder_workspace: Mutex<()>,
    pub shutting_down: AtomicBool,
    /// Held by each run's worker thread until it has let go of everything
    /// else, its coordinator too, so a shutdown can wait for the last one.
    pub workers: Arc<()>,
    pub controls: Mutex<BTreeMap<String, Arc<Control>>>,
    pub recovered: Mutex<BTreeMap<(String, String), crate::StepResult>>,
    pub set_aside: Mutex<SetAside>,
    pub subscribers: tokio::sync::broadcast::Sender<RunProjection>,
}
impl Drop for Inner {
    fn drop(&mut self) {
        // A concurrent fork can briefly hold a copy of the file descriptor.
        // Once the last coordinator reference is gone, release the writer
        // lock even if that copy has not closed yet.
        let _ = self.lock.unlock();
    }
}
/// Why no run was taken up, without where the folder is, for a chat can read
/// it.
fn unlisted(error: &io::Error) -> String {
    let reason = format!(
        "runs could not be listed when Ahjo started ({error}), so none was taken up; restart Ahjo once the folder can be read"
    );
    eprintln!("ahjo: {reason}");
    reason
}
#[derive(Clone)]
pub struct Coordinator {
    pub(crate) inner: Arc<Inner>,
}
/// The runs a node holds, from [`Coordinator::read_all`], or in short from
/// [`Coordinator::summaries`].
pub struct RunsHeld<Run = RunProjection> {
    /// Those that read, the oldest first.
    pub runs: Vec<Run>,
    /// The id of each that does not, with why.
    pub unread: Vec<(String, crate::Error)>,
}

impl Coordinator {
    /// The repositories this node's config names, which a step may work in.
    pub fn repositories(&self) -> Vec<String> {
        self.inner.settings.repositories.keys().cloned().collect()
    }
    pub fn seats(&self, id: &str) -> Result<Vec<crate::AgentSeat>, crate::Error> {
        (|| -> io::Result<Vec<crate::AgentSeat>> {
            let events = self.ledger(id)?.read().map_err(crate::error::to_io)?;
            let mut seats = self.inner.executor.seats(id).map_err(crate::error::to_io)?;
            for seat in &mut seats {
                if let Some(waiting) = &mut seat.waiting {
                    if let Some(event) = events.iter().rev().find(|event| {
                        event.kind == "seat_state"
                            && event
                                .data
                                .get("dispatch_id")
                                .and_then(|value| value.as_str())
                                == Some(seat.dispatch_id.as_str())
                            && event
                                .data
                                .get("seat_event_seq")
                                .and_then(|value| value.as_u64())
                                == Some(waiting.seq)
                    }) {
                        waiting.seq = event.seq;
                    } else {
                        seat.waiting = None;
                    }
                }
            }
            Ok(seats)
        })()
        .map_err(crate::error::io)
    }
    pub fn open(
        root: impl AsRef<Path>,
        settings: RunSettings,
        executor: Box<dyn Executor>,
    ) -> Result<Self, crate::Error> {
        (|| -> io::Result<Self> {
            let root = root.as_ref();
            if !root.is_absolute()
                || settings
                    .run_workspace_root
                    .as_ref()
                    .is_some_and(|p| !p.is_absolute())
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "state and workspace roots must be absolute",
                ));
            }
            std::fs::create_dir_all(root)?;
            let lock = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(root.join("coordinator.lock"))?;
            lock.try_lock().map_err(|e| {
                io::Error::other(format!(
                    "another coordinator owns this state directory: {e}"
                ))
            })?;
            let runs = root.join("runs");
            let mut set_aside = SetAside::default();
            match std::fs::create_dir_all(&runs)
                .and_then(|()| crate::ledger_migrate::migrate(&runs))
            {
                Ok(refused) => set_aside.runs = refused,
                Err(error) => set_aside.folder = Some(unlisted(&error)),
            }
            crate::run_folder::upgrade(root, &mut set_aside.runs);
            let (subscribers, _) = tokio::sync::broadcast::channel(128);
            let coordinator = Self {
                inner: Arc::new(Inner {
                    root: root.into(),
                    settings,
                    lock,
                    executor: Arc::from(executor),
                    admission: Mutex::new(()),
                    folder_workspace: Mutex::new(()),
                    shutting_down: AtomicBool::new(false),
                    workers: Arc::new(()),
                    controls: Mutex::new(BTreeMap::new()),
                    recovered: Mutex::new(BTreeMap::new()),
                    set_aside: Mutex::new(set_aside),
                    subscribers,
                }),
            };
            if coordinator.listed().is_ok()
                && let Err(error) = coordinator.recover()
            {
                coordinator.inner.set_aside.lock().unwrap().folder = Some(unlisted(&error));
            }
            Ok(coordinator)
        })()
        .map_err(crate::error::io)
    }
    /// Runs a run's worker on its own thread, which [`Self::shutdown`] waits
    /// for to its end.
    pub(crate) fn spawn_worker(&self, work: impl FnOnce() + Send + 'static) {
        let held = self.inner.workers.clone();
        std::thread::spawn(move || {
            work();
            drop(held);
        });
    }
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<RunProjection> {
        self.inner.subscribers.subscribe()
    }
    pub(crate) fn changed(&self, id: &str, seq: u64) {
        if self.inner.subscribers.receiver_count() == 0 {
            return;
        }
        if let Ok(mut events) = self
            .ledger(id)
            .and_then(|ledger| ledger.read().map_err(crate::error::to_io))
        {
            events.truncate(seq as usize);
            if let Ok(projection) = crate::project_run(&events, id) {
                let _ = self.inner.subscribers.send(projection);
            }
        }
    }
    /// Refuses while the start could not list the runs.
    fn listed(&self) -> io::Result<()> {
        match &self.inner.set_aside.lock().unwrap().folder {
            Some(reason) => Err(io::Error::new(io::ErrorKind::InvalidData, reason.clone())),
            None => Ok(()),
        }
    }
    /// Why each thing the start could not take up was set aside, for whoever
    /// tells the user.
    pub fn set_aside(&self) -> Vec<String> {
        let set_aside = self.inner.set_aside.lock().unwrap();
        (set_aside.folder.iter())
            .cloned()
            .chain(
                (set_aside.runs.iter())
                    .map(|(id, why)| format!("run {id} was not taken up: {why}")),
            )
            .collect()
    }
    pub(crate) fn ledger(&self, id: &str) -> io::Result<Ledger> {
        if !id.starts_with("run_") || !id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid run id",
            ));
        }
        self.listed()?;
        if let Some(reason) = self.inner.set_aside.lock().unwrap().runs.get(id) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, reason.clone()));
        }
        Ok(Ledger::new(
            self.inner.root.join("runs").join(format!("{id}.ndjson")),
            id,
        ))
    }
    pub fn run(&self, id: &str) -> Result<RunProjection, crate::Error> {
        let is_run = match self.ledger(id) {
            // A file that cannot be looked at may still be there.
            Ok(ledger) => (ledger.path().try_exists()).map_err(|error| {
                crate::error::io(crate::ledger::unopened(ledger.path(), id, &error))
            })?,
            // An id no run could have is no run either.
            Err(error) => error.kind() != io::ErrorKind::InvalidInput,
        };
        if !is_run {
            return Err(crate::Error::new(
                "not_found",
                format!("there is no run {id:?} on this node; ahjo run list shows its runs"),
            ));
        }
        (|| -> io::Result<RunProjection> {
            crate::project_run(&self.ledger(id)?.read().map_err(crate::error::to_io)?, id)
                .map_err(crate::error::to_io)
        })()
        .map_err(crate::error::io)
    }
    /// The relay as the run froze it when it started: what the run
    /// executes, whatever the editable relay has become since.
    pub fn frozen_relay(&self, id: &str) -> Result<ahjo_relay_model::Relay, crate::Error> {
        (|| -> io::Result<ahjo_relay_model::Relay> {
            let ledger = self.ledger(id)?;
            if !ledger.path().try_exists()? {
                return Err(io::Error::new(io::ErrorKind::NotFound, "run not found"));
            }
            let path = self
                .inner
                .root
                .join("runs")
                .join(format!("{id}.snapshot.toml"));
            let text = crate::fault::text(&path)?;
            ahjo_relay_model::Relay::parse(&text).map_err(|error| {
                let fault = crate::fault::Fault::toml(&text, &error.code);
                let said = fault.said(id, "snapshot.toml", false);
                io::Error::new(io::ErrorKind::InvalidData, said)
            })
        })()
        .map_err(crate::error::io)
    }
    /// The run a start with this client key made, if any. Of a run that
    /// cannot be read its first event alone tells; when that is there and
    /// cannot be understood, the run may be the one, and a second must not
    /// be started.
    fn started_by_request(&self, key: &str) -> Result<Option<String>, AdmissionFailure> {
        use crate::ledger::MadeWith;
        let mut unknown = None;
        for entry in std::fs::read_dir(self.inner.root.join("runs"))? {
            let path = entry?.path();
            let Some(id) = path
                .file_name()
                .and_then(|name| name.to_str()?.strip_suffix(".ndjson"))
            else {
                continue;
            };
            let made_with = match self.run(id) {
                Ok(run) => run.request_id,
                Err(error) if error.code == "not_found" => continue,
                Err(_) => match crate::ledger::made_with(&path) {
                    MadeWith::Key(key) => key,
                    MadeWith::Nothing => continue,
                    MadeWith::Unknown(fault) => {
                        unknown.get_or_insert_with(|| (id.to_owned(), fault));
                        continue;
                    }
                },
            };
            if made_with == key {
                return Ok(Some(id.to_owned()));
            }
        }
        let Some((id, fault)) = unknown else {
            return Ok(None);
        };
        Err(AdmissionFailure::Refused(ahjo_core::Error::new(
            "run_unread",
            format!(
                "nothing was started: {}, so this request_id may have made that run already. \
                 Repair it and restart the node. Only if that run did not do this work, move its \
                 files ({id}.*) out of the relays' runs folder instead, then start again",
                fault.what(&id, "ndjson")
            ),
        )))
    }
    pub fn events(&self, id: &str) -> Result<Vec<ahjo_relay_model::PublicEvent>, crate::Error> {
        (|| -> io::Result<Vec<ahjo_relay_model::PublicEvent>> {
            Ok(self.run(id).map_err(crate::error::to_io)?.events)
        })()
        .map_err(crate::error::io)
    }
    pub fn escalations(&self, id: &str) -> Result<Vec<ahjo_relay_model::Escalation>, crate::Error> {
        (|| -> io::Result<Vec<ahjo_relay_model::Escalation>> {
            Ok(crate::project_escalations(
                &self.ledger(id)?.read().map_err(crate::error::to_io)?,
            ))
        })()
        .map_err(crate::error::io)
    }
    /// Every run that can be read, the oldest first, and each that cannot
    /// with why. No `runs` folder is no runs; one that cannot be listed is
    /// the error, which a chat can read, so it does not say where the folder
    /// is.
    pub fn read_all(&self) -> Result<RunsHeld, crate::Error> {
        self.listed().map_err(crate::error::io)?;
        let mut runs = Vec::new();
        let mut unread = Vec::new();
        let ids = crate::links::names_in(&self.inner.root.join("runs"), ".ndjson")
            .map_err(|error| crate::Error::new("io", format!("runs: {error}")))?;
        for id in ids {
            match self.run(&id) {
                Ok(run) => runs.push(run),
                // Gone since it was listed, or a file no run could have.
                Err(error) if error.code == "not_found" => {}
                Err(error) => unread.push((id, error)),
            }
        }
        runs.sort_by(|a, b| {
            let parse = |value: &str| {
                time::OffsetDateTime::parse(value, &time::format_description::well_known::Rfc3339)
                    .ok()
            };
            (parse(&a.started_at), &a.run_id).cmp(&(parse(&b.started_at), &b.run_id))
        });
        Ok(RunsHeld { runs, unread })
    }
    /// The runs that can be read, in short.
    pub fn list(
        &self,
        relay: Option<&str>,
        needs_you: bool,
    ) -> Result<Vec<RunSummary>, crate::Error> {
        Ok(self.summaries(relay, needs_you)?.runs)
    }
    /// [`Coordinator::list`], with every run that cannot be read: whose it
    /// is, and whether it needs the user, cannot be told.
    pub fn summaries(
        &self,
        relay: Option<&str>,
        needs_you: bool,
    ) -> Result<RunsHeld<RunSummary>, crate::Error> {
        (|| -> io::Result<RunsHeld<RunSummary>> {
            let filter = relay.map(|name| {
                Store::new(&self.inner.root)
                    .resolve(name)
                    .ok()
                    .and_then(|slug| Store::new(&self.inner.root).read_relay(&slug).ok())
                    .map(|m| m.id)
            });
            let RunsHeld { runs, unread } = self.read_all().map_err(crate::error::to_io)?;
            let mut counts = BTreeMap::new();
            let mut summaries = Vec::new();
            for p in runs {
                let number = counts.entry(p.relay_id.clone()).or_insert(0);
                *number += 1;
                if let Some(expected) = &filter
                    && expected.as_ref() != Some(&p.relay_id)
                {
                    continue;
                }
                if needs_you
                    && (p.r#final || !["blocked", "waiting_user"].contains(&p.status.as_str()))
                {
                    continue;
                }
                let text = p
                    .inputs
                    .iter()
                    .find(|i| i.kind == "text")
                    .or_else(|| p.inputs.first())
                    .map(|i| i.value.split_whitespace().collect::<Vec<_>>().join(" "))
                    .unwrap_or_default();
                let mut chars = text.chars();
                let mut excerpt: String = chars.by_ref().take(90).collect();
                if chars.next().is_some() {
                    excerpt = excerpt.chars().take(89).collect();
                    excerpt.push('…');
                }
                let mut sessions: Vec<RunSessionSummary> = Vec::new();
                if !p.r#final {
                    for event in &p.events {
                        if event.kind == "seat_created"
                            && !event.session_name.is_empty()
                            && !event.card_id.is_empty()
                        {
                            if !sessions
                                .iter()
                                .any(|s| s.session_name == event.session_name)
                            {
                                sessions.push(RunSessionSummary {
                                    session_name: event.session_name.clone(),
                                    step_id: event.card_id.clone(),
                                    seat_id: event.seat_id.clone(),
                                });
                            }
                        } else if event.kind == "seat_cleanup"
                            && ["ended", "gone", "kept"].contains(&event.outcome.as_str())
                        {
                            sessions.retain(|s| s.session_name != event.session_name);
                        }
                    }
                }
                summaries.push(RunSummary {
                    run_id: p.run_id,
                    number: *number,
                    status: p.status,
                    r#final: p.r#final,
                    relay_slug: p.relay_slug,
                    relay_id: p.relay_id,
                    relay_rev: p.relay_rev,
                    input_card_id: p.input_card_id,
                    issue: p.issue,
                    event_count: p.event_count,
                    resume_allowed: p.resume_allowed,
                    resume_policy: p.resume_policy,
                    block_code: p.block_code,
                    started_by: p.started_by,
                    started_at: p.started_at,
                    updated_at: p.updated_at,
                    input_excerpt: excerpt,
                    outputs: p.outputs,
                    sessions,
                });
            }
            Ok(RunsHeld {
                runs: summaries,
                unread,
            })
        })()
        .map_err(crate::error::io)
    }
    pub fn start_relay(&self, request: RunStart) -> Result<String, AdmissionFailure> {
        self.start(request, false, false)
    }
    pub fn start_step(&self, request: RunStart) -> Result<String, AdmissionFailure> {
        self.start(request, true, false)
    }
    /// Starts a relay as a node did before nobody could put the user on a
    /// gate: a gate the user decides is not refused. Tests use it to make
    /// the runs such a node left waiting, which this node still carries to
    /// their end.
    #[cfg(any(test, feature = "old-node-runs"))]
    pub fn start_relay_as_old_node(&self, request: RunStart) -> Result<String, AdmissionFailure> {
        let id = self.start(request, false, true)?;
        // Its run resumes as that node's did, too.
        std::fs::write(self.old_node_run(&id), "")?;
        Ok(id)
    }
    #[cfg(any(test, feature = "old-node-runs"))]
    fn old_node_run(&self, id: &str) -> PathBuf {
        self.inner.root.join("runs").join(format!("{id}.old-node"))
    }
    /// Whether an older node started this run: it resumes without refusing
    /// a gate the user decides.
    #[cfg(any(test, feature = "old-node-runs"))]
    pub(crate) fn run_made_by_old_node(&self, id: &str) -> bool {
        self.made_by_old_node() || self.old_node_run(id).exists()
    }
    #[cfg(not(any(test, feature = "old-node-runs")))]
    pub(crate) fn run_made_by_old_node(&self, _id: &str) -> bool {
        false
    }
    /// Whether a test made this state directory as a node did before
    /// nobody could put the user on a gate (an `old-node-runs` file in it):
    /// its runs start as that node's did. Tests that drive a run through a
    /// node, where they cannot call [`Self::start_relay_as_old_node`], use
    /// it.
    #[cfg(any(test, feature = "old-node-runs"))]
    fn made_by_old_node(&self) -> bool {
        self.inner.root.join("old-node-runs").exists()
    }
    #[cfg(not(any(test, feature = "old-node-runs")))]
    fn made_by_old_node(&self) -> bool {
        false
    }
    fn start(
        &self,
        mut request: RunStart,
        single: bool,
        old_node: bool,
    ) -> Result<String, AdmissionFailure> {
        let _admission = self.inner.admission.lock().unwrap();
        if self.inner.shutting_down.load(Ordering::Acquire) {
            return Err(AdmissionFailure::Invalid(
                "coordinator is shutting down".into(),
            ));
        }
        self.listed()?;
        // Admission is serialized, so a repeat of a start still being
        // admitted waits here and then finds the run it made.
        if !request.request_id.is_empty()
            && let Some(id) = self.started_by_request(&request.request_id)?
        {
            return Ok(id);
        }
        let store = Store::new(&self.inner.root);
        let slug = store
            .resolve(&request.relay)
            .map_err(|e| AdmissionFailure::NotFound(e.to_string()))?;
        let locks = crate::write::locks(&self.inner.root, &format!("relay:{slug}"));
        let _references = locks.references.read().unwrap();
        let _document = locks.document.lock().unwrap();
        let edit = store
            .relay_edit(&slug)
            .map_err(|e| AdmissionFailure::NotFound(e.to_string()))?;
        let relay = edit.relay;
        // A one-step run never reaches a gate, so only a whole run refuses
        // a gate the user decides.
        if !single && !old_node && !self.made_by_old_node() {
            crate::authoring::refuse_user_gates(&relay).map_err(AdmissionFailure::Refused)?;
        }
        // A limit applies to one step alone too.
        if !old_node && !self.made_by_old_node() {
            crate::authoring::refuse_waiting_limits(&relay).map_err(AdmissionFailure::Refused)?;
        }
        if request.expected_rev != relay.rev
            || (!request.expected_etag.is_empty() && request.expected_etag != edit.etag)
        {
            return Err(AdmissionFailure::Conflict);
        }
        let card = relay
            .input_card()
            .ok_or_else(|| AdmissionFailure::NotFound("input card not found".into()))?;
        if single {
            if relay.step(&request.step_id).is_none() {
                return Err(AdmissionFailure::NotFound("step not found".into()));
            }
            request.input_card_id = card.id.clone();
        } else if card.id != request.input_card_id {
            return Err(AdmissionFailure::NotFound("input card not found".into()));
        }
        let rerun = if request.rerun_of.is_empty() {
            None
        } else if single {
            Some(crate::run_rerun::prepare(self, &mut request)?)
        } else {
            return Err(AdmissionFailure::Invalid(
                "a rerun starts one step; name it".into(),
            ));
        };
        let root = if single {
            &request.step_id
        } else {
            &request.input_card_id
        };
        let report = run_admission(
            &relay,
            &store.saved_agents(),
            &Harnesses::from_host(),
            root,
            single,
            &request.inputs,
        );
        if !report.errors.is_empty() {
            return Err(AdmissionFailure::Findings(report.errors));
        }
        crate::run_storage::validate_request(&request)?;
        let mut repositories = std::collections::BTreeSet::new();
        if !request.repository.is_empty() {
            repositories.insert(request.repository.clone());
        }
        for step in &relay.steps {
            if single && step.id != request.step_id {
                continue;
            }
            if let Some(brief) = &step.brief
                && !brief.repository.is_empty()
            {
                repositories.insert(brief.repository.clone());
            }
        }
        let missing: Vec<_> = repositories
            .iter()
            .filter(|repo| {
                !self
                    .inner
                    .settings
                    .repositories
                    .get(*repo)
                    .is_some_and(|path| path.is_dir())
            })
            .map(|repo| {
                Finding::new(
                    ahjo_relay_model::Code::NoCheckout,
                    "",
                    format!(
                        "No repository named \"{repo}\" is set up on this node. \
                         Pick one the node knows, or add it under [relays] repositories \
                         in the node's config."
                    ),
                )
            })
            .collect();
        if !missing.is_empty() {
            return Err(AdmissionFailure::Findings(missing));
        }
        if repositories.len() > 1 {
            return Err(AdmissionFailure::Invalid(
                "a run requires one repository".into(),
            ));
        }
        if request.repository.is_empty() {
            request.repository = repositories.into_iter().next().unwrap_or_default();
        }
        let unknown: Vec<_> = relay
            .steps
            .iter()
            .filter(|f| !single || f.id == request.step_id)
            .filter(|f| !f.node.is_empty() && f.node != self.inner.settings.environment)
            .filter(|f| {
                let machine = f.node.split('/').next().unwrap_or("");
                request.known_machines.as_ref().is_some_and(|known| {
                    !known.iter().any(|k| k == machine)
                })
            })
            .map(|f| {
                Finding::new(
                    ahjo_relay_model::Code::UnknownNode,
                    &f.id,
                    format!(
                        "step {:?} runs on {}, which no node in the fleet answers to; name a fleet node or clear it",
                        f.id, f.node
                    ),
                )
            })
            .collect();
        if !unknown.is_empty() {
            return Err(AdmissionFailure::Findings(unknown));
        }
        // A step placed on another environment reaches it through the run
        // branch, so a run without a repository cannot place one.
        let unplaceable: Vec<_> = relay
            .steps
            .iter()
            .filter(|f| !single || f.id == request.step_id)
            .filter(|f| !f.node.is_empty() && f.node != self.inner.settings.environment)
            .filter(|_| request.repository.is_empty())
            .map(|f| {
                Finding::new(
                    ahjo_relay_model::Code::PlacementWithoutRepository,
                    &f.id,
                    format!(
                        "step {:?} runs on {}, which reaches the run's work only through a repository; give the run a repository or clear the step's node",
                        f.id, f.node
                    ),
                )
            })
            .collect();
        if !unplaceable.is_empty() {
            return Err(AdmissionFailure::Findings(unplaceable));
        }
        if !request.repository.is_empty() && !request.cwd.is_empty() {
            return Err(AdmissionFailure::Invalid(
                "repository and cwd cannot be combined".into(),
            ));
        }
        if request.repository.is_empty() && !request.base.is_empty() {
            return Err(AdmissionFailure::Invalid(
                "base requires a repository".into(),
            ));
        }
        let id = crate::run_storage::run_id()?;
        let bindings =
            BindingsSnapshot::capture(&id, &relay, &request.input_card_id, &store.saved_agents())
                .map_err(|error| AdmissionFailure::Invalid(error.message))?;
        let workspace = crate::run_storage::create(
            self,
            &id,
            &slug,
            &relay,
            &bindings,
            &request,
            rerun.as_ref(),
        )?;
        let control = Arc::new(Control::default());
        self.inner
            .controls
            .lock()
            .unwrap()
            .insert(id.clone(), control.clone());
        self.changed(&id, 1);
        let owner = self.clone();
        let worker_id = id.clone();
        self.spawn_worker(move || {
            crate::run_worker::execute(
                owner, worker_id, relay, bindings, request, workspace, control,
            );
        });
        Ok(id)
    }
    /// Removes a final run's worktree, branch and shared refs; returns a
    /// note for each shared ref it left because it moved.
    pub fn land(&self, id: &str, force: bool) -> Result<Vec<String>, crate::Error> {
        (|| -> io::Result<Vec<String>> {
            let _admission = self.inner.admission.lock().unwrap();
            let projection = self.run(id).map_err(crate::error::to_io)?;
            if !projection.r#final {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "run is not final",
                ));
            }
            let events = self.ledger(id)?.read().map_err(crate::error::to_io)?;
            let first = &events[0];
            let get = |key: &str| {
                first
                    .data
                    .get(key)
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_owned()
            };
            let checkout = get("checkout");
            if checkout.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "run has no worktree",
                ));
            }
            let tree = crate::Worktree {
                path: PathBuf::from(get("cwd")),
                checkout: PathBuf::from(checkout),
                branch: ahjo_relay_model::run_branch(id),
                base: get("base"),
            };
            // What each placed turn's node pushed, so only that is deleted.
            let published = events
                .iter()
                .filter(|e| e.kind == "workspace_turn")
                .filter_map(|e| {
                    let field = |name| e.data.get(name)?.as_str().map(str::to_owned);
                    Some((field("reference")?, field("commit")?))
                })
                .collect();
            crate::Workspaces::new(
                self.inner.root.join("worktrees"),
                self.inner.settings.repositories.clone(),
            )
            .remove(&tree, force, &published)
            .map_err(crate::error::to_io)
        })()
        .map_err(crate::error::io)
    }
    /// Waits until execution has stopped and records cancellation only after cleanup.
    pub fn abort(
        &self,
        id: &str,
        actor: &str,
        reason: &str,
    ) -> Result<RunProjection, crate::Error> {
        (|| -> io::Result<RunProjection> {
            let mut admission = Some(self.inner.admission.lock().unwrap());
            let control = self.inner.controls.lock().unwrap().get(id).cloned();
            if let Some(control) = control {
                admission = None;
                let mut done = control.done.lock().unwrap();
                if *done {
                    // The worker has recorded its outcome; a run it left
                    // blocked, as a node stop does, is aborted as any blocked
                    // run is.
                    drop(done);
                    admission = Some(self.inner.admission.lock().unwrap());
                } else {
                    // A node stop past its grace cancels the run with no
                    // actor; an abort then is still the person's, and the
                    // worker names it on the shutdown block so the next node
                    // leaves the run to them.
                    if control.canceled.load(Ordering::Acquire)
                        && !control.actor.lock().unwrap().is_empty()
                    {
                        return Err(io::Error::new(
                            io::ErrorKind::AlreadyExists,
                            "run is final or aborting",
                        ));
                    }
                    *control.actor.lock().unwrap() = if actor.is_empty() {
                        crate::DEFAULT_ACTOR.into()
                    } else {
                        actor.into()
                    };
                    *control.reason.lock().unwrap() = reason.to_owned();
                    control.canceled.store(true, Ordering::Release);
                    if let Some(wake) = control.wake.lock().unwrap().as_ref() {
                        let _ = wake.send(());
                    }
                    while !*done {
                        done = control.finished.wait(done).unwrap();
                    }
                    if let Some(error) = control.unrecorded.lock().unwrap().take() {
                        return Err(io::Error::other(error));
                    }
                }
            }
            if admission.is_some() {
                let projection = self.run(id).map_err(crate::error::to_io)?;
                if projection.r#final {
                    return Err(io::Error::new(io::ErrorKind::AlreadyExists, "run is final"));
                } else {
                    let events = self.ledger(id)?.read().map_err(crate::error::to_io)?;
                    crate::run_worker::finalize(
                        self,
                        id,
                        std::path::Path::new(&projection.cwd),
                        crate::run_left_seats::keep_sessions(&events),
                        RunEvent {
                            kind: "run_canceled".into(),
                            actor: if actor.is_empty() {
                                crate::DEFAULT_ACTOR.into()
                            } else {
                                actor.into()
                            },
                            timestamp: crate::run_storage::now(),
                            data: serde_json::json!({"reason":reason,"final":true})
                                .as_object()
                                .unwrap()
                                .clone(),
                            ..Default::default()
                        },
                    )?;
                }
            }
            self.inner
                .recovered
                .lock()
                .unwrap()
                .retain(|(run, _), _| run != id);
            self.run(id).map_err(crate::error::to_io)
        })()
        .map_err(crate::error::io)
    }
    /// Who asked to abort a run whose worker is still ending, once the
    /// worker holds the request in memory (before the ledger has it); for
    /// tests that need that moment.
    #[doc(hidden)]
    pub fn abort_requested_by(&self, id: &str) -> Option<String> {
        let control = self.inner.controls.lock().unwrap().get(id).cloned()?;
        let actor = control.actor.lock().unwrap().clone();
        (!actor.is_empty()).then_some(actor)
    }
    pub(crate) fn append(&self, id: &str, event: RunEvent) -> io::Result<()> {
        let event = self
            .ledger(id)?
            .append(event)
            .map_err(crate::error::to_io)?;
        // A block is told before anyone waiting hears of the change, so
        // whoever sees the run blocked finds it told.
        if event.kind == "run_blocked"
            && let Some(OnBlock(tell)) = &self.inner.settings.on_block
            && let Ok(run) = self.run(id).map_err(crate::error::to_io)
        {
            let reason = event.data.get("reason").and_then(|v| v.as_str());
            tell(&run, reason.unwrap_or(&run.block_code));
        }
        self.changed(id, event.seq);
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn dropping_the_coordinator_releases_a_lock_with_an_inherited_descriptor() {
        let root = ahjo_testkit::fresh_dir("coordinator-lock-descriptor").join("relays");
        let coordinator =
            Coordinator::open(&root, RunSettings::default(), Box::new(crate::LabExecutor)).unwrap();
        let inherited = coordinator.inner.lock.try_clone().unwrap();
        drop(coordinator);

        let reopened =
            Coordinator::open(&root, RunSettings::default(), Box::new(crate::LabExecutor)).unwrap();
        drop(inherited);
        drop(reopened);
        std::fs::remove_dir_all(root).unwrap();
    }
}
