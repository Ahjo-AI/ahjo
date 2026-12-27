//! Scheduled prompts (#189): each pasted into named sessions
//! on a schedule, CHROTE's scheduler ported (`src/internal/scheduled/`,
//! `docs/scheduled-tasks.md`). The node and app share Ahjo's prompt document;
//! the app reaches it through the `scheduled_*` commands.
//!
//! What differs: CHROTE re-reads every prompt every 30 seconds. Here the node
//! keeps when each prompt is next due, and its one timer sleeps until the
//! earliest of them; with nothing scheduled there is no timer at all. Prompt
//! files are read when a command asks and when a prompt falls due. A prompt's
//! targets are this node's sessions.
//!
//! A send is never repeated: it is written ahead into the prompt's file before
//! anything is sent, and nothing is sent if that write fails. A prompt whose
//! file will not read, whose send could not be written ahead or recorded, or
//! which the node finds still mid-send as it starts, is held back (`held` in
//! the API, an event on the Fleet floor) until it is edited or resumed. A due
//! prompt another call holds waits for that claim to be given back, which
//! wakes the timer.
//!
//! A cron schedule's single sends may be changed
//! ([`ScheduledPrompt::changed_sends`]): moved to another time or skipped.
//! The node sends them as they go ([`schedule::next_effective`]): its
//! `next_send` is where it is in the schedule, every send that goes from
//! there on still to come. The send due is named (the time its schedule
//! gives it and the time it goes) before anything moves `next_send`; a
//! moved or late one is named in its audit, not in the prompt's fields, so
//! a file without changes reads on any older node. After a scheduled send
//! `next_send` moves past now, so a node that was down sends its earliest
//! missed send once and the rest are passed over. Every path that moves
//! past unsent sends (a send, an edit, a pause or resume, a scheduler
//! error) says how many, and when they were due, in a `missed` audit entry
//! ([`late`]), and a send whose next
//! send cannot be worked out holds the prompt. A manual send leaves `next_send` where it was. A change is let
//! go only once both its times are behind `next_send`'s reckoning, never
//! by `last_send`. A prompt whose changes do not read is held and refuses
//! every change but deletion; its cadence or zone cannot be edited while
//! it has changes still to come.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ahjo_node_kit::BoxFuture;
use ahjo_node_kit::events::Log;
use ahjo_scheduled_contract::{
    AuditEntry, BAD_REQUEST, CONFLICT, ERROR, INTERNAL, NOT_FOUND, PARTIAL, SUBMIT_KEY_DISPATCHED,
    SUCCESS, Schedule, ScheduledPrompt, SendEntry, Sending, TARGET_NOT_FOUND, Target, TargetSend,
    UPDATE_AHJO, UPDATE_REQUIRED, normalize_targets, tied_session,
};
use ahjo_term::Sessions;
use anyhow::Context;
use jiff::Timestamp;
use tokio::sync::{Notify, Semaphore, watch};

use crate::store::{self, Store};
use ahjo_scheduled_contract::late;
use ahjo_scheduled_contract::schedule::{self, ScheduledSend};

/// The kind of event the area records when it holds a prompt back.
const EVENT: &str = "scheduled";

const MAX_RECENT_SENDS: usize = 20;
const MAX_AUDIT: usize = 50;
/// What starts a send its schedule makes.
const SCHEDULED: &str = "scheduled";
/// Who the audit names for what the node does on its own: following a
/// renamed session.
const SCHEDULER: &str = "agent:ahjo";
const SEND_TIMEOUT: Duration = Duration::from_secs(5);
// ahjo-ui5v: a prompt for a screen that is never read goes in all the same.
const _: () = assert!(ahjo_term::SCREEN_WAIT.as_millis() + 1000 < SEND_TIMEOUT.as_millis());
const VALIDATE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_TARGETS: usize = 32;
const MAX_PROMPT: usize = 64 * 1024;
/// Deliveries of one send at once, as CHROTE's production service allows.
const CONCURRENT_DELIVERIES: usize = 8;
/// The longest the timer sleeps while a prompt waits: a machine that slept
/// through a due time fires it within this of waking, since the timer's
/// clock does not count the sleep.
const LONGEST_SLEEP: Duration = Duration::from_secs(300);

/// A schedule or prompt that cannot be kept, in CHROTE's words.
#[derive(Debug, Clone, PartialEq)]
pub struct Invalid(String);

impl Invalid {
    pub fn new(m: impl Into<String>) -> Invalid {
        Invalid(m.into())
    }
}

impl From<schedule::Invalid> for Invalid {
    fn from(e: schedule::Invalid) -> Invalid {
        Invalid(e.0)
    }
}

impl std::fmt::Display for Invalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "invalid scheduled prompt: {}", self.0)
    }
}

#[derive(Debug)]
pub enum Error {
    NotFound,
    Invalid(Invalid),
    TargetNotFound(String),
    /// The session a send went to is not there to show: why, in full.
    SessionGone(String),
    Conflict(String),
    /// The prompt is held and nothing was sent: why, in full.
    Held(String),
    /// The prompt changed since the caller saw it: how.
    Stale(String),
    /// The caller does not read the prompt's changed sends
    /// ([`reading`]); nothing was done.
    UpdateRequired,
    Internal(anyhow::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NotFound => f.write_str("scheduled prompt not found"),
            Error::Invalid(i) => i.fmt(f),
            Error::TargetNotFound(m) => write!(f, "scheduled prompt target not found: {m}"),
            Error::SessionGone(why) => f.write_str(why),
            Error::Conflict(id) => write!(f, "scheduled prompt is already being modified: {id}"),
            Error::Held(why) => write!(f, "{}: {why}", ahjo_scheduled_contract::HELD),
            Error::Stale(how) => f.write_str(how),
            Error::UpdateRequired => f.write_str(UPDATE_AHJO),
            Error::Internal(e) => write!(f, "{e:#}"),
        }
    }
}

impl From<schedule::Invalid> for Error {
    fn from(i: schedule::Invalid) -> Error {
        Error::Invalid(i.into())
    }
}

impl From<Invalid> for Error {
    fn from(i: Invalid) -> Error {
        Error::Invalid(i)
    }
}

impl From<anyhow::Error> for Error {
    fn from(e: anyhow::Error) -> Error {
        Error::Internal(e)
    }
}

impl From<Error> for ahjo_core::Error {
    fn from(e: Error) -> ahjo_core::Error {
        let code = match &e {
            Error::NotFound => NOT_FOUND,
            Error::Invalid(_) => BAD_REQUEST,
            Error::TargetNotFound(_) | Error::SessionGone(_) => TARGET_NOT_FOUND,
            Error::Conflict(_) | Error::Held(_) | Error::Stale(_) => CONFLICT,
            Error::UpdateRequired => UPDATE_REQUIRED,
            Error::Internal(_) => INTERNAL,
        };
        ahjo_core::Error::new(code, e.to_string())
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

tokio::task_local! {
    /// Whether the caller being served reads a prompt's changed sends.
    static READS_CHANGES: bool;
}

/// Runs `work` for a caller that does (`true`) or does not read a
/// prompt's changed sends. One that does not is refused every change and
/// send by hand of a prompt that has some ([`Error::UpdateRequired`]),
/// before anything is done; the node itself, outside any such call, reads
/// them.
pub async fn reading<F: std::future::Future>(reads_changes: bool, work: F) -> F::Output {
    READS_CHANGES.scope(reads_changes, work).await
}

/// Whether the caller reads changed sends: as [`reading`] says, else as
/// its transport does: closed for the app's `/api`, where an app from
/// before them may call, open over MCP (JSON read whole) and for the node
/// itself, outside any call.
fn reads_changes() -> bool {
    READS_CHANGES.try_with(|reads| *reads).unwrap_or_else(|_| {
        !matches!(
            ahjo_node_kit::mcp::transport(),
            Some(ahjo_node_kit::mcp::Transport::App)
        )
    })
}

/// A prompt as a caller that does not read changed sends is given it: one
/// with none as it is; one with some without them, no next send claimed,
/// and held with [`UPDATE_AHJO`], so nothing it shows is a false forecast.
pub fn for_reader(prompt: &mut ScheduledPrompt) {
    if !reads_changes() && !prompt.changed_sends.is_empty() {
        prompt.changed_sends.clear();
        prompt.next_send = None;
        prompt.held = match prompt.held.is_empty() {
            true => UPDATE_AHJO.into(),
            // Held for another reason too: both are said.
            false => format!("{}; {UPDATE_AHJO}", prompt.held),
        };
    }
}

/// One send moved, as the caller asks it ([`Scheduled::move_send`]).
#[derive(Clone, Copy, Debug)]
pub struct Move {
    /// Which send: its own time.
    pub nominal: Timestamp,
    /// When it goes as the caller saw it.
    pub effective: Timestamp,
    /// The prompt's `updated_at` as the caller saw it.
    pub updated_at: Timestamp,
    /// When it goes instead.
    pub to: Timestamp,
}

/// Checks targets and pastes prompts into them.
pub trait Runner: Send + Sync {
    /// The session the target names now, tied to its server
    /// ([`ScheduledPrompt::session_ids`]): `$3 4242:1731920000`.
    fn validate<'a>(&'a self, target: &'a Target) -> BoxFuture<'a, Result<String, String>>;
    /// Pastes the prompt and presses Enter; the pane it went to. Only into
    /// the session tied as `session` where one is given: one that is
    /// [`Tie::Other`] is refused. A send whose text has not
    /// begun to go in within `deadline` is withdrawn unsent; one under way is
    /// not given up as failed while it may still paste.
    fn send<'a>(
        &'a self,
        target: &'a Target,
        session: Option<&'a str>,
        prompt: &'a str,
        deadline: Duration,
    ) -> BoxFuture<'a, Result<String, String>>;
    /// The node-wide id of the session that holds `pane` now, where it is
    /// the pane a send that started at `sent` went to; why not otherwise.
    fn holding<'a>(
        &'a self,
        target: &'a Target,
        pane: &'a str,
        sent: Timestamp,
    ) -> BoxFuture<'a, Result<String, String>>;
}

/// Why a target is not sent to: a session has its name, but not the id of
/// the one the prompt was made for.
pub(crate) fn replaced(target: &Target) -> String {
    format!(
        "session {} is another session now: the one this prompt was made for was closed or \
         renamed. Edit the prompt and save it to send to the session of that name now",
        target.label()
    )
}

/// How the session a target names now stands to the one it was tied to.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Tie {
    Same,
    /// The session meant, on a server that restarted since (ids begin
    /// again there), or tied before servers were kept: tie it again.
    Moved,
    /// On the same server, another session that took the name.
    Other,
}

pub(crate) fn tie(kept: &str, now: &str) -> Tie {
    let server = |tie: &str| tie.split_once(' ').map(|(_, server)| server.to_owned());
    match (server(kept), server(now)) {
        (Some(was), Some(is)) if was != is => Tie::Moved,
        _ if tied_session(kept) != tied_session(now) => Tie::Other,
        _ if kept != now => Tie::Moved,
        _ => Tie::Same,
    }
}

#[derive(Default)]
pub struct Create {
    pub name: String,
    pub prompt: String,
    pub targets: Vec<Target>,
    pub schedule: Schedule,
    pub enabled: Option<bool>,
    pub paused: bool,
    pub created_by: String,
    pub updated_by: String,
}

#[derive(Default)]
pub struct Patch {
    pub name: Option<String>,
    pub prompt: Option<String>,
    pub targets: Option<Vec<Target>>,
    pub schedule: Option<Schedule>,
    pub enabled: Option<bool>,
    pub paused: Option<bool>,
    pub updated_by: String,
    /// The prompt's updated_at as the caller saw it: refused as stale if
    /// it has changed since.
    pub seen: Option<Timestamp>,
}

pub struct Scheduled {
    events: Arc<Log>,
    store: Store,
    runner: Arc<dyn Runner>,
    now: Box<dyn Fn() -> Timestamp + Send + Sync>,
    validate_targets: bool,
    send_timeout: Duration,
    /// Prompts whose mutation or send is under way: one at a time each.
    claims: Mutex<HashSet<String>>,
    /// When each waiting prompt is next due; the timer sleeps to the earliest.
    due: Mutex<HashMap<String, Timestamp>>,
    /// Prompts held back, and why: out of `due` until saved again.
    held: Mutex<HashMap<String, String>>,
    changed: Notify,
    updates: watch::Sender<u64>,
}

/// A prompt's claim, given back when dropped.
struct Claim<'a> {
    owner: &'a Scheduled,
    id: String,
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.owner.claims.lock().unwrap().remove(&self.id);
        // A due prompt the timer passed over while this was held is due now.
        self.owner.changed.notify_one();
    }
}

impl Scheduled {
    pub fn with_events(mut self, events: Arc<Log>) -> Self {
        self.events = events;
        self
    }

    pub fn new(dir: PathBuf, runner: Arc<dyn Runner>) -> Scheduled {
        Scheduled {
            events: Default::default(),
            store: Store::new(dir),
            runner,
            now: Box::new(Timestamp::now),
            validate_targets: true,
            send_timeout: SEND_TIMEOUT,
            claims: Mutex::default(),
            due: Mutex::default(),
            held: Mutex::default(),
            changed: Notify::new(),
            updates: watch::Sender::new(0),
        }
    }

    pub(crate) fn now(&self) -> Timestamp {
        (self.now)()
    }

    fn claim(&self, id: &str) -> Result<Claim<'_>> {
        if !self.claims.lock().unwrap().insert(id.to_string()) {
            return Err(Error::Conflict(id.to_string()));
        }
        Ok(Claim {
            owner: self,
            id: id.to_string(),
        })
    }

    fn get_prompt(&self, id: &str) -> Result<ScheduledPrompt> {
        if !store::safe_id(id) {
            return Err(Invalid::new("invalid prompt id").into());
        }
        self.store.get(id)?.ok_or(Error::NotFound)
    }

    /// The prompt, to change or send by hand: refused, and nothing done,
    /// while its changed sends do not read ([`changes_held`]).
    fn get_to_change(&self, id: &str) -> Result<ScheduledPrompt> {
        let prompt = self.get_prompt(id)?;
        if !prompt.changed_sends.is_empty() && !reads_changes() {
            return Err(Error::UpdateRequired);
        }
        match changes_held(&prompt) {
            Some(why) => Err(Error::Held(why)),
            None => Ok(prompt),
        }
    }

    /// Writes the prompt and tells the timer when it is next due.
    fn save(&self, prompt: &ScheduledPrompt) -> Result<()> {
        self.store.save(prompt)?;
        self.held.lock().unwrap().remove(&prompt.id);
        self.track(prompt);
        self.announce();
        Ok(())
    }

    fn announce(&self) {
        self.updates.send_modify(|n| *n = n.wrapping_add(1));
    }

    pub(crate) fn updates(&self) -> watch::Receiver<u64> {
        self.updates.subscribe()
    }

    /// Holds a prompt back: it will not fire until saved again, and the
    /// user is told.
    fn hold(&self, id: &str, why: String) {
        self.due.lock().unwrap().remove(id);
        let name = match self.store.get(id) {
            Ok(Some(prompt)) => format!("{:?}", prompt.name),
            _ => id.to_owned(),
        };
        self.events.record(
            EVENT,
            true,
            format!("Scheduled prompt {name} held back: {why}"),
        );
        eprintln!("ahjo: scheduled prompt {id} held back: {why}");
        self.held.lock().unwrap().insert(id.to_string(), why);
        self.announce();
        self.changed.notify_one();
    }

    /// The prompt as the API says it: with why it is held, if it is.
    fn said(&self, mut prompt: ScheduledPrompt) -> ScheduledPrompt {
        if let Some(why) = self.held.lock().unwrap().get(&prompt.id) {
            prompt.held = why.clone();
        } else if let Some(why) = changes_held(&prompt) {
            prompt.held = why;
        }
        prompt
    }

    /// Learns when the prompt's next send goes, changed sends counted;
    /// one whose changes do not read never is.
    fn track(&self, prompt: &ScheduledPrompt) {
        let next = match prompt.live() {
            true => prompt.next_scheduled_send(self.now()).ok().flatten(),
            false => None,
        };
        let mut due = self.due.lock().unwrap();
        match next.map(|send| send.effective) {
            Some(at) => due.insert(prompt.id.clone(), at),
            None => due.remove(&prompt.id),
        };
        drop(due);
        self.changed.notify_one();
    }

    /// Every prompt, and after them each file that does not read, said as
    /// a held prompt of its own so one bad file hides nothing else.
    pub fn list(&self) -> Result<Vec<ScheduledPrompt>> {
        let (prompts, broken) = self.store.list_all()?;
        Ok(prompts
            .into_iter()
            .map(|t| self.said(t))
            .chain(broken.into_iter().map(|(id, e)| unreadable(id, &e)))
            .collect())
    }

    pub fn get(&self, id: &str) -> Result<ScheduledPrompt> {
        self.get_prompt(id).map(|t| self.said(t))
    }

    /// Says, on each prompt, which targets' names another session has now
    /// ([`ScheduledPrompt::replaced`]), as a send would find them. Each tied target's
    /// session is looked up for this ask, so only a reader pays for it.
    pub async fn with_replaced(&self, prompts: &mut [ScheduledPrompt]) {
        if !self.validate_targets {
            return;
        }
        let gate = Semaphore::new(CONCURRENT_DELIVERIES);
        let checks = prompts
            .iter()
            .enumerate()
            .flat_map(|(i, prompt)| {
                prompt.targets.iter().filter_map(move |target| {
                    let kept = prompt.session_ids.get(&target.label())?;
                    Some((i, target, kept))
                })
            })
            .map(|(i, target, kept)| {
                let gate = &gate;
                async move {
                    let _turn = gate.acquire().await;
                    let now = self.validate(target).await.ok()?;
                    (tie(kept, &now) == Tie::Other).then(|| (i, target.label()))
                }
            });
        for (i, label) in futures_util::future::join_all(checks)
            .await
            .into_iter()
            .flatten()
        {
            prompts[i].replaced.push(label);
        }
    }

    /// Points every target that named `from` on `user`'s server ("" for the
    /// node's own) at `to`, so a renamed session keeps its prompts (#237).
    /// A prompt mid-send is rewritten once its send gives it back. Answers the
    /// prompts it rewrote.
    pub async fn follow_rename(&self, user: &str, from: &str, to: &str) -> Result<Vec<String>> {
        let own = crate::runner::own_user();
        let names = |t: &Target| {
            t.session_name == from
                && (t.unix_user == user || (user.is_empty() && t.unix_user == own))
        };
        let mut rewrote = vec![];
        for listed in self.store.list_all()?.0 {
            if !listed.targets.iter().any(names) {
                continue;
            }
            let claim = loop {
                match self.claim(&listed.id) {
                    Ok(claim) => break claim,
                    Err(Error::Conflict(_)) => tokio::time::sleep(Duration::from_millis(500)).await,
                    Err(e) => return Err(e),
                }
            };
            let mut prompt = self.get_prompt(&listed.id)?;
            for target in prompt.targets.iter_mut().filter(|t| names(t)) {
                let id = prompt.session_ids.remove(&target.label());
                target.session_name = to.to_string();
                if let Some(id) = id {
                    prompt.session_ids.insert(target.label(), id);
                }
            }
            let now = self.now();
            prompt.updated_at = now;
            audit(
                &mut prompt,
                now,
                SCHEDULER,
                "updated",
                &format!("session {from} renamed to {to}"),
            );
            self.save(&prompt)?;
            drop(claim);
            rewrote.push(prompt.id);
        }
        Ok(rewrote)
    }

    /// Follows every session rename on the sessions' servers while the node
    /// runs: an event, so nothing runs while no one renames.
    pub fn follow_renames(
        self: &Arc<Self>,
        sessions: &dyn Sessions,
    ) -> Vec<tokio::task::JoinHandle<()>> {
        (sessions.renames().into_iter())
            .map(|(user, mut renames)| {
                let scheduled = self.clone();
                let user = user.unwrap_or_default();
                tokio::spawn(async move {
                    loop {
                        let (from, to) = match renames.recv().await {
                            Ok(renamed) => renamed,
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                                scheduled.events.record(
                                    EVENT,
                                    true,
                                    format!("{n} session renames came too fast to follow; check Scheduled's targets"),
                                );
                                continue;
                            }
                            Err(_) => return,
                        };
                        if let Err(e) = scheduled.follow_rename(&user, &from, &to).await {
                            scheduled.events.record(
                                EVENT,
                                true,
                                format!("Scheduled prompts did not follow {from} renamed to {to}: {e}"),
                            );
                        }
                    }
                })
            })
            .collect()
    }

    pub async fn create(&self, r: Create) -> Result<ScheduledPrompt> {
        let now = self.now();
        let created_by = r.created_by.trim().to_string();
        let updated_by = match r.updated_by.trim() {
            "" => created_by.clone(),
            u => u.to_string(),
        };
        if !r.paused {
            not_passed(&r.schedule, now)?;
        }
        let mut prompt = ScheduledPrompt {
            // `tsk_` stays from before these were scheduled prompts: an id
            // is opaque and names the prompt's file, so it never changes.
            id: new_id("tsk", now),
            name: r.name.trim().to_string(),
            prompt: r.prompt,
            targets: normalize_targets(r.targets),
            session_ids: Default::default(),
            schedule: r.schedule,
            changed_sends: vec![],
            enabled: r.enabled.unwrap_or(true),
            paused: r.paused,
            next_send: None,
            last_send: None,
            last_status: String::new(),
            created_by,
            updated_by: updated_by.clone(),
            created_at: now,
            updated_at: now,
            recent_sends: vec![],
            audit: vec![],
            held: String::new(),
            sending: None,
            replaced: vec![],
        };
        self.prepare(&mut prompt, true).await?;
        recompute(&mut prompt, now)?;
        audit(&mut prompt, now, &updated_by, "created", "");
        self.save(&prompt)?;
        Ok(prompt)
    }

    pub async fn patch(&self, id: &str, r: Patch) -> Result<ScheduledPrompt> {
        let _claim = self.claim(id)?;
        let mut prompt = self.get_to_change(id)?;
        let now = self.now();
        stale(id, &prompt, r.seen)?;
        // Sends that came due and have not gone are moved past by the
        // edit; said in its audit.
        let missed = missed_by(&prompt, now);
        let targets_changed = r.targets.is_some();
        let schedule_changed = r.schedule.is_some();
        let was = schedule::normalize(prompt.schedule.clone()).ok();
        if let Some(name) = r.name {
            prompt.name = name.trim().to_string();
        }
        if let Some(text) = r.prompt {
            prompt.prompt = text;
        }
        if let Some(targets) = r.targets {
            prompt.targets = normalize_targets(targets);
        }
        if let Some(schedule) = r.schedule {
            prompt.schedule = schedule;
        }
        if let Some(enabled) = r.enabled {
            prompt.enabled = enabled;
        }
        if let Some(paused) = r.paused {
            prompt.paused = paused;
        }
        if !r.updated_by.is_empty() {
            prompt.updated_by = r.updated_by.trim().to_string();
        }
        if schedule_changed && prompt.live() {
            not_passed(&prompt.schedule, now)?;
        }
        // Changed sends belong to the cadence and zone they were made in.
        retire(&mut prompt, now);
        if was != schedule::normalize(prompt.schedule.clone()).ok()
            && !prompt.changed_sends.is_empty()
        {
            return Err(Invalid::new(format!(
                "{} of this prompt's sends {} moved or skipped and still to come; \
                 put them back before changing its schedule or time zone",
                prompt.changed_sends.len(),
                if prompt.changed_sends.len() == 1 {
                    "is"
                } else {
                    "are"
                }
            ))
            .into());
        }
        prompt.updated_at = now;
        prompt.sending = None;
        self.prepare(&mut prompt, targets_changed).await?;
        recompute(&mut prompt, now)?;
        let actor = prompt.updated_by.clone();
        audit(&mut prompt, now, &actor, "updated", "");
        audit_missed(
            &mut prompt,
            now,
            &missed,
            "came due and were not sent before the edit",
        );
        self.save(&prompt)?;
        Ok(prompt)
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        let _claim = self.claim(id)?;
        if !store::safe_id(id) {
            return Err(Invalid::new("invalid prompt id").into());
        }
        if !self.store.delete(id)? {
            return Err(Error::NotFound);
        }
        self.due.lock().unwrap().remove(id);
        self.changed.notify_one();
        self.announce();
        Ok(())
    }

    /// Paused keeps the prompt enabled and clears its next send.
    pub fn pause(&self, id: &str, actor: &str) -> Result<ScheduledPrompt> {
        let _claim = self.claim(id)?;
        let mut prompt = self.get_to_change(id)?;
        let now = self.now();
        let missed = missed_by(&prompt, now);
        prompt.paused = true;
        prompt.next_send = None;
        prompt.updated_at = now;
        prompt.sending = None;
        if !actor.trim().is_empty() {
            prompt.updated_by = actor.trim().to_string();
        }
        let actor = prompt.updated_by.clone();
        audit(&mut prompt, now, &actor, "paused", "");
        audit_missed(
            &mut prompt,
            now,
            &missed,
            "came due and were not sent before the pause",
        );
        self.save(&prompt)?;
        Ok(prompt)
    }

    pub async fn resume(&self, id: &str, actor: &str) -> Result<ScheduledPrompt> {
        let _claim = self.claim(id)?;
        let mut prompt = self.get_to_change(id)?;
        let now = self.now();
        let missed = missed_by(&prompt, now);
        prompt.paused = false;
        prompt.updated_at = now;
        prompt.sending = None;
        if !actor.trim().is_empty() {
            prompt.updated_by = actor.trim().to_string();
        }
        self.prepare(&mut prompt, false).await?;
        recompute(&mut prompt, now)?;
        let actor = prompt.updated_by.clone();
        audit(&mut prompt, now, &actor, "resumed", "");
        audit_missed(
            &mut prompt,
            now,
            &missed,
            "came due while it was held and were not sent",
        );
        self.save(&prompt)?;
        Ok(prompt)
    }

    /// Moves one send of a live cron prompt (v1: a preset in a named zone,
    /// [`schedule::movable`]) as the caller asks, if the prompt still
    /// stands as the caller saw it: one change, audited, saved and the
    /// timer told. Its next send is worked out again from where the node
    /// stands, so a send moved earlier than the next one goes.
    pub fn move_send(&self, id: &str, m: Move, actor: &str) -> Result<ScheduledPrompt> {
        let _claim = self.claim(id)?;
        let mut prompt = self.get_to_change(id)?;
        let now = self.now();
        stale(id, &prompt, Some(m.updated_at))?;
        if !prompt.live() {
            return Err(Invalid::new("a paused prompt's sends cannot be moved").into());
        }
        if let Some(why) = self.held.lock().unwrap().get(id) {
            return Err(Error::Held(why.clone()));
        }
        if let Some(sending) = &prompt.sending {
            return Err(Error::Held(unconfirmed(sending)));
        }
        schedule::movable(&prompt.schedule)?;
        if m.to.duration_since(m.nominal).abs() > schedule::FARTHEST_MOVE {
            return Err(Invalid::new(format!(
                "a send moves at most {} days from its own time, so the move lets go within that",
                schedule::FARTHEST_MOVE.as_hours() / 24
            ))
            .into());
        }
        let mut changes = prompt.send_changes()?;
        let stands = match changes.get(m.nominal) {
            Some(schedule::SendChange::MoveTo(at)) => at,
            Some(schedule::SendChange::Skip) => {
                return Err(Invalid::new(format!("the send at {} is skipped", m.nominal)).into());
            }
            None => m.nominal,
        };
        if stands != m.effective {
            return Err(Error::Stale(format!(
                "the send at {} goes at {stands}, not {} as read; read it again",
                m.nominal, m.effective
            )));
        }
        changes.set(
            &prompt.schedule,
            m.nominal,
            schedule::SendChange::MoveTo(m.to),
            now,
        )?;
        prompt.changed_sends = changes
            .iter()
            .map(|(nominal, change)| ahjo_scheduled_contract::ChangedSend { nominal, change })
            .collect();
        // From the schedule and the changes as they now stand, never from
        // the cursor alone: a send moved earlier than the next one, or put
        // back later than where it was moved, goes at its time. A send
        // come due and not gone stays next (no move can touch it).
        let overdue = prompt.next_send.filter(|at| *at <= now);
        prompt.next_send = match overdue {
            Some(at) => Some(at),
            None => Some(schedule::next_effective(&prompt.schedule, &changes, now)?.effective),
        };
        prompt.updated_at = now;
        if !actor.trim().is_empty() {
            prompt.updated_by = actor.trim().to_string();
        }
        let said = match m.to == m.nominal {
            true => format!("its {} send put back", m.nominal),
            false => format!("its {} send moved to {}", m.nominal, m.to),
        };
        let actor = prompt.updated_by.clone();
        audit(&mut prompt, now, &actor, "moved", &said);
        self.save(&prompt)?;
        Ok(prompt)
    }

    /// Sends the prompt now and records the send; the schedule stays.
    pub async fn send_now(&self, id: &str, actor: &str) -> Result<(ScheduledPrompt, SendEntry)> {
        let _claim = self.claim(id)?;
        let mut prompt = self.get_to_change(id)?;
        if let Err(why) = self.same_sessions(&mut prompt).await {
            self.hold(id, why.clone());
            return Err(Error::Held(why));
        }
        // A send by hand is no send of the schedule: next_send stays.
        let send = match self.fire(&mut prompt, "manual").await {
            Ok(send) => send,
            Err(e) => {
                self.hold(id, format!("{NOT_SENT}: {e}"));
                return Err(e);
            }
        };
        let now = self.now();
        if !actor.trim().is_empty() {
            prompt.updated_by = actor.trim().to_string();
        }
        prompt.updated_at = now;
        let actor = prompt.updated_by.clone();
        audit(&mut prompt, now, &actor, "send-now", &send.status.clone());
        if let Err(e) = self.save(&prompt) {
            self.hold(
                id,
                format!(
                    "a manual send went out ({}) but its record could not be saved: {e}",
                    send.status
                ),
            );
            return Err(e);
        }
        Ok((prompt, send))
    }

    /// Reads every prompt once, as the node starts: gives an enabled prompt
    /// without a next send its next send, and learns when each is due. A prompt
    /// that does not read, cannot be saved, or was mid-send when the node
    /// stopped is held, and the rest start; only a folder that cannot be
    /// read stops the node.
    pub fn prime(&self) -> anyhow::Result<()> {
        let now = self.now();
        let (prompts, broken) = self
            .store
            .list_all()
            .context("reading the scheduled prompts")?;
        for (id, e) in broken {
            self.hold(&id, unreadable_reason(&e));
        }
        for mut prompt in prompts {
            if let Some(why) = changes_held(&prompt) {
                self.hold(&prompt.id, why);
                continue;
            }
            if let Some(sending) = &prompt.sending {
                self.hold(&prompt.id, unconfirmed(sending));
                continue;
            }
            if prompt.enabled
                && !prompt.paused
                && prompt.next_send.is_none()
                && recompute(&mut prompt, now).is_ok()
                && prompt.next_send.is_some()
            {
                if let Err(e) = self.save(&prompt) {
                    self.hold(&prompt.id, format!("its next send could not be saved: {e}"));
                }
                continue;
            }
            self.track(&prompt);
        }
        Ok(())
    }

    /// Fires every prompt due by now, each under its claim; a prompt claimed by
    /// a mutation or a manual send is left for that to finish.
    pub async fn send_due(&self) -> Result<Vec<SendEntry>> {
        let now = self.now();
        let due: Vec<String> = {
            let due = self.due.lock().unwrap();
            let mut ids: Vec<(&String, &Timestamp)> =
                due.iter().filter(|(_, at)| **at <= now).collect();
            ids.sort_by_key(|(id, at)| (**at, (*id).clone()));
            ids.into_iter().map(|(id, _)| id.clone()).collect()
        };
        let mut sends = vec![];
        let mut failed = None;
        for id in due {
            // A claimed prompt is left to its claim, whose release wakes the
            // timer again.
            let Ok(_claim) = self.claim(&id) else {
                continue;
            };
            // One prompt that fails never holds up the rest.
            match self.send_due_prompt(&id, now).await {
                Ok(send) => sends.extend(send),
                Err(e) => failed = Some(e),
            }
        }
        match failed {
            Some(e) => Err(e),
            None => Ok(sends),
        }
    }

    async fn send_due_prompt(&self, id: &str, now: Timestamp) -> Result<Option<SendEntry>> {
        let mut prompt = match self.store.get(id) {
            Ok(Some(prompt)) => prompt,
            Ok(None) => {
                self.due.lock().unwrap().remove(id);
                return Ok(None);
            }
            Err(e) => {
                // Read again on every wake it would only fail again.
                self.hold(id, unreadable_reason(&e));
                return Err(e.into());
            }
        };
        if let Some(why) = changes_held(&prompt) {
            self.hold(id, why);
            return Ok(None);
        }
        if let Some(sending) = &prompt.sending {
            self.hold(id, unconfirmed(sending));
            return Ok(None);
        }
        let was = prompt.updated_at;
        // The send due, named before anything moves next_send.
        let due = match prompt.live() {
            true => prompt.next_scheduled_send(now).ok().flatten(),
            false => None,
        }
        .filter(|send| send.effective <= now);
        let Some(due) = due else {
            self.track(&prompt);
            return Ok(None);
        };
        let mut send = None;
        let mut stuck = None;
        match self.prepare(&mut prompt, false).await {
            Err(e) => {
                prompt.last_status = ERROR.into();
                prompt.updated_at = now;
                // Not CHROTE: its 30 s tick tries again; this timer would
                // spin on a time in the past, so the prompt waits for its
                // next time, or for an edit when its schedule does not read.
                let missed = missed_by(&prompt, now);
                if recompute(&mut prompt, now).is_err() {
                    prompt.next_send = None;
                }
                audit(&mut prompt, now, "", "scheduler-error", &e.to_string());
                audit_missed(&mut prompt, now, &missed, "came due and were not sent");
            }
            Ok(()) => {
                if let Err(why) = self.same_sessions(&mut prompt).await {
                    self.hold(id, why);
                    return Ok(None);
                }
                let fired = match self.fire(&mut prompt, SCHEDULED).await {
                    Ok(fired) => fired,
                    Err(e) => {
                        self.hold(id, format!("{NOT_SENT}: {e}"));
                        return Err(e);
                    }
                };
                // On from when it finished: what else came due while it
                // waited is passed over, not sent in a burst.
                let missed = passed_over(&prompt, due, fired.finished_at);
                if let Err(e) = recompute(&mut prompt, fired.finished_at) {
                    // Its next send cannot be worked out: it is recorded,
                    // then held, never left on the send just made.
                    prompt.next_send = None;
                    stuck = Some(format!(
                        "it was sent, but its next send could not be worked out: {e}"
                    ));
                }
                prompt.updated_at = now;
                audit_missed(
                    &mut prompt,
                    now,
                    &missed,
                    "came due while it waited and were passed over",
                );
                let said = late::sent_words(&fired.status, &fired.id, due, fired.started_at);
                audit(&mut prompt, now, "", late::SCHEDULED_SEND, &said);
                send = Some(fired);
            }
        }
        // What was sent is never sent again for the same due time: if the
        // send cannot be recorded, the prompt is held back instead.
        let sent = |send: &Option<SendEntry>| {
            send.as_ref().map_or("nothing was sent".to_string(), |r| {
                format!("it was sent ({})", r.status)
            })
        };
        // A prompt deleted while it fired stays deleted; one changed outside
        // its claim (by hand, in its file) is not overwritten.
        match self.store.get(id) {
            Ok(None) => {
                self.due.lock().unwrap().remove(id);
                return Ok(send);
            }
            Ok(Some(latest)) if latest.updated_at != was => {
                if latest.next_send.is_some_and(|at| at <= now) {
                    self.hold(
                        id,
                        format!("{} while its file was changed by hand", sent(&send)),
                    );
                } else {
                    self.track(&latest);
                }
                return Err(Error::Conflict(format!(
                    "{id} changed outside its prompt claim"
                )));
            }
            Ok(Some(_)) => {}
            Err(e) => {
                self.hold(
                    id,
                    format!("{} but its file then did not read: {e:#}", sent(&send)),
                );
                return Err(e.into());
            }
        }
        if let Err(e) = self.save(&prompt) {
            self.hold(
                id,
                format!("{} but its record could not be saved: {e}", sent(&send)),
            );
            return Err(e);
        }
        if let Some(why) = stuck {
            self.hold(id, why);
        }
        Ok(send)
    }

    async fn prepare(&self, prompt: &mut ScheduledPrompt, check_targets: bool) -> Result<()> {
        let invalid = |m: &str| Err(Error::Invalid(Invalid::new(m)));
        if prompt.name.is_empty() {
            return invalid("name is required");
        }
        if prompt.prompt.trim().is_empty() {
            return invalid("prompt is required");
        }
        if prompt.prompt.contains('\0') {
            return invalid("prompt must not contain NUL bytes");
        }
        if prompt.prompt.len() > MAX_PROMPT {
            return invalid("prompt is too large");
        }
        prompt.targets = normalize_targets(std::mem::take(&mut prompt.targets));
        if prompt.targets.is_empty() {
            return invalid("at least one target session is required");
        }
        if prompt.targets.len() > MAX_TARGETS {
            return Err(Invalid::new(format!(
                "a prompt may target at most {MAX_TARGETS} sessions"
            ))
            .into());
        }
        for t in &prompt.targets {
            if !safe_session(&t.session_name) {
                return invalid(
                    "target session_name is required and must contain only letters, numbers, dashes, and underscores",
                );
            }
            if !t.unix_user.is_empty() && !safe_user(&t.unix_user) {
                return invalid("target unix_user contains invalid characters");
            }
        }
        prompt.schedule = schedule::normalize(prompt.schedule.clone()).map_err(Invalid::from)?;
        if let Err(e) = prompt.send_changes() {
            return Err(Invalid::new(format!("its changed sends do not read: {e}")).into());
        }
        let labels: HashSet<String> = prompt.targets.iter().map(Target::label).collect();
        prompt.session_ids.retain(|label, _| labels.contains(label));
        if check_targets && self.validate_targets {
            let gate = Semaphore::new(CONCURRENT_DELIVERIES);
            let checks = prompt.targets.iter().map(|t| async {
                let _turn = gate.acquire().await;
                self.validate(t).await
            });
            let found = futures_util::future::join_all(checks).await;
            // Chosen now: each target is the session that has its name now.
            prompt.session_ids.clear();
            for (target, id) in prompt.targets.iter().zip(found) {
                prompt.session_ids.insert(target.label(), id?);
            }
        }
        Ok(())
    }

    /// Refused, naming them, where a session that has a target's name is
    /// not the one the prompt was made for ([`Tie::Other`]). A target
    /// without its session's tie (made before ties were kept) learns it
    /// here, and one whose server restarted is tied again to the session
    /// that has its name there; one whose session is gone is left for its
    /// delivery to say so.
    async fn same_sessions(&self, prompt: &mut ScheduledPrompt) -> Result<(), String> {
        if !self.validate_targets {
            return Ok(());
        }
        let mut others = vec![];
        for target in &prompt.targets {
            let Ok(now) = self.validate(target).await else {
                continue;
            };
            match prompt
                .session_ids
                .get(&target.label())
                .map(|kept| tie(kept, &now))
            {
                Some(Tie::Same) => {}
                Some(Tie::Other) => others.push(replaced(target)),
                None | Some(Tie::Moved) => {
                    prompt.session_ids.insert(target.label(), now);
                }
            }
        }
        match others.is_empty() {
            true => Ok(()),
            false => Err(others.join("; ")),
        }
    }

    /// The session that the kept send `send` of prompt `id` reached as
    /// `label`, as it stands now ([`Runner::holding`]).
    pub async fn sent_to(&self, id: &str, send: &str, label: &str) -> Result<String> {
        let prompt = self.get(id)?;
        let gone = |why: String| Error::SessionGone(why);
        let kept = (prompt.recent_sends.iter())
            .find(|s| s.id == send)
            .ok_or_else(|| gone("this send is no longer kept".into()))?;
        let (target, reached) = (kept.targets.iter())
            .map(|t| {
                let target = Target {
                    session_name: t.session_name.clone(),
                    unix_user: t.unix_user.clone(),
                };
                (target, t)
            })
            .find(|(target, _)| target.label() == label)
            .ok_or_else(|| gone(format!("this send had no session {label}")))?;
        if reached.pane.is_empty() {
            return Err(gone(format!("this send did not reach {label}")));
        }
        let asked = self.runner.holding(&target, &reached.pane, kept.started_at);
        match tokio::time::timeout(VALIDATE_TIMEOUT, asked).await {
            Ok(found) => found.map_err(gone),
            Err(_) => Err(gone("the sessions took too long to answer".into())),
        }
    }

    async fn validate(&self, target: &Target) -> Result<String> {
        match tokio::time::timeout(VALIDATE_TIMEOUT, self.runner.validate(target)).await {
            Ok(Ok(id)) => Ok(id),
            Ok(Err(e)) => Err(Error::TargetNotFound(e)),
            Err(_) => Err(Error::TargetNotFound("validation took too long".into())),
        }
    }

    /// Writes the send ahead, then delivers to every target; one gone
    /// session is recorded against that target alone and never holds up
    /// the rest. If the send cannot be written nothing is sent: a send
    /// the node could not remember could be sent again after a restart.
    /// Where the schedule goes next is the caller's to say.
    async fn fire(&self, prompt: &mut ScheduledPrompt, trigger: &str) -> Result<SendEntry> {
        let started = self.now();
        let id = new_id("send", started);
        prompt.sending = Some(Sending {
            send_id: id.clone(),
            trigger: trigger.into(),
            started_at: started,
        });
        if let Err(e) = self.store.save(prompt) {
            prompt.sending = None;
            return Err(e.into());
        }
        let mut send = SendEntry {
            id,
            trigger: trigger.into(),
            started_at: started,
            finished_at: started,
            status: String::new(),
            message: String::new(),
            targets: vec![],
        };
        let targets = normalize_targets(prompt.targets.clone());
        if targets.is_empty() {
            send.status = ERROR.into();
            send.message = "prompt has no targets".into();
        } else {
            let gate = Semaphore::new(CONCURRENT_DELIVERIES);
            let deliveries = targets.iter().map(|t| async {
                let _turn = gate.acquire().await;
                let session = prompt.session_ids.get(&t.label()).map(String::as_str);
                self.deliver(t, session, &prompt.prompt).await
            });
            send.targets = futures_util::future::join_all(deliveries).await;
            let failures: Vec<String> = send
                .targets
                .iter()
                .zip(&targets)
                .filter(|(r, _)| r.status != SUCCESS)
                .map(|(r, t)| format!("{}: {}", t.label(), r.message))
                .collect();
            send.status = match failures.len() {
                0 => SUCCESS,
                n if n == targets.len() => ERROR,
                _ => PARTIAL,
            }
            .into();
            send.message = failures.join("; ");
        }
        let finished = self.now();
        send.finished_at = finished;
        prompt.last_send = Some(finished);
        prompt.last_status = send.status.clone();
        prompt.recent_sends.insert(0, send.clone());
        prompt.recent_sends.truncate(MAX_RECENT_SENDS);
        prompt.sending = None;
        Ok(send)
    }

    /// One target, validation and paste within one deadline. The runner
    /// owns the deadline once the paste is queued, so a send given up on is
    /// withdrawn, never left to paste after a failure was recorded.
    async fn deliver(&self, target: &Target, session: Option<&str>, prompt: &str) -> TargetSend {
        let mut result = TargetSend {
            session_name: target.session_name.clone(),
            unix_user: target.unix_user.clone(),
            status: SUCCESS.into(),
            ..TargetSend::default()
        };
        let start = tokio::time::Instant::now();
        let exceeded = || {
            format!(
                "delivery deadline exceeded after {} s",
                self.send_timeout.as_secs_f32()
            )
        };
        let delivery = async {
            if self.validate_targets {
                match tokio::time::timeout(self.send_timeout, self.validate(target)).await {
                    Err(_) => return Err(exceeded()),
                    Ok(Err(e)) => return Err(e.to_string()),
                    Ok(Ok(now)) if session.is_some_and(|kept| tie(kept, &now) == Tie::Other) => {
                        return Err(replaced(target));
                    }
                    Ok(Ok(_)) => {}
                }
            }
            let left = self.send_timeout.saturating_sub(start.elapsed());
            if left.is_zero() {
                return Err(exceeded());
            }
            self.runner.send(target, session, prompt, left).await
        };
        match delivery.await {
            Ok(pane) => {
                result.pane = pane;
                result.submit_key_dispatched = true;
                result.message = SUBMIT_KEY_DISPATCHED.into();
            }
            Err(e) => {
                result.status = ERROR.into();
                result.message = e;
            }
        }
        result
    }

    /// The node's one scheduling timer: sleeps to the earliest due prompt,
    /// fires what is due, and sleeps again; wakes early when a prompt changes.
    /// With nothing waiting it only waits for a change.
    pub async fn run(self: Arc<Self>) {
        loop {
            let changed = self.changed.notified();
            // A claimed prompt waits for its claim, whose release notifies.
            let next = {
                let claims = self.claims.lock().unwrap();
                let due = self.due.lock().unwrap();
                due.iter()
                    .filter(|(id, _)| !claims.contains(*id))
                    .map(|(_, at)| *at)
                    .min()
            };
            match next {
                None => changed.await,
                Some(at) => {
                    let wait = at
                        .duration_since(self.now())
                        .try_into()
                        .unwrap_or(Duration::ZERO)
                        .min(LONGEST_SLEEP);
                    tokio::select! {
                        _ = tokio::time::sleep(wait) => {
                            if let Err(e) = self.send_due().await {
                                eprintln!("ahjo: scheduled prompts: {e}");
                            }
                        }
                        _ = changed => {}
                    }
                }
            }
        }
    }
}

/// Why a prompt whose send was not written ahead is held.
const NOT_SENT: &str = "its send could not be written ahead, so nothing was sent";

fn unreadable_reason(e: &anyhow::Error) -> String {
    format!("its file does not read: {e:#}")
}

/// Why a prompt found mid-send as the node starts is held, not sent again.
fn unconfirmed(a: &Sending) -> String {
    format!(
        "unconfirmed: a {} send began at {} and was never recorded, so it may or may not have reached its targets; check the agent before editing or resuming the prompt",
        a.trigger, a.started_at
    )
}

/// Why a prompt whose changed sends do not read is held: sending its
/// plain schedule instead could send what the user moved or skipped.
/// None for a prompt whose changes read, or that has none.
fn changes_held(prompt: &ScheduledPrompt) -> Option<String> {
    let e = prompt.send_changes().err()?;
    Some(format!(
        "its changed sends do not read ({e}); it sends nothing and keeps them in its file until they are mended by hand or the prompt is deleted"
    ))
}

/// A file that does not read, listed as a held prompt of its own.
fn unreadable(id: String, e: &anyhow::Error) -> ScheduledPrompt {
    ScheduledPrompt {
        name: format!("Unreadable prompt {id}"),
        id,
        prompt: String::new(),
        targets: vec![],
        session_ids: Default::default(),
        schedule: Schedule::default(),
        changed_sends: vec![],
        enabled: false,
        paused: true,
        next_send: None,
        last_send: None,
        last_status: ERROR.into(),
        created_by: String::new(),
        updated_by: String::new(),
        created_at: Timestamp::UNIX_EPOCH,
        updated_at: Timestamp::UNIX_EPOCH,
        recent_sends: vec![],
        audit: vec![],
        held: unreadable_reason(e),
        sending: None,
        replaced: vec![],
    }
}

/// Moves the prompt on past `after`: lets go of the changes `after` has
/// left behind ([`retire`]) and sets `next_send` to the first send that
/// goes after it, changed sends counted. A once whose time has passed has
/// no next send, and that is no fault: it has sent, or was sent when the
/// node came back.
fn recompute(prompt: &mut ScheduledPrompt, after: Timestamp) -> Result<(), Invalid> {
    retire(prompt, after);
    prompt.next_send =
        if !prompt.enabled || prompt.paused || schedule::passed(&prompt.schedule, after) {
            None
        } else {
            let changes = prompt.send_changes()?;
            Some(schedule::next_effective(&prompt.schedule, &changes, after)?.effective)
        };
    Ok(())
}

/// Lets go of each change both of whose times are at or before `after`:
/// a skip once its own time is, a move once the time it was moved from
/// (whose send it keeps from going) and the time it goes are. One still
/// to keep its own time from sending, or still to go, stays.
fn retire(prompt: &mut ScheduledPrompt, after: Timestamp) {
    prompt.changed_sends.retain(|c| {
        c.nominal > after || matches!(c.change, schedule::SendChange::MoveTo(at) if at > after)
    });
}

/// Audits the sends that came due at `due` and did not go, `how` saying why.
fn audit_missed(prompt: &mut ScheduledPrompt, now: Timestamp, due: &[Timestamp], how: &str) {
    if let Some(words) = late::missed_words(due, how) {
        audit(prompt, now, "", late::MISSED, &words);
    }
}

/// When each of a live prompt's sends that has come due by `now` and not
/// gone was due: what moving it on to now, without sending, passes over.
fn missed_by(prompt: &ScheduledPrompt, now: Timestamp) -> Vec<Timestamp> {
    let due = match prompt.live() {
        true => prompt.next_scheduled_send(now).ok().flatten(),
        false => None,
    };
    match due.filter(|d| d.effective <= now) {
        Some(due) => {
            // One the node stopped in the middle of may have gone: held as
            // unconfirmed, it is not said to have been missed.
            let begun = (prompt.sending.as_ref()).is_some_and(|s| s.trigger == SCHEDULED);
            let mut missed = vec![];
            if !begun {
                missed.push(due.effective);
            }
            missed.extend(passed_over(prompt, due, now));
            missed
        }
        None => vec![],
    }
}

/// When each send that went by after `due` and by `until` without being
/// sent was due: the ones a node that was down, or a send that waited,
/// passes over.
fn passed_over(prompt: &ScheduledPrompt, due: ScheduledSend, until: Timestamp) -> Vec<Timestamp> {
    // Every minute for two months, so the count and the newest are true.
    const MOST: usize = 100_000;
    let Ok(changes) = prompt.send_changes() else {
        return vec![];
    };
    let (Ok(from), Ok(until)) = (
        Ok::<_, jiff::Error>(due.effective),
        until.checked_add(jiff::SignedDuration::from_nanos(1)),
    ) else {
        return vec![];
    };
    // The due send is counted out by identity, so a send sharing its
    // instant (which a check refuses) would still be counted as missed.
    // An interval's sends are in step with the due one.
    let first = (!due.moved()).then_some(due.effective);
    schedule::effective_between(&prompt.schedule, &changes, first, from, until, MOST)
        .0
        .iter()
        .filter(|send| **send != due && send.effective >= due.effective)
        .map(|send| send.effective)
        .collect()
}

/// A live prompt is given a once's time still to come; a paused one (a
/// copy of a once that has sent) may keep a passed one.
fn not_passed(s: &Schedule, now: Timestamp) -> Result<(), Invalid> {
    if schedule::passed(s, now) {
        return Err(Invalid::new("the time to send once has passed"));
    }
    Ok(())
}

fn audit(prompt: &mut ScheduledPrompt, at: Timestamp, actor: &str, action: &str, message: &str) {
    prompt.audit.push(AuditEntry {
        at,
        actor: actor.into(),
        action: action.into(),
        message: message.into(),
    });
    let over = prompt.audit.len().saturating_sub(MAX_AUDIT);
    prompt.audit.drain(..over);
}

fn safe_session(name: &str) -> bool {
    (1..=50).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn safe_user(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

/// `tsk_<ms in base 36>_<8 hex>`, CHROTE's shape.
fn new_id(prefix: &str, now: Timestamp) -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_i128(now.as_nanosecond());
    let random = h.finish() as u32;
    let mut ms = now.as_millisecond().max(0) as u64;
    let mut base36 = vec![];
    loop {
        base36.push(b"0123456789abcdefghijklmnopqrstuvwxyz"[(ms % 36) as usize]);
        ms /= 36;
        if ms == 0 {
            break;
        }
    }
    base36.reverse();
    format!(
        "{prefix}_{}_{random:08x}",
        String::from_utf8(base36).expect("ascii")
    )
}

/// Refused as stale when the caller saw the prompt at `seen` and it has
/// changed since.
fn stale(id: &str, prompt: &ScheduledPrompt, seen: Option<Timestamp>) -> Result<()> {
    match seen {
        Some(seen) if seen != prompt.updated_at => Err(Error::Stale(format!(
            "{id} was changed at {} since it was read at {seen}; read it again",
            prompt.updated_at
        ))),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests;
