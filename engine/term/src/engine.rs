//! Lists tmux sessions and follows the panes consumers need through control
//! mode, keeping their screens in memory.
//!
//! One control-mode client per followed session. Each client attaches with
//! `-f ignore-size` and sends no `refresh-client -C`, so it is never a sizing
//! candidate (issue #4 proved it) until an app claims the sizing seat. Each pane is
//! owned by the first session that lists it, so a window linked into two
//! sessions is fed once.
//!
//! A pane is seeded from `capture-pane` and then fed every `%output` byte.
//! Output from before the capture is already in it, but tmux may send some
//! from after it in front of its reply. So a pane that writes while it is
//! seeded is paused for this client, and seeded as it is continued.
//!
//! Clients also attach with `pause-after`, so falling behind a flood costs
//! tmux nothing: it pauses the pane for us instead of buffering its output or
//! dropping the client as too far behind. A paused pane is continued and
//! seeded again. Viewers get the new screen like any reseed.
//!
//! A pane's history is read through the same client ([`Engine::history`]), so
//! viewers get it in step: at the place among the updates that it was read at.
//! Where another pane's flood keeps that place in doubt, the engine has tmux
//! pause the pane for this client, and reads both history and screen as it
//! continues it. Viewers then get that screen first.
//!
//! Claiming the sizing seat makes the session's own client a sizing client
//! at the app's grid and the client tmux counts as used last, so under
//! tmux's `window-size latest` the window takes the app's size; typing in
//! any other client hands it to that client, as tmux always does. Nobody
//! is detached and no other client's flags change ([`Seat`]).

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::num::NonZeroU16;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result, anyhow, bail};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tokio::sync::{Notify, broadcast, mpsc, oneshot, watch};
use tokio::task::JoinHandle;

use crate::backend::Backend;
use crate::control::{self, Event, Notification, PaneId};
use crate::utf8::Utf8Gate;
use crate::waiting::harness::Harness;

mod answering;
mod delivery;
use answering::Answering;
pub use answering::Unanswered;
pub use delivery::{
    Asked, Delivering, Drafted, HarnessGone, NotReady, NotSubmitted, PaneInputBlocked, SCREEN_WAIT,
    Typed, Typist, Untaken,
};
use delivery::{Deliveries, Delivery, Left, Readiness, Withheld};

/// How long a delivery into a just-launched pane waits for the pane to get
/// ready for a paste (#242): an agent harness can take seconds to start.
pub const READY_WAIT: Duration = Duration::from_secs(30);

/// How often to look for a tmux server while there isn't one. This is the
/// spike's one timer; watching the socket directory with inotify replaces it.
const NO_SERVER_RETRY: Duration = Duration::from_secs(1);

/// A server that takes longer than this to say what it holds is silent
/// ([`Unlisted::is_silent`]): a stopped tmux takes a question and never answers.
const ANSWERS_WITHIN: Duration = Duration::from_secs(4);

/// How long who asks for a listing waits for the screens it reads too. One
/// that shows more slowly is read on, until someone asks again.
const SCREENS_WITHIN: Duration = Duration::from_secs(1);

/// Scrollback lines kept per pane in memory. Zero for now: at vt100's cell
/// size, 50 panes of 200 columns with 1000 lines each would be hundreds of
/// megabytes. Scrollback search is a later design question (issue #3).
const SCROLLBACK_LINES: usize = 0;

/// The largest grid a claim may ask for. tmux refuses more than 10000.
const MAX_GRID: u16 = 10000;

/// A session counts as active for this long after its last output.
const ACTIVE_FOR: Duration = Duration::from_secs(5);

/// The engine's waits that a test may want shorter than a person needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EngineTimings {
    /// A session counts as active for this long after its last output.
    pub active_for: Duration,
}

impl Default for EngineTimings {
    fn default() -> EngineTimings {
        EngineTimings {
            active_for: ACTIVE_FOR,
        }
    }
}

/// Output this soon after a session's window changed size, with nothing
/// typed since, is the programs redrawing for it, and leaves the session's
/// last output where it was.
const REDRAW_FOR: Duration = Duration::from_secs(1);

/// A pane whose size changed may start its redraw later than
/// [`REDRAW_FOR`], as a shell on a loaded machine does: its first text
/// within this long of the new size opens a [`REDRAW_FOR`] of its own, in
/// which output is a redraw only if the screen shows no text it did not
/// show before (ahjo-otk5).
const REDRAW_WAIT: Duration = Duration::from_secs(3);

/// How many layouts back a pane's text is remembered to tell a redraw by.
const REDRAW_LAYOUTS: usize = 4;

/// After output, how long until the screens are read for a waiting prompt.
/// At most one look per this long while output flows, and always one after
/// the last of it.
const LOOK_AFTER: Duration = Duration::from_millis(500);

/// A session nobody follows has its screens read for a waiting prompt once
/// it wrote and has then been quiet this long (tmux counts whole seconds)…
const QUIET_READ: Duration = Duration::from_secs(1);

/// …or, while it keeps writing, this long after the last read.
const BUSY_READ: Duration = Duration::from_secs(5);

/// A session's badge facts, read when its windows or clients change, when
/// it goes quiet after output (a program started or ended), after text that
/// came as the window resized, and when a browser connects. Not a tmux subscription: those cost tmux a format
/// evaluation per session every second, idle or not. An option set by hand
/// (`mouse`, `window-size`) shows at the next of those. The issue's marks
/// ([`ISSUE_MARK`], [`DEDICATED_MARK`]) and the folders are last, tabs
/// between them: they may hold spaces or be empty.
const FACTS_FORMAT: &str = "#{session_windows} #{session_attached} #{window-size} #{mouse} #{pane_pid} #{pane_current_command} #{session_id}\t#{session_created}\t#{@ahjo-dedicated}\t#{@ahjo-issue}\t#{session_path}\t#{pane_current_path}";

/// The session option holding the canonical reference of the issue the
/// session works on. Being the session's own, it lasts through renames and
/// node restarts and goes with the session.
pub const ISSUE_MARK: &str = "@ahjo-issue";

/// The session option of a session started for one issue alone, holding
/// [`dedicated_to`] that session and issue. It counts only while both match,
/// so neither a value inherited from the server's options nor another issue
/// set since leaves a session dedicated.
pub const DEDICATED_MARK: &str = "@ahjo-dedicated";

/// What [`DEDICATED_MARK`] holds on `session`, by its id, started for `issue`.
pub fn dedicated_to(session: &str, issue: &str) -> String {
    format!("{session} {issue}")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub sessions: Vec<SessionSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSnapshot {
    /// tmux's session id, like `$3`.
    pub id: String,
    pub name: String,
    pub panes: Vec<PaneSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneSnapshot {
    pub id: PaneId,
    pub cols: u16,
    pub rows: u16,
    /// False until the pane has been seeded from tmux.
    pub synced: bool,
    /// The visible screen as plain text, one line per row.
    pub text: String,
}

/// The running follower. Dropping it stops following without touching tmux
/// beyond detaching its own clients.
pub struct Engine {
    shared: Arc<Shared>,
    supervisor: Mutex<Option<JoinHandle<()>>>,
    stop: Mutex<Option<oneshot::Sender<()>>>,
}

struct Shared {
    /// What is asked of the server goes through here ([`answering`]).
    backend: Arc<dyn Backend>,
    /// The backend itself, for the listing.
    unguarded: Arc<dyn Backend>,
    /// The last listing failed because the server did not answer in time.
    /// Changes with [`State::unlisted`], under its lock.
    is_silent: Arc<AtomicBool>,
    lazy: bool,
    timings: EngineTimings,
    state: Mutex<State>,
    /// Bumped whenever the set of sessions or panes changes.
    generation: watch::Sender<u64>,
    /// Each rename once, as (old name, new name), whoever made it.
    renamed: broadcast::Sender<(String, String)>,
    /// How many are looking at the session list ([`Engine::look`]); while
    /// none are, the supervisor lists the server only when asked or told.
    lookers: AtomicUsize,
    /// When someone last began to: each count of a session's clients made
    /// since is told, also one that is as before.
    looked_at: Mutex<Option<Instant>>,
    /// Asks the supervisor to list the server now.
    wake: Notify,
    /// How many times [`Engine::fresh`] has asked for a listing.
    asks: AtomicU64,
    /// As each listing of the server finishes, how many had asked for one
    /// when it started.
    listings: watch::Sender<u64>,
}

#[derive(Default)]
struct State {
    sessions: BTreeMap<String, Session>,
    panes: HashMap<PaneId, Pane>,
    /// The supervisor has listed the server's sessions once.
    listed: bool,
    /// Why the last listing failed, if it did: the sessions and their names
    /// are then those of an earlier one, or none.
    unlisted: Option<String>,
    /// When the last listing that did not fail was made.
    listed_at: Option<SystemTime>,
    /// Sessions launched to run a harness that no listing has held yet
    /// ([`Engine::runs_harness`]). One that the next listing lacks has gone,
    /// and its id may come again.
    launched: HashMap<String, Start>,
    /// The panes some of whose keys were refused, as their server did not
    /// answer.
    refused: HashMap<PaneId, Left>,
}

/// A server whose last listing failed ([`Engine::unlisted`]).
#[derive(Clone, Debug)]
pub struct Unlisted {
    pub why: String,
    /// It did not answer at all, so nothing else asked of it is answered
    /// either.
    pub is_silent: bool,
    /// When the sessions told instead were listed; `None` when none ever were.
    pub listed_at: Option<SystemTime>,
}

struct Session {
    replace_invalid_utf8: bool,
    name: String,
    panes: Vec<PaneId>,
    requests: mpsc::Sender<Request>,
    /// Who holds the session's sizing seat through us, if anyone.
    seat: Option<u64>,
    facts: Option<Facts>,
    /// When tmux was asked for the clients `facts` counts.
    counted: Option<Instant>,
    activity: Activity,
    /// A listing-only session has no control client until output is needed.
    follow: Option<Arc<Notify>>,
    following: bool,
    /// While nobody follows it: the last activity tmux counted when its
    /// screens were read for a waiting prompt, whether that read came after
    /// the second of it had passed, and when it was made.
    read: Option<(Option<SystemTime>, bool, tokio::time::Instant)>,
    /// When such a read of it last began, whether or not it ended.
    tried: Option<tokio::time::Instant>,
    /// It was launched to run a harness, not as a shell
    /// ([`Engine::runs_harness`]).
    harness: bool,
    start: Start,
    /// A listing that reads panes has ended since this was made, so a session
    /// without any gets none before the next one.
    was_read: bool,
}

impl Session {
    fn need_output(&mut self) {
        if !self.following {
            self.following = true;
            if let Some(follow) = &self.follow {
                follow.notify_one();
            }
        }
    }
}

struct Pane {
    /// The session whose client feeds this pane.
    owner: String,
    /// Its first process.
    pid: String,
    command: String,
    screen: vt100::Parser,
    synced: bool,
    /// A capture has been asked for and not yet applied.
    seeding: bool,
    /// The capture waiting for its cursor reply.
    capture: Option<Vec<String>>,
    /// The pane's size just before the capture, as `(rows, cols)`. The
    /// cursor reply's must match it for the capture to be seeded at it.
    capture_size: Option<(NonZeroU16, NonZeroU16)>,
    /// Which of its seeds the replies still to come are for: those of one
    /// that was started over are not taken.
    seed: u64,
    /// It wrote as it was seeded, and what the seed holds of that output is
    /// not known ([`reseed`]).
    wrote_seeding: bool,
    /// tmux was asked to pause it for this client, to read it in step
    /// ([`continue_and_read`]).
    pausing: bool,
    /// What it wrote since it was continued, until the screen read as it
    /// was continued has come.
    held: Option<Vec<Vec<u8>>>,
    /// Updates for whoever is watching this pane. `None` while nobody is.
    viewers: Option<broadcast::Sender<PaneUpdate>>,
    /// Counts changes to the screen, so the overview sends only what moved.
    changes: u64,
    /// A character the output left half done (issue #29).
    utf8: Utf8Gate,
    /// The question the screen asks the user, if it asks one, as of the
    /// last look at it.
    waiting: Option<String>,
    /// `changes` at that look.
    looked: u64,
    /// When Ahjo last typed or sent into the pane: a program shows what it
    /// made of that only a moment later.
    input_at: Option<Instant>,
    /// When tmux was last seen to give the pane a new size, and when its
    /// program first wrote text after that: its redraw for the size began.
    resized: Option<(tokio::time::Instant, Option<tokio::time::Instant>)>,
    /// How far the read of its history is, once asked for and not yet told.
    reading: Option<Reading>,
}

/// A read of a pane's history that viewers have not been told of.
enum Reading {
    /// Asked for with the pane running, for the `reads`th time.
    Running { wrote: bool, reads: u8 },
    /// To be asked for as the pane is continued from a pause.
    Wanted,
    /// Asked for together with the pane's screen as it was continued, and
    /// the history once it came.
    Continued { text: Option<Arc<str>> },
}

/// Reads of a running pane's history before it is paused to read it. A pause
/// starts every viewer over from a fresh screen; another read disturbs none.
const RUNNING_READS: u8 = 5;

/// What a viewer of a pane receives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaneUpdate {
    /// The whole screen, to draw onto a reset terminal of this size. Sent
    /// first, and again whenever the pane is reseeded.
    Screen {
        cols: u16,
        rows: u16,
        bytes: Arc<[u8]>,
    },
    /// Bytes the pane wrote after the last screen.
    Output(Arc<[u8]>),
    /// The pane's history and screen ([`crate::search::capture`]'s text) as
    /// they were after the updates before this one and before those after it.
    /// `None` if it could not be read.
    History(Option<Arc<str>>),
}

/// A subscription to one pane: the screen as it is now, if the pane is
/// seeded, and every update after it.
pub struct PaneStream {
    pub screen: Option<PaneUpdate>,
    pub updates: broadcast::Receiver<PaneUpdate>,
}

/// How many updates a slow viewer may fall behind before it is sent a fresh
/// screen instead.
const VIEWER_BACKLOG: usize = 256;

/// A pane's visible screen as plain text, one line per row with trailing
/// blanks trimmed, for the overview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thumbnail {
    pub pane: PaneId,
    pub cols: u16,
    pub rows: u16,
    pub text: String,
}

/// What one overview has been sent, for [`Engine::thumbnails`].
#[derive(Debug, Default)]
pub struct Sent {
    /// Each pane's change count when it was last sent, and the round it was
    /// sent in.
    sent: HashMap<PaneId, (u64, u64)>,
    round: u64,
}

impl Sent {
    /// Whether this pane has been sent and is still shown.
    pub fn has(&self, pane: PaneId) -> bool {
        self.sent.contains_key(&pane)
    }

    /// How many panes have been sent and are still shown.
    pub fn len(&self) -> usize {
        self.sent.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sent.is_empty()
    }
}

/// A session and its panes, without their contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionInfo {
    pub id: String,
    pub name: String,
    pub panes: Vec<PaneInfo>,
    /// Who holds the sizing seat through us, as given to [`Engine::claim`].
    pub seat: Option<u64>,
    /// `None` until tmux has told us.
    pub facts: Option<Facts>,
    /// When tmux was asked for the clients that [`Facts::foreign_clients`]
    /// counts: one who attached since may be missing. `None` until counted.
    pub counted: Option<Instant>,
    pub activity: Activity,
    /// Panes whose screen asks the user something, and the question
    /// (empty if it isn't on screen). See [`crate::waiting`].
    pub waiting: Vec<(PaneId, String)>,
    /// Whose tmux server it is on, if not the service user's own. Set by
    /// the server hub.
    pub user: Option<String>,
    /// Its server does not answer ([`Unlisted::is_silent`]): the rest is as
    /// it last was.
    pub is_silent: bool,
}

/// One pane's identity, dimensions and foreground program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneInfo {
    pub id: PaneId,
    pub cols: u16,
    pub rows: u16,
    pub command: String,
}

/// What makes a session not what it looks like (ADR-0017 decision 7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    /// When it was made, in Unix seconds: with its id, what tells it from
    /// one of another run of tmux. `None` where its server does not say.
    pub created: Option<i64>,
    /// tmux windows in the session.
    pub windows: u32,
    /// Clients attached other than ours: an SSH user, another tool.
    pub foreign_clients: u32,
    /// The current window's `window-size` is `manual`: its size is fixed.
    pub pinned: bool,
    /// The `mouse` option.
    pub mouse: bool,
    /// What the active pane runs, as tmux names it (`claude`, `bash`).
    pub command: String,
    /// The folder the session was started in; empty where its server does
    /// not say.
    pub launch_folder: String,
    /// The active pane's folder.
    pub path: String,
    /// The issue it works on ([`ISSUE_MARK`]).
    pub issue: Option<String>,
    /// It was started for that issue alone ([`DEDICATED_MARK`]).
    pub dedicated: bool,
}

impl Facts {
    /// Parses a value of [`FACTS_FORMAT`].
    fn parse(value: &str) -> Option<Facts> {
        let mut fields = value.splitn(7, ' ');
        let windows = fields.next()?.parse().ok()?;
        let attached: u32 = fields.next()?.parse().ok()?;
        let pinned = fields.next()? == "manual";
        let mouse = fields.next()? == "1";
        let command = program(
            fields.next().unwrap_or_default(),
            fields.next().unwrap_or_default(),
        );
        let mut last = fields.next().unwrap_or_default().splitn(6, '\t');
        let mut next = || last.next().unwrap_or_default().to_owned();
        let (session, created, dedicated) = (next(), next(), next());
        let (issue, launch_folder, path) = (next(), next(), next());
        Some(Facts {
            created: created.parse().ok(),
            windows,
            // Ours is one of them.
            foreign_clients: attached.saturating_sub(1),
            pinned,
            mouse,
            command,
            launch_folder,
            path,
            dedicated: !issue.is_empty() && dedicated == dedicated_to(&session, &issue),
            issue: (!issue.is_empty()).then_some(issue),
        })
    }
}

/// Whether a session's panes have been writing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Activity {
    /// Output in the last few seconds.
    pub active: bool,
    /// When a pane last wrote, if known. Updated when the session goes idle,
    /// not on every write.
    pub last_output: Option<SystemTime>,
}

enum Request {
    Input(delivery::Input),
    Claim { cols: u16, rows: u16 },
    Release,
    RefreshFacts,
    History(PaneId),
    Send(Delivery),
    Stop,
}

enum SupervisorMsg {
    Rediscover,
    Ended(String),
}

impl Engine {
    /// Starts following the sessions on `backend`. Returns immediately;
    /// sessions show up in [`Engine::snapshot`] as they are found.
    pub fn start(backend: impl Backend) -> Engine {
        Self::start_mode(backend, false, EngineTimings::default())
    }

    /// Lists sessions without attaching until a consumer needs pane output.
    pub fn start_lazy(backend: impl Backend) -> Engine {
        Self::start_mode(backend, true, EngineTimings::default())
    }

    /// [`Engine::start_lazy`] with waits of the caller's.
    pub fn start_lazy_timed(backend: impl Backend, timings: EngineTimings) -> Engine {
        Self::start_mode(backend, true, timings)
    }

    fn start_mode(backend: impl Backend, lazy: bool, timings: EngineTimings) -> Engine {
        let (generation, _) = watch::channel(0);
        let unguarded: Arc<dyn Backend> = Arc::new(backend);
        let is_silent = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Shared {
            backend: Arc::new(Answering {
                backend: unguarded.clone(),
                is_silent: is_silent.clone(),
            }),
            unguarded,
            is_silent,
            lazy,
            timings,
            state: Mutex::new(State::default()),
            generation,
            renamed: broadcast::channel(16).0,
            lookers: AtomicUsize::new(0),
            looked_at: Mutex::default(),
            wake: Notify::new(),
            asks: AtomicU64::new(0),
            listings: watch::channel(0).0,
        });
        let (stop, stopped) = oneshot::channel();
        let supervisor = tokio::spawn(supervise(shared.clone(), stopped));
        Engine {
            shared,
            supervisor: Mutex::new(Some(supervisor)),
            stop: Mutex::new(Some(stop)),
        }
    }

    /// Starts a fixed-size session owned by the caller.
    pub async fn create_session(&self, spec: crate::SessionSpec) -> Result<crate::SessionRef> {
        spec.validate()?;
        let created = self.shared.backend.create_session(&spec).await?;
        // The list takes it in now, not when someone next looks.
        self.shared.wake.notify_one();
        Ok(created)
    }

    /// Kills an owned session only on the server which created it.
    pub async fn kill_session(&self, session: &crate::SessionRef) -> Result<()> {
        self.shared.backend.kill_session(session).await
    }

    /// Check the recorded server generation and immutable ids before
    /// reattaching to an owned session after a node restart.
    pub async fn verify_session(&self, session: &crate::SessionRef) -> Result<()> {
        let reply = self
            .unhurried()
            .command(&[
                "display-message",
                "-p",
                "-t",
                &session.session_id,
                "#{session_id} #{pane_id} #{pid} #{start_time}",
            ])
            .await?;
        let current = crate::owned::parse_ref(&reply)?;
        if current != *session {
            bail!("owned seat identity or server generation changed");
        }
        Ok(())
    }

    /// The session named exactly `name` on this server, if any, whoever
    /// started it; no server running means none, but a server it cannot
    /// reach is an error.
    pub async fn find_session(&self, name: &str) -> Result<Option<crate::SessionRef>> {
        Ok(self.named(name).await?.map(|(session, _)| session))
    }

    /// The seat named exactly `name`: a session [`Engine::create_session`]
    /// started under that name, which a crashed owner finds again before it
    /// could record its identity. A session that only has the name, as one
    /// a person started, is not a seat.
    pub async fn find_seat(&self, name: &str) -> Result<Option<crate::SessionRef>> {
        Ok(self
            .named(name)
            .await?
            .and_then(|(session, seat)| seat.then_some(session)))
    }

    /// The session named exactly `name`, and whether it is a seat created
    /// under that name.
    async fn named(&self, name: &str) -> Result<Option<(crate::SessionRef, bool)>> {
        let target = format!("{name}:");
        let format = format!(
            "#{{session_name}} #{{session_id}} #{{pane_id}} #{{pid}} #{{start_time}} seat=#{{{}}}",
            crate::owned::SEAT_MARK
        );
        let reply = match self
            .unhurried()
            .command(&["display-message", "-p", "-t", &target, &format])
            .await
        {
            Ok(reply) => reply,
            Err(error) if no_session(&error) || no_server(&error) => {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        // A session without the mark leaves nothing after `seat=`.
        let reply = reply.trim_end_matches(['\r', '\n']);
        let Some((identity, mark)) = reply.rsplit_once(" seat=") else {
            bail!("invalid session identity from backend");
        };
        Self::identity(name, identity, mark == name)
    }

    fn identity(name: &str, reply: &str, seat: bool) -> Result<Option<(crate::SessionRef, bool)>> {
        match reply.split_once(' ') {
            // tmux falls back to a prefix match when no name is exact.
            Some((found, _)) if found != name => Ok(None),
            Some((_, identity)) => Ok(Some((crate::owned::parse_ref(identity)?, seat))),
            None => bail!("invalid session identity from backend"),
        }
    }

    /// The server of sessions this engine follows. What is asked of it has
    /// a limit, and is refused at once while it is silent.
    pub fn backend(&self) -> &Arc<dyn Backend> {
        &self.shared.backend
    }

    /// The same server for who waits, however long, until it answers: a
    /// relay's step in a task of its own would fail for good on "did not
    /// answer" while its agent works on. Never for what holds up others.
    pub fn unhurried(&self) -> &Arc<dyn Backend> {
        &self.shared.unguarded
    }

    pub fn snapshot(&self) -> Snapshot {
        let state = self.shared.state.lock().unwrap();
        let sessions = state
            .sessions
            .iter()
            .map(|(id, session)| SessionSnapshot {
                id: id.clone(),
                name: session.name.clone(),
                panes: session
                    .panes
                    .iter()
                    .filter_map(|pane_id| {
                        let pane = state.panes.get(pane_id)?;
                        let (rows, cols) = pane.screen.screen().size();
                        Some(PaneSnapshot {
                            id: *pane_id,
                            cols: cols.get(),
                            rows: rows.get(),
                            synced: pane.synced,
                            text: pane.screen.screen().contents(),
                        })
                    })
                    .collect(),
            })
            .collect();
        Snapshot { sessions }
    }

    /// The sessions and their panes' sizes, without screen contents.
    pub fn sessions(&self) -> Vec<SessionInfo> {
        let state = self.shared.state.lock().unwrap();
        let is_silent = self.shared.is_silent.load(Ordering::SeqCst);
        state
            .sessions
            .iter()
            .map(|(id, session)| SessionInfo {
                is_silent,
                id: id.clone(),
                name: session.name.clone(),
                panes: session
                    .panes
                    .iter()
                    .filter_map(|id| {
                        let pane = state.panes.get(id)?;
                        let (rows, cols) = pane.screen.screen().size();
                        Some(PaneInfo {
                            id: *id,
                            cols: cols.get(),
                            rows: rows.get(),
                            command: pane.command.clone(),
                        })
                    })
                    .collect(),
                seat: session.seat,
                facts: session.facts.clone(),
                counted: session.counted,
                activity: session.activity,
                waiting: session
                    .panes
                    .iter()
                    .filter_map(|id| Some((*id, state.panes.get(id)?.waiting.clone()?)))
                    .collect(),
                user: None,
            })
            .collect()
    }

    /// The first pane of every session, as plain text, if its screen changed
    /// since `seen` last had it: at most `limit`, those waiting longest
    /// first, so a few busy sessions can't starve the rest and the cost has a
    /// ceiling however many are busy. Updates `seen` and forgets panes that
    /// went. The first pane is the one a tile or Peek shows by default.
    pub fn thumbnails(&self, seen: &mut Sent, limit: usize) -> Vec<Thumbnail> {
        let mut state = self.shared.state.lock().unwrap();
        for session in state.sessions.values_mut() {
            session.need_output();
        }
        let mut shown = Vec::with_capacity(state.sessions.len());
        let mut waiting = Vec::new();
        for session in state.sessions.values() {
            let Some(&id) = session.panes.first() else {
                continue;
            };
            let Some(pane) = state.panes.get(&id).filter(|pane| pane.synced) else {
                continue;
            };
            shown.push(id);
            match seen.sent.get(&id) {
                Some(&(changes, _)) if changes == pane.changes => {}
                sent => waiting.push((sent.map_or(0, |&(_, round)| round), id, pane)),
            }
        }
        seen.sent.retain(|id, _| shown.contains(id));
        waiting.sort_by_key(|&(round, ..)| round);
        seen.round += 1;
        waiting
            .into_iter()
            .take(limit)
            .map(|(_, id, pane)| {
                seen.sent.insert(id, (pane.changes, seen.round));
                let screen = pane.screen.screen();
                let (rows, cols) = screen.size();
                let lines: Vec<String> = screen
                    .rows(0, cols.get())
                    .map(|row| row.trim_end().to_owned())
                    .collect();
                Thumbnail {
                    pane: id,
                    cols: cols.get(),
                    rows: rows.get(),
                    text: lines.join("\n"),
                }
            })
            .collect()
    }
    /// Starts watching a pane. Nothing is lost or repeated between the screen
    /// returned here and the first update. `None` if the pane doesn't exist.
    pub fn subscribe(&self, pane: PaneId) -> Option<PaneStream> {
        let mut state = self.shared.state.lock().unwrap();
        let owner = state.panes.get(&pane)?.owner.clone();
        state.sessions.get_mut(&owner)?.need_output();
        let pane = state.panes.get_mut(&pane)?;
        let updates = pane
            .viewers
            .get_or_insert_with(|| broadcast::channel(VIEWER_BACKLOG).0)
            .subscribe();
        let screen = pane.synced.then(|| pane.screen_update());
        Some(PaneStream { screen, updates })
    }

    /// A fresh screen for a pane, for a viewer that fell behind.
    pub fn screen(&self, pane: PaneId) -> Option<PaneUpdate> {
        let mut state = self.shared.state.lock().unwrap();
        let owner = state.panes.get(&pane)?.owner.clone();
        state.sessions.get_mut(&owner)?.need_output();
        let pane = state.panes.get(&pane)?;
        pane.synced.then(|| pane.screen_update())
    }

    /// Asks for a pane's history, which each of its viewers then gets as a
    /// [`PaneUpdate::History`] among its updates. One read answers everyone
    /// who asked before it is told.
    pub async fn history(&self, pane: PaneId) -> Result<()> {
        let requests = {
            let mut state = self.shared.state.lock().unwrap();
            let owner = (state.panes.get(&pane))
                .context("unknown pane")?
                .owner
                .clone();
            let session = state.sessions.get_mut(&owner).context("unknown session")?;
            session.need_output();
            session.requests.clone()
        };
        self.shared.tell(&requests, Request::History(pane)).await
    }

    /// Reads the visible cells and cursor together from the held screen.
    pub fn read_screen(&self, pane: PaneId) -> Option<crate::Screen> {
        let mut state = self.shared.state.lock().unwrap();
        let owner = state.panes.get(&pane)?.owner.clone();
        state.sessions.get_mut(&owner)?.need_output();
        let pane = state.panes.get(&pane)?;
        pane.synced
            .then(|| crate::Screen::from_vt(pane.screen.screen()))
    }

    /// When Ahjo last typed into the pane, or last finished a send into it.
    pub fn input_at(&self, pane: PaneId) -> Option<Instant> {
        let state = self.shared.state.lock().unwrap();
        state.panes.get(&pane)?.input_at
    }

    /// A pane's visible screen as plain text, one line per row, once seeded.
    pub fn text(&self, pane: PaneId) -> Option<String> {
        let mut state = self.shared.state.lock().unwrap();
        let owner = state.panes.get(&pane)?.owner.clone();
        state.sessions.get_mut(&owner)?.need_output();
        let pane = state.panes.get(&pane)?;
        pane.synced.then(|| pane.screen.screen().contents())
    }

    /// Returns once the server's sessions have been listed and each listed
    /// session's panes are known, or could not be read: what [`Engine::sessions`]
    /// says right after [`Engine::start`] is not yet what the server holds.
    pub async fn ready(&self) {
        let mut changed = self.shared.generation.subscribe();
        while !self.shared.state.lock().unwrap().ready() {
            if changed.changed().await.is_err() {
                return;
            }
        }
    }

    /// Someone looks at the session list until the guard is dropped (an
    /// app connected): sessions this engine does not follow are listed
    /// again every second meanwhile. With nobody looking, the server is
    /// listed only when [`Engine::fresh`] asks or a follower hears of a
    /// change from tmux. The next count of each session's clients is told
    /// even if it is as before ([`SessionInfo::counted`]).
    pub fn look(&self) -> Looking {
        *self.shared.looked_at.lock().unwrap() = Some(Instant::now());
        self.shared.lookers.fetch_add(1, Ordering::SeqCst);
        self.shared.wake.notify_one();
        Looking(self.shared.clone())
    }

    /// Returns once the server has been listed since this was called, for
    /// an answer that must not be older than the question. A listing under
    /// way does not count: it can have read the server before.
    pub async fn fresh(&self) {
        let mut listed = self.shared.listings.subscribe();
        let ask = self.shared.asks.fetch_add(1, Ordering::SeqCst) + 1;
        self.shared.wake.notify_one();
        let _ = listed.wait_for(|answered| *answered >= ask).await;
    }

    /// Why the last listing of the server failed, if it did.
    /// [`Engine::fresh`] and [`Engine::ready`] return after one that failed
    /// too, and [`Engine::sessions`] then says what an earlier one found.
    pub fn unlisted(&self) -> Option<Unlisted> {
        let state = self.shared.state.lock().unwrap();
        let why = state.unlisted.clone()?;
        Some(Unlisted {
            why,
            is_silent: self.shared.is_silent.load(Ordering::SeqCst),
            listed_at: state.listed_at,
        })
    }

    /// Returns as [`Engine::fresh`] does, or once `wait` is over: the server
    /// is then silent ([`Unlisted::is_silent`]) until it has been listed,
    /// even if it would answer each question of a listing in time.
    pub async fn fresh_within(&self, wait: Duration) {
        if tokio::time::timeout(wait, self.fresh()).await.is_ok() {
            return;
        }
        let told = {
            let mut state = self.shared.state.lock().unwrap();
            let told = !self.shared.is_silent.swap(true, Ordering::SeqCst);
            if told {
                state.unlisted = Some(no_answer(wait));
            }
            told
        };
        if told {
            self.shared.bump();
        }
        // The listing under way may have ended just before.
        self.relist();
    }

    /// Has the server listed again, without waiting for it.
    pub fn relist(&self) {
        self.shared.wake.notify_one();
    }

    /// A receiver that changes whenever sessions or panes come or go.
    pub fn watch(&self) -> watch::Receiver<u64> {
        self.shared.generation.subscribe()
    }

    /// Each session rename on the server, as (old name, new name), whether
    /// Ahjo, CHROTE or tmux itself made it.
    pub fn renames(&self) -> broadcast::Receiver<(String, String)> {
        self.shared.renamed.subscribe()
    }

    /// Types bytes into a pane, through the control client that owns it.
    pub async fn send_input(&self, pane: PaneId, data: Vec<u8>) -> Result<()> {
        self.input(delivery::Input {
            pane,
            data: Typed::Keys(data),
            by: None,
        })
        .await
    }

    /// As [`Engine::send_input`], what a person types at a client. Keys
    /// typed for a harness that has gone go nowhere, and `by` is told. So do
    /// keys a silent server has no room for, with what `by` types there until
    /// it pauses: were the rest taken once the server answers, a line without
    /// its middle would be run.
    pub async fn type_input(&self, pane: PaneId, data: Typed, by: Typist) -> Result<()> {
        let now = tokio::time::Instant::now();
        if let Some(refused) = self.shared.state.lock().unwrap().refused.get_mut(&pane)
            && refused.takes(&by, data.is_ctrl_c(), now)
        {
            return Ok(());
        }
        let typist = Some(by.clone());
        let input = delivery::Input {
            pane,
            data,
            by: typist,
        };
        let taken = self.input(input).await;
        if taken.as_ref().is_err_and(|error| error.is::<Unanswered>()) {
            let now = tokio::time::Instant::now();
            let mut state = self.shared.state.lock().unwrap();
            state.refused.retain(|_, refused| !refused.is_over(now));
            let refused = state.refused.entry(pane);
            (refused.or_insert_with(|| Left::unanswered(pane, now))).refuse(&by, now);
        }
        taken
    }

    async fn input(&self, input: delivery::Input) -> Result<()> {
        let requests = {
            let mut state = self.shared.state.lock().unwrap();
            let owner = state
                .panes
                .get(&input.pane)
                .context("unknown pane")?
                .owner
                .clone();
            let session = state.sessions.get_mut(&owner).context("unknown session")?;
            session.need_output();
            session.requests.clone()
        };
        self.shared.tell(&requests, Request::Input(input)).await
    }

    /// Reads a reason tmux will intercept or ignore input, without sending any.
    pub async fn input_blocked(&self, pane: PaneId) -> Result<Option<String>> {
        let backend = self.backend();
        if !backend.has_pane_modes() {
            return Ok(None);
        }
        let target = format!("%{pane}");
        let reason = backend
            .command(&[
                "display-message",
                "-p",
                "-t",
                &target,
                delivery::INPUT_BLOCKER,
            ])
            .await?;
        let reason = reason.trim();
        Ok((!reason.is_empty()).then(|| reason.to_owned()))
    }

    /// Queues text for delivery into a pane as one paste, then Enter once the
    /// paste has settled, if asked. The future it returns resolves once tmux
    /// has taken the text and the Enter: delivered, not read (CHROTE 2 PRD).
    /// Dropped before the delivery's turn, it withdraws the delivery. Where
    /// the pane asks something that the Enter would answer, nothing goes in
    /// and it resolves to [`Asked`]; where it comes to ask once the text is
    /// in, to [`NotSubmitted`].
    pub async fn deliver(&self, pane: PaneId, text: String, enter: bool) -> Result<Delivering> {
        let (mut delivery, delivering) = Delivery::new(pane, text, enter, None);
        delivery.looks = enter;
        self.queue((delivery, delivering)).await
    }

    /// As [`Engine::deliver`] with Enter, from an agent or Ahjo itself to the
    /// `harness` that runs in the pane: where the user has something half
    /// written in its composer nothing goes in, and it resolves to
    /// [`Drafted`].
    pub async fn deliver_sparing_draft(
        &self,
        pane: PaneId,
        text: String,
        harness: Harness,
    ) -> Result<Delivering> {
        let (mut delivery, delivering) = Delivery::new(pane, text, true, None);
        delivery.looks = true;
        delivery.spares = Some(harness);
        self.queue((delivery, delivering)).await
    }

    /// As [`Engine::deliver`], for the agent that runs in the pane: nothing
    /// goes in once its shell has the terminal back, and it resolves to
    /// [`HarnessGone`]; where the agent quits once the text is in, Enter is
    /// not pressed ([`NotSubmitted`]). A draft in the composer of the harness
    /// it `spares` is left alone ([`Drafted`]). Off Linux the shell cannot be
    /// told.
    pub async fn deliver_to_agent(
        &self,
        pane: PaneId,
        text: String,
        enter: bool,
        spares: Option<Harness>,
    ) -> Result<Delivering> {
        let (mut delivery, delivering) = Delivery::new(pane, text, enter, None);
        delivery.looks = true;
        delivery.spares = spares;
        delivery.shell = Some(self.first_process(pane).await?);
        self.queue((delivery, delivering)).await
    }

    /// The pid of the pane's first process, as tmux tells it now.
    async fn first_process(&self, pane: PaneId) -> Result<String> {
        let target = format!("%{pane}");
        let pid = self
            .shared
            .backend
            .command(&["display-message", "-p", "-t", &target, "#{pane_pid}"])
            .await?;
        Ok(pid.trim().to_owned())
    }

    /// As [`Engine::deliver`], the answer to what the pane asks, and its
    /// Enter: only for a caller that has read the question.
    pub async fn deliver_answer(&self, pane: PaneId, text: String) -> Result<Delivering> {
        self.queue(Delivery::new(pane, text, true, None)).await
    }

    /// As [`Engine::deliver`], into a pane that may still be starting: the
    /// paste waits, up to `wait`, until the pane's program has asked for
    /// bracketed paste, its screen is quiet and asks nothing (#242). A pane
    /// that does not get there gets nothing, and the delivery resolves to
    /// [`NotReady`]. In a session launched to run a harness the text is for
    /// that harness, as a brief is ([`Engine::deliver_brief`]).
    pub async fn deliver_when_ready(
        &self,
        pane: PaneId,
        text: String,
        enter: bool,
        wait: Duration,
    ) -> Result<Delivering> {
        let harness = {
            let state = self.shared.state.lock().unwrap();
            (state.panes.get(&pane))
                .and_then(|pane| state.sessions.get(&pane.owner))
                .is_some_and(|session| session.harness)
        };
        if harness {
            return self.deliver_to_harness(pane, text, enter, wait).await;
        }
        self.queue(Delivery::new(pane, text, enter, Some(wait)))
            .await
    }

    /// Session `id` is being launched to run a harness: a text that waits
    /// for it is never for the shell the harness is started in.
    pub fn runs_harness(&self, id: &str) {
        let mut state = self.shared.state.lock().unwrap();
        match state.sessions.get_mut(id) {
            Some(session) => session.harness = true,
            // A launch may be ahead of the listing.
            None => {
                state.launched.insert(id.to_owned(), Start::default());
            }
        }
    }

    /// The harness session `id` was launched for ([`Engine::runs_harness`])
    /// was not started, so whatever reads there is a shell: a text that waits
    /// for the harness, now or later, resolves to [`HarnessGone`]. Where its
    /// command line went to a shell that was seen, that shell decides.
    pub fn harness_did_not_start(&self, id: &str) {
        let mut state = self.shared.state.lock().unwrap();
        let start = match state.sessions.get(id) {
            Some(session) => session.start.clone(),
            None => state.launched.entry(id.to_owned()).or_default().clone(),
        };
        start.lock().unwrap().failed = true;
    }

    /// As [`Engine::deliver_when_ready`], a brief and its Enter for the
    /// harness that was started in the pane's shell. A shell that has the
    /// terminal back gets nothing, and the delivery resolves to
    /// [`HarnessGone`]; where that cannot be read (off Linux), the pane
    /// counts as the harness's.
    pub async fn deliver_brief(
        &self,
        pane: PaneId,
        text: String,
        wait: Duration,
    ) -> Result<Delivering> {
        self.deliver_to_harness(pane, text, true, wait).await
    }

    async fn deliver_to_harness(
        &self,
        pane: PaneId,
        text: String,
        enter: bool,
        wait: Duration,
    ) -> Result<Delivering> {
        let shell = self.first_process(pane).await?;
        self.queue(Delivery::for_harness(pane, text, enter, wait, shell))
            .await
    }

    /// Types a command line into a shell that was just started, and
    /// submits it: as soon as its line editor reads (bracketed paste on,
    /// nothing asked), with no quiet wait and no settle before Enter, which
    /// only an agent's TUI needs. A shell that does not get there in `wait`
    /// gets nothing, and the delivery resolves to [`NotReady`].
    pub async fn start_in_fresh_shell(
        &self,
        pane: PaneId,
        line: String,
        wait: Duration,
    ) -> Result<Delivering> {
        self.queue(Delivery::into_fresh_shell(pane, line, wait))
            .await
    }

    async fn queue(&self, (delivery, delivering): (Delivery, Delivering)) -> Result<Delivering> {
        let requests = {
            let mut state = self.shared.state.lock().unwrap();
            let owner = state
                .panes
                .get(&delivery.pane)
                .context("unknown pane")?
                .owner
                .clone();
            let session = state.sessions.get_mut(&owner).context("unknown session")?;
            session.need_output();
            session.requests.clone()
        };
        self.shared.tell(&requests, Request::Send(delivery)).await?;
        Ok(delivering)
    }

    /// Takes the sizing seat of the pane's session for `holder`, at this
    /// grid, or follows the grid if `holder` already has it: our client
    /// sizes the window and becomes the client used last ([`Seat`]). A
    /// claim at the same grid takes the window back from a client typed
    /// into since. Another holder simply loses the seat.
    pub async fn claim(&self, pane: PaneId, holder: u64, cols: u16, rows: u16) -> Result<()> {
        // Query the actual pane's window, not the session's selected window:
        // a session can contain several windows with different sizing modes.
        let target = format!("%{pane}");
        let mode = self
            .shared
            .backend
            .command(&["display-message", "-p", "-t", &target, "#{window-size}"])
            .await?;
        if mode.trim() == "manual" {
            bail!("This window has a pinned size and cannot be resized by viewers");
        }
        let (owner, requests) = {
            let mut state = self.shared.state.lock().unwrap();
            let owner = state
                .panes
                .get(&pane)
                .context("unknown pane")?
                .owner
                .clone();
            let session = state.sessions.get_mut(&owner).context("unknown session")?;
            session.need_output();
            (owner, session.requests.clone())
        };
        let (cols, rows) = (cols.clamp(1, MAX_GRID), rows.clamp(1, MAX_GRID));
        let room = self.shared.room(&requests).await?;
        // The seat changes hands as the claim goes in, so whoever has it
        // meanwhile can still give it back, and keeps it if there is no room.
        let before = {
            let mut state = self.shared.state.lock().unwrap();
            let session = state.sessions.get_mut(&owner).context("unknown session")?;
            room.send(Request::Claim { cols, rows });
            session.seat.replace(holder)
        };
        if before != Some(holder) {
            self.shared.bump();
        }
        Ok(())
    }

    /// Gives the pane's session's sizing seat back, if `holder` has it: our
    /// client stops sizing and the window goes to the client used last.
    pub async fn release(&self, pane: PaneId, holder: u64) -> Result<()> {
        let requests = {
            let mut state = self.shared.state.lock().unwrap();
            let owner = state
                .panes
                .get(&pane)
                .context("unknown pane")?
                .owner
                .clone();
            let session = state.sessions.get_mut(&owner).context("unknown session")?;
            if session.seat != Some(holder) {
                return Ok(());
            }
            session.seat = None;
            let requests = session.requests.clone();
            drop(state);
            self.shared.bump();
            requests
        };
        self.shared.give_back(&requests)
    }

    /// Reads every session's badge facts again, for a browser that has just
    /// connected: an option set by hand since shows now.
    pub fn refresh_facts(&self) {
        let state = self.shared.state.lock().unwrap();
        for session in state.sessions.values() {
            if session.following {
                let _ = session.requests.try_send(Request::RefreshFacts);
            }
        }
    }

    /// Gives back every seat `holder` has, as when its browser goes.
    pub async fn release_all(&self, holder: u64) {
        let held: Vec<_> = {
            let mut state = self.shared.state.lock().unwrap();
            state
                .sessions
                .values_mut()
                .filter(|session| session.seat == Some(holder))
                .map(|session| {
                    session.seat = None;
                    session.requests.clone()
                })
                .collect()
        };
        if held.is_empty() {
            return;
        }
        self.shared.bump();
        for requests in held {
            let _ = self.shared.give_back(&requests);
        }
    }

    /// Gives back every sizing seat, detaches every control client and waits
    /// for them to leave. Works through a shared engine, so browsers still
    /// connected at shutdown don't keep the seats held.
    pub async fn stop(&self) {
        if let Some(stop) = self.stop.lock().unwrap().take() {
            let _ = stop.send(());
        }
        let supervisor = self.supervisor.lock().unwrap().take();
        if let Some(supervisor) = supervisor {
            let _ = supervisor.await;
        }
    }
}

/// Someone looking at the session list ([`Engine::look`]).
pub struct Looking(Arc<Shared>);

impl Drop for Looking {
    fn drop(&mut self) {
        self.0.lookers.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        if let Some(supervisor) = self.supervisor.get_mut().unwrap().take() {
            supervisor.abort();
        }
    }
}

impl Pane {
    fn new(
        session: &str,
        command: &str,
        (rows, cols): (NonZeroU16, NonZeroU16),
        replace_invalid_utf8: bool,
    ) -> Pane {
        Pane {
            owner: session.to_owned(),
            pid: String::new(),
            command: command.to_owned(),
            screen: pane_screen(rows, cols, replace_invalid_utf8),
            synced: false,
            seeding: false,
            capture: None,
            capture_size: None,
            seed: 0,
            wrote_seeding: false,
            pausing: false,
            held: None,
            viewers: None,
            changes: 0,
            utf8: Utf8Gate::new(replace_invalid_utf8),
            waiting: None,
            looked: 0,
            input_at: None,
            resized: None,
            reading: None,
        }
    }

    /// Reads the screen for a waiting prompt if it changed since the last
    /// look. True if whether it waits, or what it asks, changed.
    fn look(&mut self) -> bool {
        if self.changes == self.looked {
            return false;
        }
        self.looked = self.changes;
        let screen = self.screen.screen();
        let (_, cols) = screen.size();
        let rows: Vec<String> = screen.rows(0, cols.get()).collect();
        let now = crate::waiting::waiting(rows.iter().map(String::as_str));
        if now == self.waiting {
            return false;
        }
        self.waiting = now;
        true
    }

    fn screen_update(&self) -> PaneUpdate {
        let screen = self.screen.screen();
        let (rows, cols) = screen.size();
        let mut bytes = Vec::new();
        if screen.alternate_screen() {
            bytes.extend_from_slice(b"\x1b[?1049h");
        }
        bytes.extend_from_slice(screen.state_formatted().as_bytes());
        PaneUpdate::Screen {
            cols: cols.get(),
            rows: rows.get(),
            bytes: Arc::from(bytes),
        }
    }

    /// It is `session`'s, and to be paused to read it in step.
    fn is_pausing(&self, session: &str) -> bool {
        self.owner == session && self.pausing
    }

    /// Sends an update to the viewers, and forgets them once they've all gone.
    fn tell_viewers(&mut self, update: impl FnOnce(&Pane) -> PaneUpdate) {
        let Some(viewers) = &self.viewers else {
            return;
        };
        if viewers.receiver_count() == 0 {
            self.viewers = None;
            return;
        }
        let _ = viewers.send(update(self));
    }
}

impl State {
    /// See [`Engine::ready`]. A session whose follower ended, or whose panes
    /// a listing could not read, gets none before it is listed anew, so it is
    /// not waited for.
    fn ready(&self) -> bool {
        self.listed
            && self.sessions.values().all(|session| {
                session.requests.is_closed()
                    || session.was_read
                    || !session.panes.is_empty()
                        && session.panes.iter().all(|id| self.panes.contains_key(id))
            })
    }
}

impl Shared {
    /// Queues a request for a session's follower. One whose server does not
    /// answer takes none, so once its queue is full this is refused, soon,
    /// rather than hold up whoever asks and all they do elsewhere.
    async fn tell(&self, requests: &mpsc::Sender<Request>, request: Request) -> Result<()> {
        self.room(requests).await?.send(request);
        Ok(())
    }

    /// Room for one request, as [`Shared::tell`] waits for it.
    async fn room<'a>(
        &self,
        requests: &'a mpsc::Sender<Request>,
    ) -> Result<mpsc::Permit<'a, Request>> {
        let mut changed = self.generation.subscribe();
        let silent = async {
            while !self.is_silent.load(Ordering::SeqCst) {
                if changed.changed().await.is_err() {
                    return;
                }
            }
        };
        tokio::select! {
            biased;
            free = requests.reserve() => {
                free.map_err(|_| anyhow!("the connection to the session has ended"))
            }
            () = silent => bail!(Unanswered { was_asked: false }),
            () = tokio::time::sleep(ANSWERS_WITHIN) => bail!(Unanswered { was_asked: false }),
        }
    }

    /// Has a session's follower stop sizing its window. Never lost, or the
    /// window would keep a size nobody looks at, and never waited for: with
    /// the queue full it goes in as soon as there is room, ahead of whatever
    /// asks for room later.
    fn give_back(&self, requests: &mpsc::Sender<Request>) -> Result<()> {
        match requests.try_send(Request::Release) {
            Ok(()) => Ok(()),
            Err(mpsc::error::TrySendError::Closed(_)) => {
                bail!("the connection to the session has ended")
            }
            Err(mpsc::error::TrySendError::Full(release)) => {
                let requests = requests.clone();
                tokio::spawn(async move { requests.send(release).await });
                Ok(())
            }
        }
    }

    /// The clients of `session` were counted, as asked of tmux at `asked`.
    /// Whether to tell of it whatever it found: someone began to look since
    /// the count before.
    fn counted(&self, session: &mut Session, asked: Instant) -> bool {
        let before = session.counted.replace(asked);
        before < *self.looked_at.lock().unwrap()
    }

    fn bump(&self) {
        self.generation.send_modify(|generation| *generation += 1);
    }
}

async fn supervise(shared: Arc<Shared>, mut stopped: oneshot::Receiver<()>) {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut tasks: HashMap<String, JoinHandle<()>> = HashMap::new();
    loop {
        let asked = shared.asks.load(Ordering::SeqCst);
        // Marked before this listing began, so it holds them if they live.
        let marked: Vec<String> = {
            let state = shared.state.lock().unwrap();
            state.launched.keys().cloned().collect()
        };
        let mut is_silent = false;
        let read = tokio::time::timeout(ANSWERS_WITHIN, async {
            let found = list_sessions(shared.unguarded.as_ref()).await?;
            // Three server-wide reads, independent of the number of
            // sessions, keep list-only clients cheap on a large fleet.
            let discovers = shared.lazy && !found.is_empty();
            let discovered = if discovers {
                discover_all(shared.unguarded.as_ref()).await
            } else {
                None
            };
            anyhow::Ok((found, discovers, discovered))
        });
        let read = tokio::select! {
            _ = &mut stopped => break,
            read = read => read,
        };
        let read = read.unwrap_or_else(|_| {
            is_silent = true;
            Err(anyhow!(no_answer(ANSWERS_WITHIN)))
        });
        let (unlisted, discovered) = match read {
            Ok((found, discovers, discovered)) => {
                for id in marked {
                    if !found.iter().any(|(listed, _)| *listed == id) {
                        shared.state.lock().unwrap().launched.remove(&id);
                    }
                }
                // A session that is still followed says itself when it ends.
                let gone: Vec<String> = {
                    let state = shared.state.lock().unwrap();
                    (state.sessions.keys())
                        .filter(|id| shared.lazy || !tasks.contains_key(*id))
                        .filter(|id| !found.iter().any(|(listed, _)| listed == *id))
                        .cloned()
                        .collect()
                };
                for id in gone {
                    if let Some(task) = tasks.remove(&id) {
                        task.abort();
                    }
                    forget_session(&shared, &id);
                }
                for (id, name) in found {
                    if tasks.contains_key(&id) {
                        if let Some(discovered) = &discovered {
                            discover_unfollowed(&shared, &id, &name, discovered);
                        }
                        continue;
                    }
                    let (requests, requests_rx) = mpsc::channel(64);
                    let follow = shared.lazy.then(|| Arc::new(Notify::new()));
                    let mut state = shared.state.lock().unwrap();
                    // One whose follower ended lives on, and is followed anew.
                    let before = state.sessions.remove(&id);
                    state.panes.retain(|_, pane| pane.owner != id);
                    let before = before.filter(|session| session.harness);
                    let launched = (state.launched.remove(&id))
                        .or_else(|| before.map(|session| session.start));
                    state.sessions.insert(
                        id.clone(),
                        Session {
                            replace_invalid_utf8: false,
                            name: name.clone(),
                            panes: Vec::new(),
                            requests,
                            seat: None,
                            facts: None,
                            counted: None,
                            activity: Activity::default(),
                            follow: follow.clone(),
                            following: !shared.lazy,
                            read: None,
                            tried: None,
                            harness: launched.is_some(),
                            start: launched.unwrap_or_default(),
                            was_read: false,
                        },
                    );
                    drop(state);
                    shared.bump();
                    if let Some(discovered) = &discovered {
                        discover_unfollowed(&shared, &id, &name, discovered);
                    }
                    let task = tokio::spawn(follow_when_needed(
                        shared.clone(),
                        id.clone(),
                        requests_rx,
                        tx.clone(),
                        follow,
                    ));
                    tasks.insert(id, task);
                }
                // Without it, a session renamed since keeps its old name here.
                let is_unread = discovers && discovered.is_none();
                let unlisted =
                    is_unread.then(|| "the sessions' panes could not be read".to_owned());
                (unlisted, discovered)
            }
            Err(error) => {
                let why = format!("{error:#}");
                // Once, not at each listing of a server that stays so.
                if shared.state.lock().unwrap().unlisted.as_ref() != Some(&why) {
                    eprintln!("ahjo: listing sessions: {why}");
                }
                (Some(why), None)
            }
        };
        let failed = unlisted.is_some();
        let tells = {
            let mut state = shared.state.lock().unwrap();
            if unlisted.is_none() {
                state.listed_at = Some(SystemTime::now());
            }
            let mut tells = state.unlisted != unlisted;
            state.unlisted = unlisted;
            shared.is_silent.store(is_silent, Ordering::SeqCst);
            tells |= !std::mem::replace(&mut state.listed, true);
            // Followers read the panes of an engine that is not lazy.
            for session in state.sessions.values_mut().filter(|_| shared.lazy) {
                tells |= !std::mem::replace(&mut session.was_read, true);
            }
            tells
        };
        if tells {
            shared.bump();
        }
        // The server has answered, whatever becomes of its screens.
        let mut reading = std::pin::pin!(async {
            if let Some(discovered) = &discovered {
                read_unfollowed(&shared, discovered).await;
            }
        });
        let is_read = tokio::select! {
            _ = &mut stopped => break,
            read = tokio::time::timeout(SCREENS_WITHIN, &mut reading) => read.is_ok(),
        };
        // One that is silent still had not answered who asked meanwhile.
        let answered = match is_silent {
            true => shared.asks.load(Ordering::SeqCst),
            false => asked,
        };
        shared.listings.send_replace(answered);
        if !is_read {
            tokio::select! {
                _ = &mut stopped => break,
                () = &mut reading => {}
                // What was not read yet is due in the listing asked for.
                () = shared.wake.notified() => shared.wake.notify_one(),
            }
        }

        // Wait for something to change. A follower hears of sessions from
        // tmux. With none, for sessions nobody follows, or after a listing
        // that failed, look again after a moment, but only while someone
        // looks at the list. A silent server is asked until it answers,
        // whoever looks: until then commands for it are refused.
        let looked_at = shared.lookers.load(Ordering::SeqCst) > 0;
        let again = is_silent || looked_at && (tasks.is_empty() || shared.lazy || failed);
        let msg = tokio::select! {
            _ = &mut stopped => break,
            msg = rx.recv() => msg,
            () = shared.wake.notified() => None,
            _ = tokio::time::sleep(NO_SERVER_RETRY), if again => None,
        };
        let mut msgs: Vec<SupervisorMsg> = msg.into_iter().collect();
        while let Ok(msg) = rx.try_recv() {
            msgs.push(msg);
        }
        for msg in msgs {
            if let SupervisorMsg::Ended(id) = msg {
                // The session may live on: the next listing that succeeds
                // says, and until then it is told of as it was (ahjo-72ri).
                tasks.remove(&id);
                shared.bump();
            }
        }
    }

    // Stop: ask every client to detach, then wait for them. A session can
    // start being followed (a launch or a viewer wants it) while this waits
    // on another one, so each is asked again before it is waited on.
    let following = |id: &str| {
        let state = shared.state.lock().unwrap();
        let session = state.sessions.get(id)?;
        session.following.then(|| session.requests.clone())
    };
    let mut asked = HashSet::new();
    let leaving = async {
        for id in tasks.keys() {
            if let Some(request) = following(id) {
                let _ = request.send(Request::Stop).await;
                asked.insert(id.clone());
            }
        }
        for (id, task) in &mut tasks {
            match following(id) {
                Some(request) if !asked.contains(id) => {
                    let _ = request.send(Request::Stop).await;
                }
                Some(_) => {}
                None if shared.lazy => task.abort(),
                None => {}
            }
            let _ = task.await;
        }
    };
    if tokio::time::timeout(ANSWERS_WITHIN, leaving).await.is_ok() {
        return;
    }
    // A follower of a server that hangs reads no request while it attaches
    // or writes. Without its task its client goes.
    tasks.retain(|_, task| !task.is_finished());
    let left: Vec<&str> = tasks.keys().map(String::as_str).collect();
    eprintln!(
        "ahjo: stopped without waiting for {}: {}",
        left.join(", "),
        no_answer(ANSWERS_WITHIN)
    );
    for task in tasks.values() {
        task.abort();
    }
    for task in tasks.into_values() {
        let _ = task.await;
    }
}

async fn follow_when_needed(
    shared: Arc<Shared>,
    session: String,
    requests: mpsc::Receiver<Request>,
    supervisor: mpsc::UnboundedSender<SupervisorMsg>,
    needed: Option<Arc<Notify>>,
) {
    if let Some(needed) = needed {
        needed.notified().await;
    }
    follow(shared, session, requests, supervisor).await;
}

fn no_answer(within: Duration) -> String {
    format!("its server did not answer within {} s", within.as_secs())
}

struct ListedPane {
    id: PaneId,
    cols: NonZeroU16,
    rows: NonZeroU16,
    pid: String,
    command: String,
}

struct Discovery {
    /// When the clients were asked for.
    asked: Instant,
    panes: HashMap<String, Vec<ListedPane>>,
    facts: HashMap<String, Facts>,
    /// The last output of each session, as a follower would start from it.
    activity: HashMap<String, SystemTime>,
    /// The last activity tmux counted in each, a redraw's too.
    counted: HashMap<String, SystemTime>,
}

/// Read all unopened sessions with a fixed number of tmux commands.
async fn discover_all(backend: &dyn Backend) -> Option<Discovery> {
    let pane_format = format!(
        "#{{session_id}}\t#{{pane_id}} #{{pane_width}} #{{pane_height}} {ACTIVITY_FORMAT}\t#{{pane_pid}} #{{pane_current_command}}"
    );
    let fact_format = format!("#{{session_id}}\t{FACTS_FORMAT}");
    let pane_args = ["list-panes", "-a", "-F", &pane_format];
    let fact_args = ["list-sessions", "-F", &fact_format];
    let client_args = ["list-clients", "-F", "#{session_id}\t#{client_flags}"];
    let asked = Instant::now();
    let (panes, facts, clients) = tokio::join!(
        backend.command(&pane_args),
        backend.command(&fact_args),
        backend.command(&client_args)
    );
    let (Ok(panes), Ok(facts), Ok(clients)) = (panes, facts, clients) else {
        return None;
    };
    let mut found = Discovery {
        asked,
        panes: HashMap::new(),
        facts: HashMap::new(),
        activity: HashMap::new(),
        counted: HashMap::new(),
    };
    for line in facts.lines() {
        if let Some((id, value)) = line.split_once('\t')
            && let Some(mut fact) = Facts::parse(value)
        {
            fact.foreign_clients = 0;
            found.facts.insert(id.to_owned(), fact);
        }
    }
    for line in clients.lines() {
        if let Some((id, flags)) = line.split_once('\t') {
            let mut flags = flags.split(',');
            let follower = flags.clone().any(|f| f == "control-mode")
                && flags.any(|f| f.starts_with("pause-after"));
            if !follower && let Some(facts) = found.facts.get_mut(id) {
                facts.foreign_clients += 1;
            }
        }
    }
    for line in panes.lines() {
        let Some((session, fields)) = line.split_once('\t') else {
            continue;
        };
        let (fields, command) = fields.split_once('\t').unwrap_or((fields, ""));
        let mut fields = fields.split_whitespace();
        let (Some(id), Some(cols), Some(rows)) = (
            fields.next().and_then(control::parse_pane),
            fields.next().and_then(|v| v.parse().ok()),
            fields.next().and_then(|v| v.parse().ok()),
        ) else {
            continue;
        };
        let pid = first_pid(command);
        let command = pid_program(command);
        let activity = fields.collect::<Vec<_>>();
        let counted = activity.first().and_then(|at| at.parse().ok());
        let Some(activity) = starting_output(&activity.join(" ")) else {
            continue;
        };
        found
            .panes
            .entry(session.to_owned())
            .or_default()
            .push(ListedPane {
                id,
                cols,
                rows,
                pid,
                command,
            });
        for (latest, seconds) in [
            (&mut found.activity, activity),
            (&mut found.counted, counted.unwrap_or(activity)),
        ] {
            let at = SystemTime::UNIX_EPOCH + Duration::from_secs(seconds);
            latest
                .entry(session.to_owned())
                .and_modify(|old| *old = (*old).max(at))
                .or_insert(at);
        }
    }
    Some(found)
}

/// Publish metadata without making the session a tmux client.
fn discover_unfollowed(shared: &Shared, session: &str, name: &str, found: &Discovery) {
    let (Some(listed), Some(facts)) = (found.panes.get(session), found.facts.get(session)) else {
        return;
    };
    let facts = facts.clone();
    let activity = found.activity.get(session).copied();
    let mut state = shared.state.lock().unwrap();
    if state.sessions.get(session).is_none_or(|s| s.following) {
        return;
    }
    let mut changed = false;
    for ListedPane {
        id,
        cols,
        rows,
        pid,
        command,
    } in listed
    {
        let (id, cols, rows) = (*id, *cols, *rows);
        let pane = state.panes.entry(id).or_insert_with(|| {
            changed = true;
            Pane::new(session, command, (rows, cols), false)
        });
        pane.pid.clone_from(pid);
        if pane.command != *command {
            pane.command.clone_from(command);
            changed = true;
        }
        if pane.owner == session && pane.screen.screen().size() != (rows, cols) {
            pane.screen.set_size(rows, cols);
            changed = true;
        }
    }
    let ids: Vec<_> = listed.iter().map(|pane| pane.id).collect();
    let before = state.panes.len();
    state
        .panes
        .retain(|id, pane| pane.owner != session || ids.contains(id));
    changed |= before != state.panes.len();
    let entry = state.sessions.get_mut(session).unwrap();
    if entry.name != name {
        let old = std::mem::replace(&mut entry.name, name.to_owned());
        let _ = shared.renamed.send((old, name.to_owned()));
        changed = true;
    }
    if entry.panes != ids {
        entry.panes = ids;
        changed = true;
    }
    if entry.facts.as_ref() != Some(&facts) {
        entry.facts = Some(facts);
        changed = true;
    }
    changed |= shared.counted(entry, found.asked);
    if activity.is_some() && entry.activity.last_output != activity {
        entry.activity.last_output = activity;
        changed = true;
    }
    let active = activity.is_some_and(|at| {
        at.elapsed()
            .is_ok_and(|elapsed| elapsed < shared.timings.active_for)
    });
    if entry.activity.active != active {
        entry.activity.active = active;
        changed = true;
    }
    drop(state);
    if changed {
        shared.bump();
    }
}

/// Reads the screens of sessions nobody follows for a waiting prompt, so an
/// agent that asks in the background shows as waiting without anyone
/// opening it. A session is read when the listing says it wrote since its
/// last read and has gone quiet, as a prompt does, so a quiet session costs
/// nothing and a busy one a capture every [`BUSY_READ`]. What tmux counted
/// just after a follower left is read too: it may be the redraw for its
/// leaving, which is no news, or a question. `capture-pane` only reads: the
/// session gets no client, size or activity from it. Ends at a screen the
/// server does not show in [`ANSWERS_WITHIN`]. A session not read to its
/// end, then or when this is dropped, is still due.
async fn read_unfollowed(shared: &Shared, found: &Discovery) {
    let now = tokio::time::Instant::now();
    let mut due: Vec<_> = {
        let state = shared.state.lock().unwrap();
        state
            .sessions
            .iter()
            .filter(|(_, session)| !session.following)
            .filter_map(|(id, session)| {
                let wrote = found.counted.get(id).copied();
                // tmux counts whole seconds: only a read made after the
                // second of the last output can have seen all of it.
                let quiet = wrote
                    .and_then(|at| at.elapsed().ok())
                    .is_none_or(|quiet| quiet >= QUIET_READ);
                let due = match session.read {
                    None => true,
                    Some((at, settled, _)) if at == wrote => !settled && quiet,
                    Some((_, _, when)) => quiet || now.duration_since(when) >= BUSY_READ,
                };
                let read = (wrote, quiet, now);
                due.then(|| (session.tried, id.clone(), session.panes.clone(), read))
            })
            .collect()
    };
    // One that never ends holds up the others in one listing only.
    due.sort_by_key(|(tried, ..)| *tried);
    for (_, session, panes, read) in due {
        if let Some(session) = shared.state.lock().unwrap().sessions.get_mut(&session) {
            session.tried = Some(tokio::time::Instant::now());
        }
        let mut changed = false;
        for id in panes {
            let target = format!("%{id}");
            let args = ["capture-pane", "-p", "-t", &target];
            let asked = shared.unguarded.command(&args);
            let text = match tokio::time::timeout(ANSWERS_WITHIN, asked).await {
                Ok(Ok(text)) => text,
                Ok(Err(_)) => continue,
                Err(_) => return,
            };
            let waiting = crate::waiting::waiting(text.lines());
            let mut state = shared.state.lock().unwrap();
            // A follower that came meanwhile reads its own screen.
            if state.sessions.get(&session).is_none_or(|s| s.following) {
                break;
            }
            if let Some(pane) = state.panes.get_mut(&id)
                && pane.owner == session
                && pane.waiting != waiting
            {
                pane.waiting = waiting;
                changed = true;
            }
        }
        if let Some(session) = shared.state.lock().unwrap().sessions.get_mut(&session) {
            session.read = Some(read);
        }
        if changed {
            shared.bump();
        }
    }
}

fn forget_session(shared: &Shared, id: &str) {
    let mut state = shared.state.lock().unwrap();
    state.sessions.remove(id);
    state.panes.retain(|_, pane| pane.owner != id);
    drop(state);
    shared.bump();
}

/// Lists `(session id, name)` on the backend. No server means no sessions.
async fn list_sessions(backend: &dyn Backend) -> Result<Vec<(String, String)>> {
    let result = backend
        .command(&["list-sessions", "-F", "#{session_id} #{session_name}"])
        .await;
    let output = match result {
        Ok(output) => output,
        Err(error) if no_server(&error) => return Ok(Vec::new()),
        Err(error) => return Err(error.context("list-sessions")),
    };
    Ok(output
        .lines()
        .filter_map(|line| line.split_once(' '))
        .map(|(id, name)| (id.to_owned(), name.to_owned()))
        .collect())
}

/// Whether the backend failed because no server is running: tmux exits with
/// its last session, so that is an empty server, not a fault. tmux says "no
/// server running on PATH" when a stale socket file refuses the connection
/// and "error connecting to PATH (No such file or directory)" when there is
/// none, and "[server exited unexpectedly]" when the server accepted the
/// command but exited before answering, as one that `kill-server` just told
/// to go does (#232): it is gone, with its sessions. Any other connection
/// error, such as a socket it may not open, is a fault: a server may be there. The socket path is the user's to name,
/// so only the words around it are read.
fn no_server(error: &anyhow::Error) -> bool {
    let error = error.to_string();
    let error = error.trim();
    error.trim_matches(['[', ']']) == "server exited unexpectedly"
        || error.starts_with("no server running on ")
        || (error.starts_with("error connecting to ")
            && error.ends_with(" (No such file or directory)"))
}

/// Whether the backend found the server but not the session. tmux and the
/// holder both say "can't find session: NAME"; a connection error names the
/// socket path, which may hold those words, so only the start is read.
pub fn no_session(error: &anyhow::Error) -> bool {
    error.to_string().trim().starts_with("can't find session: ")
}

/// What a command we wrote was, so its reply can be handled.
enum Pending {
    Version,
    ListPanes,
    /// The pane's size just before its capture, for that seed of it
    /// ([`Pane::seed`]).
    CaptureSize(PaneId, u64),
    Capture(PaneId, u64),
    Cursor(PaneId, u64),
    History(PaneId),
    /// A command on one line with the next: if it fails, tmux does not run
    /// the ones after it on that line, and answers none of them.
    Chained(Box<Pending>),
    Input,
    Pause(PaneId),
    Continue(PaneId),
    Me,
    Clients,
    /// The session's clients, as asked for then.
    Observers(Instant),
    Seat,
    Delivery(delivery::Step),
    /// The current window's last activity, to start from before any output.
    Activity,
    Facts,
    /// The session's last output, kept in tmux for the next follower.
    Kept,
}

/// What a follower reads when it starts: tmux's last activity in the
/// window, then the last output and the time a follower kept them when it
/// left (`leave_output`).
const ACTIVITY_FORMAT: &str = "#{window_activity} #{@ahjo-output} #{@ahjo-left}";

/// How long after a follower left its own going still counts as its doing:
/// letting go of the window resizes it, and the programs redraw.
const LEFT_REDRAW: u64 = 5;

/// The last output a follower starts from, in Unix seconds. tmux counts a
/// redraw for a new size as activity, and resizes the window as followers
/// come and go, so the output the last follower kept stands unless tmux saw
/// activity after it left and its redraw settled.
fn starting_output(activity: &str) -> Option<u64> {
    let mut fields = activity.split(' ').map(|f| f.parse::<u64>().ok());
    let window = fields.next().flatten();
    let kept = fields.next().flatten();
    let left = fields.next().flatten();
    match (window, kept, left) {
        (Some(window), Some(kept), Some(left)) if window <= left + LEFT_REDRAW => Some(kept),
        (window, ..) => window,
    }
}

/// The last output in any of a session's windows, from a line of
/// [`ACTIVITY_FORMAT`] for each: the window the user has open need not
/// be the one that wrote.
fn session_output<'a>(windows: impl IntoIterator<Item = &'a str>) -> Option<u64> {
    windows
        .into_iter()
        .filter_map(|line| starting_output(line.trim()))
        .max()
}

/// The commands that keep the session's last output in tmux as this
/// follower leaves, for the next one to start from (`starting_output`).
/// Only a follower that sized the window or skipped a redraw (for a new
/// size, or the modes a program sets as the follower attaches) keeps them,
/// so a session it only watched is left as it was.
fn leave_output(session: &str, wrote: SystemTime) -> Option<[String; 2]> {
    let secs = |t: SystemTime| {
        t.duration_since(SystemTime::UNIX_EPOCH)
            .ok()
            .map(|d| d.as_secs())
    };
    Some([
        format!("set-option -t '{session}' @ahjo-output {}", secs(wrote)?),
        format!(
            "set-option -t '{session}' @ahjo-left {}",
            secs(SystemTime::now())?
        ),
    ])
}

const LIST_PANES_FORMAT: &str =
    "#{pane_id} #{pane_width} #{pane_height}\t#{pane_pid} #{pane_current_command}";

/// The pid in `<pane_pid> <pane_current_command>`.
fn first_pid(value: &str) -> String {
    value.split(' ').next().unwrap_or_default().to_owned()
}

/// A pane's program from `<pane_pid> <pane_current_command>`.
pub fn pid_program(value: &str) -> String {
    let (pid, command) = value.split_once(' ').unwrap_or(("", value));
    program(pid, command)
}

/// What a pane runs, as tmux names it, except that a Python program run
/// through its script (Freehand) goes by the script's name: tmux names
/// the interpreter, the kernel the script. `pane_pid` is the pane's first
/// process; the foreground group of its terminal is the program.
pub fn program(pane_pid: &str, command: &str) -> String {
    #[cfg(target_os = "linux")]
    if command.starts_with("python")
        && let Some(name) = foreground_name(pane_pid)
        && !name.starts_with("python")
    {
        return name;
    }
    let _ = pane_pid;
    command.to_owned()
}

#[cfg(target_os = "linux")]
fn foreground_name(pane_pid: &str) -> Option<String> {
    let (_, front) = groups(pane_pid)?;
    let comm = std::fs::read_to_string(format!("/proc/{front}/comm")).ok()?;
    Some(comm.trim().to_owned()).filter(|name| !name.is_empty())
}

/// A process's own group, and the foreground group of its terminal.
#[cfg(target_os = "linux")]
fn groups(pid: &str) -> Option<(u32, u32)> {
    let pid: u32 = pid.parse().ok()?;
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // After `(comm)`: state, ppid, pgrp, session, tty_nr, tpgid.
    let mut fields = stat.rsplit_once(')')?.1.split_whitespace().skip(2);
    let own = fields.next()?.parse().ok()?;
    Some((own, fields.nth(2)?.parse().ok()?))
}

/// Whether the process waits for one it started to end. A shell without job
/// control (`set +m`) shares its group with what it runs, so only this tells
/// that it is not the one reading. False where that is not certain, as for a
/// shell that waits in another way: text is then withheld, not run.
#[cfg(target_os = "linux")]
fn waits_for_child(pid: &str) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/wchan")).is_ok_and(|at| is_child_wait(&at))
}

/// A name with an ending of the compiler's (`do_wait.part.0`) is the same;
/// `futex_do_wait`, where a shell of several threads rests, is not.
#[cfg(target_os = "linux")]
fn is_child_wait(wchan: &str) -> bool {
    wchan.split('.').next() == Some("do_wait")
}

/// Whether what has the terminal of the pane whose first process is `pid` is
/// a shell at rest: that process itself, or a shell started inside it. False
/// where it cannot be read, for a shell that runs a harness, and for a
/// harness that took a shell's place (`exec`).
fn shell_reads(pid: &str) -> bool {
    #[cfg(target_os = "linux")]
    {
        const SHELLS: [&str; 9] = [
            "sh", "bash", "csh", "dash", "fish", "ksh", "nu", "tcsh", "zsh",
        ];
        let Some((_, front)) = groups(pid) else {
            return false;
        };
        let front = front.to_string();
        let name = std::fs::read_to_string(format!("/proc/{front}/comm"));
        name.is_ok_and(|name| SHELLS.contains(&name.trim())) && !waits_for_child(&front)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        false
    }
}

/// As [`shell_reads`], and certain of it: a question above its prompt was left
/// there by a program that has ended. Another user's shell does not tell
/// whether it waits for a child, and does not count.
fn shell_rests(pid: &str) -> bool {
    #[cfg(target_os = "linux")]
    {
        let known = |(_, front)| {
            std::fs::read_to_string(format!("/proc/{front}/wchan"))
                .is_ok_and(|at| !matches!(at.trim(), "" | "0"))
        };
        shell_reads(pid) && groups(pid).is_some_and(known)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        false
    }
}

/// What reads a pane's terminal while the command line of a launch goes in:
/// the shell the harness is started from. It may be one [`shell_reads`] does
/// not know by name, or run inside the pane's first shell (a `fish` in
/// `.bashrc`).
#[derive(PartialEq)]
struct LineReader {
    /// The pane's first process.
    pane: String,
    /// The foreground group of its terminal, and its leader's command line,
    /// which `exec` changes.
    front: u32,
    line: Vec<u8>,
}

/// How the harness of a launched session was started, kept while the session
/// lives.
#[derive(Default)]
struct HarnessStart {
    /// What read each launched pane's terminal as the harness's command line
    /// went in: the shell that reads again once the harness has gone.
    readers: HashMap<PaneId, LineReader>,
    /// Its launch failed ([`Engine::harness_did_not_start`]). Decides for a
    /// pane with no reader.
    failed: bool,
}

type Start = Arc<Mutex<HarnessStart>>;

impl LineReader {
    /// What has the terminal now of the pane whose first process is `pane`.
    /// None where it cannot be read.
    fn now(pane: &str) -> Option<LineReader> {
        #[cfg(target_os = "linux")]
        {
            let (_, front) = groups(pane)?;
            Some(LineReader {
                pane: pane.to_owned(),
                front,
                line: std::fs::read(format!("/proc/{front}/cmdline")).ok()?,
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = pane;
            None
        }
    }

    /// Whether it has the terminal of the pane with that first process now.
    fn reads(&self, pane: &str) -> bool {
        #[cfg(target_os = "linux")]
        if waits_for_child(&self.front.to_string()) {
            return false;
        }
        LineReader::now(pane).as_ref() == Some(self)
    }
}

/// Whether `after` shows text none of the screens `before` did. A redraw for a new size
/// shows the same text laid out again: lines wrapped at other places, rules
/// drawn longer or shorter, rulers moved, text cut with `…`. So each word
/// of `after`, split at its `…`, is looked for in all of `before` with its
/// spacing gone and repeated characters counted once. Widened, a redraw
/// shows more of a line it cut before, so a line that goes on from where
/// one of `before` ended or was cut adds nothing.
fn adds_text<'a>(before: impl IntoIterator<Item = &'a str>, after: &str) -> bool {
    fn squeeze(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        for c in text.chars().filter(|c| !c.is_whitespace()) {
            if !out.ends_with(c) {
                out.push(c);
            }
        }
        out
    }
    /// A line's text up to where it was cut.
    fn head(line: &str) -> String {
        squeeze(line.split('…').next().unwrap_or_default())
    }
    /// Shorter heads are a prompt or a bullet, which real output goes on from.
    const HEAD_MIN: usize = 6;
    let before: Vec<&str> = before.into_iter().collect();
    let had: Vec<String> = before.iter().map(|t| squeeze(t)).collect();
    let heads: Vec<String> = before
        .iter()
        .flat_map(|t| t.lines())
        .map(head)
        .filter(|h| h.chars().count() >= HEAD_MIN)
        .collect();
    after
        .lines()
        .filter(|line| {
            let h = head(line);
            !heads.iter().any(|cut| h.starts_with(cut.as_str()))
        })
        .flat_map(str::split_whitespace)
        .flat_map(|word| word.split('…'))
        .any(|part| {
            let part = squeeze(part);
            !part.is_empty() && !had.iter().any(|text| text.contains(&part))
        })
}

/// Whether output starts painting the screen over from the top: it clears
/// the screen, or homes the cursor and erases. A program that repaints for
/// a new size all it has shown, as Claude Code does, brings back text from
/// above a shorter screen, which no screen held before.
fn repaints(data: &[u8]) -> bool {
    const FROM_TOP: [&[u8]; 6] = [
        b"\x1b[2J",
        b"\x1b[H\x1b[2K",
        b"\x1b[H\x1b[J",
        b"\x1b[H\x1b[0J",
        b"\x1b[1;1H\x1b[2K",
        b"\x1b[1;1H\x1b[J",
    ];
    FROM_TOP
        .iter()
        .any(|seq| data.windows(seq.len()).any(|w| w == *seq))
}

/// Whether output puts any character on screen, rather than only setting
/// modes, moving the cursor or ringing the bell. A sequence split across
/// two outputs may read as text, which errs on the side of news.
fn writes_text(data: &[u8]) -> bool {
    let mut i = 0;
    while i < data.len() {
        match data[i] {
            0x1b => {
                i += 1;
                match data.get(i) {
                    // CSI: parameters up to a final byte.
                    Some(b'[') => {
                        i += 1;
                        while data.get(i).is_some_and(|b| !(0x40..=0x7e).contains(b)) {
                            i += 1;
                        }
                    }
                    // OSC, DCS and the like: a string up to BEL or ST.
                    Some(b']' | b'P' | b'_' | b'^' | b'X') => {
                        i += 1;
                        while i < data.len() && data[i] != 0x07 && !data[i..].starts_with(b"\x1b\\")
                        {
                            i += 1;
                        }
                        if data[i..].starts_with(b"\x1b\\") {
                            i += 1;
                        }
                    }
                    // A character set: one more byte names it.
                    Some(b'(' | b')' | b'*' | b'+') => i += 1,
                    _ => {}
                }
            }
            b if b < 0x20 || b == 0x7f => {}
            _ => return true,
        }
        i += 1;
    }
    false
}

/// Follows one session until its client exits or the engine stops.
async fn follow(
    shared: Arc<Shared>,
    session: String,
    mut requests: mpsc::Receiver<Request>,
    supervisor: mpsc::UnboundedSender<SupervisorMsg>,
) {
    if let Err(error) = follow_inner(&shared, &session, &mut requests, &supervisor).await {
        eprintln!("ahjo: following {session}: {error:#}");
    }
    // Closed before the end is told, for whoever looks then.
    drop(requests);
    let _ = supervisor.send(SupervisorMsg::Ended(session));
}

async fn follow_inner(
    shared: &Shared,
    session: &str,
    requests: &mut mpsc::Receiver<Request>,
    supervisor: &mpsc::UnboundedSender<SupervisorMsg>,
) -> Result<()> {
    // Attaching updates tmux's session_activity. Capture the pane's output
    // time before it happens rather than seeding from the attach itself.
    if let Ok(before) = shared
        .backend
        .command(&["list-windows", "-t", session, "-F", ACTIVITY_FORMAT])
        .await
        && let Some(seconds) = session_output(before.lines())
        && let Some(entry) = shared.state.lock().unwrap().sessions.get_mut(session)
        && entry
            .activity
            .last_output
            .is_none_or(|last| last < SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
    {
        entry.activity.last_output = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds));
    }
    let mut client = shared.backend.attach(session).await?;
    let attached = tokio::time::Instant::now();
    // Kept across loop turns: `read_until` keeps a partly read line here when
    // another branch of the select wins.
    let mut line = Vec::new();
    let mut parser = std::mem::take(&mut client.parser);
    let mut pending = VecDeque::new();

    let mut seat = Seat::default();
    let start = {
        let state = shared.state.lock().unwrap();
        let session = state.sessions.get(session);
        session.map(|session| session.start.clone())
    };
    let mut deliveries =
        Deliveries::new(shared.backend.has_pane_modes(), start.unwrap_or_default());
    // When Enter is due for the delivery whose paste is settling.
    let settle = tokio::time::sleep(Duration::ZERO);
    tokio::pin!(settle);
    // When to look whether the pane a delivery waits on is ready, as the
    // timer is set; `None` while no delivery waits.
    let ready = tokio::time::sleep(Duration::ZERO);
    tokio::pin!(ready);
    let mut ready_at = None;
    // When one of our panes last wrote, and the moment to look again whether
    // the session has gone quiet. Shared state changes only when it does.
    let mut active = false;
    let mut last_output = tokio::time::Instant::now();
    // The pane, ours or not, whose output came last.
    let mut wrote_last = None;
    // tmux reports a layout change before the programs in the window
    // redraw for their new size (a shell its prompt, vim its screen).
    let mut layout_changed: Option<tokio::time::Instant> = None;
    // Our panes' text as it stood before the last few layout changes,
    // which their redraw is told apart from new output by: a program that
    // cut its text short for a narrow window shows it whole again when it
    // widens.
    let mut shown_before: HashMap<PaneId, VecDeque<String>> = HashMap::new();
    // Our panes that began repainting from the top since the layout changed.
    let mut repainting: HashSet<PaneId> = HashSet::new();
    // A redraw we did not count as output: for a new size, or the modes a
    // program sets as we attach. tmux counted it, so the next follower
    // needs told (`leave_output`).
    let mut skipped_redraw = false;
    // Text taken for a redraw arrived: read the facts at the next look.
    let mut facts_after_look = false;
    let active_for = shared.timings.active_for;
    let quiet = tokio::time::sleep(active_for);
    tokio::pin!(quiet);
    // A look at our panes' screens for a waiting prompt is due.
    let mut looking = false;
    let look = tokio::time::sleep(LOOK_AFTER);
    tokio::pin!(look);

    let mut out = String::new();
    send(
        &mut out,
        &mut pending,
        "display-message -p '#{version}'".to_owned(),
        Pending::Version,
    );
    send(
        &mut out,
        &mut pending,
        "display-message -p '#{client_name}'".to_owned(),
        Pending::Me,
    );
    send(
        &mut out,
        &mut pending,
        list_panes(session),
        Pending::ListPanes,
    );
    request_facts(session, &mut out, &mut pending);
    send(
        &mut out,
        &mut pending,
        format!("list-windows -t '{session}' -F '{ACTIVITY_FORMAT}'"),
        Pending::Activity,
    );

    let ended: Result<()> = async { loop {
        if !out.is_empty() {
            client.writer.write_all(out.as_bytes()).await?;
            client.writer.flush().await?;
            out.clear();
        }
        let look_at = deliveries.readying().map(|(_, at)| at);
        if look_at != ready_at {
            if let Some(at) = look_at {
                ready.as_mut().reset(at);
            }
            ready_at = look_at;
        }
        tokio::select! {
            read = client.reader.read_until(b'\n', &mut line) => {
                if read? == 0 {
                    break;
                }
                let event = parser.line(line.strip_suffix(b"\n").unwrap_or(&line));
                line.clear();
                let Some(event) = event else { continue };
                match event {
                    Event::Reply { from_us: false, .. } => {}
                    Event::Reply { from_us: true, ok, lines } => {
                        let mut what = pending.pop_front().context("reply to nothing")?;
                        if let Pending::Chained(first) = what {
                            what = *first;
                            while !ok && matches!(pending.pop_front(), Some(Pending::Chained(_))) {}
                        }
                        if !ok {
                            eprintln!("ahjo: {session}: tmux error: {}", lines.join(" "));
                        }
                        match what {
                            Pending::Version => {
                                if let Some(entry) = shared.state.lock().unwrap().sessions.get_mut(session) {
                                    entry.replace_invalid_utf8 = ok && lines.first().is_some_and(|v| crate::utf8::tmux_replaces_invalid(v));
                                }
                            }
                            Pending::Me => {
                                // Attached now, so we'll hear of sessions from
                                // here on. One made since the supervisor last
                                // listed would otherwise go unseen.
                                let _ = supervisor.send(SupervisorMsg::Rediscover);
                            }
                            Pending::Clients => seat.listed(session, ok, &lines, &mut out, &mut pending),
                            Pending::Delivery(step) => {
                                if let Some(pane) = deliveries.replied(session, step, ok, &lines, &mut out, &mut pending) {
                                    input_at(shared, pane);
                                }
                                if let Some(due) = deliveries.due() {
                                    settle.as_mut().reset(due);
                                }
                            }
                            Pending::History(pane) => {
                                let lines = ok.then_some(lines);
                                history_read(shared, session, pane, wrote_last, lines, &mut out, &mut pending);
                            }
                            // tmux says `%pause` within this reply up to 3.7
                            // and after it from 3.8. Where it was heard
                            // already, or tmux had paused the pane by itself
                            // just before, it is answered already.
                            Pending::Pause(id) => {
                                let mut state = shared.state.lock().unwrap();
                                if let Some(pane) = state.panes.get_mut(&id).filter(|p| p.is_pausing(session)) {
                                    continue_and_read(pane, id, &mut out, &mut pending);
                                }
                            }
                            what => {
                                on_reply(shared, session, what, ok, lines, &mut out, &mut pending);
                                deliveries.heard_reply(tokio::time::Instant::now());
                            }
                        }
                    }
                    Event::Notification(Notification::Output { pane, data }) => {
                        deliveries.heard_output(pane, tokio::time::Instant::now());
                        wrote_last = Some(pane);
                        let mut state = shared.state.lock().unwrap();
                        let id = pane;
                        let Some(pane) = state.panes.get_mut(&pane) else { continue };
                        if pane.owner != session {
                            continue;
                        }
                        if let Some(Reading::Running { wrote, .. }) = &mut pane.reading {
                            *wrote = true;
                        }
                        // What a program writes just after its window
                        // changed size is its redraw, not news, unless it
                        // puts text on screen that was not there before.
                        let mut redraw = layout_changed.is_some_and(|at| at.elapsed() < REDRAW_FOR);
                        // Setting modes, as Claude Code does when a client
                        // attaches, shows nothing.
                        let shows = writes_text(&data);
                        // A resized pane slow to start its redraw: its first
                        // text opens a window of its own, where only what
                        // shows nothing new is a redraw (checked below).
                        let late = !redraw
                            && shows
                            && layout_changed.is_some()
                            && pane.synced
                            && pane.resized.as_mut().is_some_and(|(at, began)| {
                                at.elapsed() < REDRAW_WAIT
                                    && began.get_or_insert_with(tokio::time::Instant::now).elapsed() < REDRAW_FOR
                            });
                        if redraw && repaints(&data) {
                            repainting.insert(id);
                        }
                        redraw |= late;
                        if late {
                            // A pane still being seeded as the size changed
                            // has no text from before it: what it shows now,
                            // before the redraw, serves.
                            shown_before
                                .entry(id)
                                .or_insert_with(|| VecDeque::from([pane.screen.screen().contents()]));
                        }
                        if let Some(held) = &mut pane.held {
                            held.push(data);
                        } else if pane.synced {
                            let data = pane.utf8.pass(data);
                            pane.screen.process(&data);
                            if redraw
                                && (late || !repainting.contains(&id))
                                && let Some(before) = shown_before.get(&id)
                            {
                                let after = pane.screen.screen().contents();
                                redraw = !adds_text(before.iter().map(String::as_str), &after);
                            }
                            pane.changes += 1;
                            pane.tell_viewers(|_| PaneUpdate::Output(data.into()));
                        } else {
                            pane.wrote_seeding |= pane.capture.is_some() || !shared.backend.replies_in_step();
                        }
                        if !looking {
                            looking = true;
                            look.as_mut().reset(tokio::time::Instant::now() + LOOK_AFTER);
                        }
                        if redraw || !shows {
                            // Modes set later are the program's own doing,
                            // which tmux counts whether we follow or not.
                            skipped_redraw |= redraw || attached.elapsed() < REDRAW_FOR;
                            // Not news, so no quiet comes to read the facts
                            // after it; but something typed in another
                            // client (a `cd`) may have changed them as the
                            // window resized. The look after it reads them.
                            facts_after_look |= redraw && shows;
                            continue;
                        }
                        last_output = tokio::time::Instant::now();
                        if !active {
                            active = true;
                            quiet.as_mut().reset(last_output + active_for);
                            if let Some(entry) = state.sessions.get_mut(session) {
                                entry.activity = Activity { active: true, last_output: Some(SystemTime::now()) };
                            }
                            drop(state);
                            shared.bump();
                        }
                    }
                    Event::Notification(Notification::ClientsChanged) => {
                        request_facts(session, &mut out, &mut pending);
                    }
                    Event::Notification(Notification::Pause { pane: id }) => {
                        // We fell behind and tmux dropped the pane's output
                        // for us. Continue it at once, even a pane another
                        // session feeds, which may become ours later. Ours
                        // starts over from a capture, like first sync.
                        // A backend that answers in step may have paused it
                        // again since it continued it.
                        if !shared.backend.replies_in_step() && is_continuing(&pending, id) {
                            continue;
                        }
                        let mut state = shared.state.lock().unwrap();
                        if let Some(pane) = state.panes.get_mut(&id).filter(|p| p.is_pausing(session)) {
                            continue_and_read(pane, id, &mut out, &mut pending);
                            continue;
                        }
                        send(&mut out, &mut pending, format!("refresh-client -A '%{id}:continue'"), Pending::Continue(id));
                        if let Some(pane) = state.panes.get_mut(&id)
                            && pane.owner == session {
                                reseed(pane, id, &mut out, &mut pending);
                                drop(state);
                                shared.bump();
                            }
                    }
                    Event::Notification(Notification::WindowsChanged) => {
                        // Changes in a burst are one: the text before the
                        // first is what the redraw shows again.
                        if layout_changed.is_none_or(|at| at.elapsed() >= REDRAW_FOR) {
                            let state = shared.state.lock().unwrap();
                            shown_before.retain(|id, _| state.panes.get(id).is_some_and(|p| p.owner == session));
                            for (id, p) in state.panes.iter().filter(|(_, p)| p.owner == session && p.synced) {
                                let texts = shown_before.entry(*id).or_default();
                                texts.push_back(p.screen.screen().contents());
                                if texts.len() > REDRAW_LAYOUTS {
                                    texts.pop_front();
                                }
                            }
                            repainting.clear();
                        }
                        layout_changed = Some(tokio::time::Instant::now());
                        send(&mut out, &mut pending, list_panes(session), Pending::ListPanes);
                        request_facts(session, &mut out, &mut pending);
                    }
                    Event::Notification(Notification::SessionsChanged) => {
                        let _ = supervisor.send(SupervisorMsg::Rediscover);
                    }
                    Event::Notification(Notification::SessionRenamed { session: renamed, name }) => {
                        // Any session's rename, not only this client's.
                        // Every control client hears it; the first tells.
                        if let Some(entry) = shared.state.lock().unwrap().sessions.get_mut(&renamed)
                            && entry.name != name
                        {
                            let old = std::mem::replace(&mut entry.name, name.clone());
                            let _ = shared.renamed.send((old, name));
                        }
                        shared.bump();
                    }
                    Event::Notification(Notification::Exit { .. }) => break,
                    Event::Notification(Notification::Other { .. }) => {}
                }
            }
            () = &mut quiet, if active => {
                let due = last_output + active_for;
                if due > tokio::time::Instant::now() {
                    quiet.as_mut().reset(due);
                } else {
                    active = false;
                    let wrote = SystemTime::now() - last_output.elapsed();
                    if let Some(entry) = shared.state.lock().unwrap().sessions.get_mut(session) {
                        entry.activity = Activity { active: false, last_output: Some(wrote) };
                    }
                    shared.bump();
                    // A program that started or ended wrote first.
                    send(&mut out, &mut pending, list_panes(session), Pending::ListPanes);
                    request_facts(session, &mut out, &mut pending);
                }
            }
            () = &mut look, if looking => {
                looking = false;
                send(&mut out, &mut pending, list_panes(session), Pending::ListPanes);
                if std::mem::take(&mut facts_after_look) {
                    request_facts(session, &mut out, &mut pending);
                }
                let mut state = shared.state.lock().unwrap();
                let mut changed = false;
                for pane in state.panes.values_mut().filter(|pane| pane.owner == session) {
                    changed |= pane.look();
                }
                drop(state);
                if changed {
                    shared.bump();
                }
            }
            () = &mut settle, if deliveries.due().is_some() => {
                let withheld = deliveries
                    .submitting()
                    .and_then(|pane| withheld(shared, pane, deliveries.shell_reads()));
                deliveries.settled(session, withheld, &mut out, &mut pending);
            }
            () = &mut ready, if ready_at.is_some() => {
                // Set again at the top of the loop, from the next look.
                ready_at = None;
                if let Some((pane, _)) = deliveries.readying() {
                    let mut readiness = readiness(shared, pane);
                    // An old shell reads with bracketed paste off.
                    if matches!(readiness, Readiness::Ready | Readiness::NotYet | Readiness::Unread)
                        && deliveries.shell_reads()
                    {
                        readiness = Readiness::Shell;
                    }
                    if matches!(readiness, Readiness::Ready | Readiness::NotYet)
                        && deliveries.spares().is_some_and(|harness| drafted(shared, pane, harness))
                    {
                        readiness = Readiness::Drafted;
                    }
                    deliveries.looked(session, readiness, tokio::time::Instant::now(), &mut out, &mut pending);
                }
            }
            request = requests.recv() => match request {
                Some(Request::Input(input)) => {
                    // What answers typing is news, however soon it comes.
                    layout_changed = None;
                    input_at(shared, input.pane);
                    let now = tokio::time::Instant::now();
                    deliveries.input(session, input, now, &mut out, &mut pending);
                }
                Some(Request::Claim { cols, rows }) => {
                    seat.claim(session, cols, rows, &mut out, &mut pending);
                }
                Some(Request::Release) => {
                    // Whoever has taken the seat since sizes the window.
                    let state = shared.state.lock().unwrap();
                    let is_free = (state.sessions.get(session)).is_none_or(|s| s.seat.is_none());
                    drop(state);
                    if is_free {
                        seat.release(session, &mut out, &mut pending);
                    }
                }
                Some(Request::RefreshFacts) => request_facts(session, &mut out, &mut pending),
                Some(Request::History(id)) => {
                    let mut state = shared.state.lock().unwrap();
                    if let Some(pane) = state.panes.get_mut(&id)
                        && pane.reading.is_none()
                    {
                        if pane.pausing {
                            pane.reading = Some(Reading::Wanted);
                        } else {
                            read_history(pane, id, 1, &mut out, &mut pending);
                        }
                    }
                }
                Some(Request::Send(delivery)) => {
                    layout_changed = None;
                    deliveries.push(session, delivery, &mut out, &mut pending);
                }
                Some(Request::Stop) | None => {
                    // Letting go of the seat resizes the window too.
                    let told = skipped_redraw || seat.held;
                    let wrote = if !told {
                        None
                    } else if active {
                        Some(SystemTime::now() - last_output.elapsed())
                    } else {
                        shared.state.lock().unwrap().sessions.get(session).and_then(|s| s.activity.last_output)
                    };
                    for keep in wrote.and_then(|wrote| leave_output(session, wrote)).into_iter().flatten() {
                        send(&mut out, &mut pending, keep, Pending::Kept);
                    }
                    client.writer.write_all(out.as_bytes()).await?;
                    client.writer.flush().await?;
                    break;
                }
            },
        }
    } Ok(()) }.await;
    // However the follower ended, its client leaves: tmux gives a window
    // it sized to the client used most recently, as for any client that
    // detaches.
    ended?;
    client.close().await
}

/// One session's sizing seat, as our client sees it.
///
/// The window follows tmux's `window-size latest`: whichever client was
/// used last sizes it. Holding the seat makes our client one of the sizing
/// clients and the one used last, so the window takes the app's grid; when
/// the user types in another client, tmux hands the window to that
/// client, and a later claim (the app shown, resized or typed into) takes it
/// back. Nobody else's flags are touched.
#[derive(Default)]
struct Seat {
    /// Our client is sizing the window.
    held: bool,
}

impl Seat {
    fn claim(
        &mut self,
        session: &str,
        cols: u16,
        rows: u16,
        out: &mut String,
        pending: &mut VecDeque<Pending>,
    ) {
        if !self.held {
            self.held = true;
            send(
                out,
                pending,
                "refresh-client -f '!ignore-size'".to_owned(),
                Pending::Seat,
            );
        }
        send(
            out,
            pending,
            format!("refresh-client -C {cols},{rows}"),
            Pending::Seat,
        );
        // Selecting the window already current changes nothing but which
        // client tmux counts as used last: ours.
        send(
            out,
            pending,
            format!("select-window -t '{session}:'"),
            Pending::Seat,
        );
    }

    /// Stops sizing. With one other client left tmux sizes the window by it
    /// at once; with several, none of them was used last, so the one used
    /// most recently is made so (`listed`), as tmux does when the client
    /// used last detaches.
    fn release(&mut self, session: &str, out: &mut String, pending: &mut VecDeque<Pending>) {
        if !self.held {
            return;
        }
        self.held = false;
        send(
            out,
            pending,
            "refresh-client -f ignore-size".to_owned(),
            Pending::Seat,
        );
        send(
            out,
            pending,
            format!(
                "list-clients -t '{session}' -F '#{{client_activity}} #{{client_name}} #{{client_flags}}'"
            ),
            Pending::Clients,
        );
    }

    /// The session's clients have been listed after a release: hand the
    /// window to the one used most recently, unless we sized it again.
    fn listed(
        &mut self,
        session: &str,
        ok: bool,
        lines: &[String],
        out: &mut String,
        pending: &mut VecDeque<Pending>,
    ) {
        if self.held || !ok {
            return;
        }
        if let Some(name) = used_last(lines) {
            // Switching a client to the session it shows changes nothing
            // but which client was used last; `-E` leaves the session's
            // environment alone.
            send(
                out,
                pending,
                format!("switch-client -E -c '{name}' -t '{session}'"),
                Pending::Seat,
            );
        }
    }
}

/// Of the clients listed as `activity name flags`, the sizing one used most
/// recently, when there are several: with one, tmux needs no help.
/// Followers (control clients with `pause-after`, as Ahjo nodes attach)
/// are not where a person types.
fn used_last(lines: &[String]) -> Option<&str> {
    let sizing: Vec<(u64, &str)> = lines
        .iter()
        .filter_map(|line| {
            let mut fields = line.splitn(3, ' ');
            let activity = fields.next()?.parse().ok()?;
            let name = fields.next()?;
            let flags = fields.next().unwrap_or("");
            let flags = || flags.split(',');
            let follower = flags().any(|f| f == "control-mode")
                && flags().any(|f| f.starts_with("pause-after"));
            (!follower && !flags().any(|f| f == "ignore-size")).then_some((activity, name))
        })
        .collect();
    if sizing.len() < 2 {
        return None;
    }
    sizing
        .into_iter()
        .max_by_key(|(activity, _)| *activity)
        .map(|(_, name)| name)
}

/// Whether `pane` is ready for a paste a delivery holds for it (#242).
fn readiness(shared: &Shared, pane: PaneId) -> Readiness {
    let mut state = shared.state.lock().unwrap();
    let Some(pane) = state.panes.get_mut(&pane) else {
        return Readiness::Gone;
    };
    if !pane.synced {
        return Readiness::Unread;
    }
    // Read the screen now rather than at the next look after output.
    let changed = pane.look();
    let asks = (pane.waiting.clone()).filter(|_| !shell_rests(&pane.pid));
    let readiness = if let Some(question) = asks {
        Readiness::Asking(question)
    } else if pane.screen.screen().bracketed_paste() {
        Readiness::Ready
    } else {
        Readiness::NotYet
    };
    drop(state);
    if changed {
        shared.bump();
    }
    readiness
}

/// Whether the composer of `pane`'s `harness` holds a draft now.
fn drafted(shared: &Shared, pane: PaneId, harness: Harness) -> bool {
    let state = shared.state.lock().unwrap();
    (state.panes.get(&pane)).is_some_and(|pane| {
        crate::waiting::harness::drafted(harness, &crate::Screen::from_vt(pane.screen.screen()))
    })
}

/// What the pane shows now that a delivery's Enter must not meet.
fn withheld(shared: &Shared, pane: PaneId, shell_reads: bool) -> Option<Withheld> {
    if shell_reads {
        return Some(Withheld::HarnessGone);
    }
    let Readiness::Asking(question) = readiness(shared, pane) else {
        return None;
    };
    let state = shared.state.lock().unwrap();
    let pane = state.panes.get(&pane)?;
    let screen = pane.screen.screen();
    let (_, cols) = screen.size();
    let rows: Vec<String> = screen.rows(0, cols.get()).collect();
    let marked = crate::waiting::marked(rows.iter().map(String::as_str));
    Some(Withheld::Asks {
        question,
        marked: marked.map(str::to_owned),
    })
}

fn facts_command() -> String {
    format!("display-message -p '{FACTS_FORMAT}'")
}

/// A second Ahjo node follows in control mode without owning the sizing
/// seat. Count actual attached viewers separately from those followers.
fn request_facts(session: &str, out: &mut String, pending: &mut VecDeque<Pending>) {
    send(out, pending, facts_command(), Pending::Facts);
    send(
        out,
        pending,
        format!("list-clients -t '{session}' -F '#{{client_flags}}'"),
        Pending::Observers(Instant::now()),
    );
}

fn list_panes(session: &str) -> String {
    format!("list-panes -s -t '{session}' -F '{LIST_PANES_FORMAT}'")
}

/// Marks that Ahjo typed or sent into `pane` now.
fn input_at(shared: &Shared, pane: PaneId) {
    if let Some(pane) = shared.state.lock().unwrap().panes.get_mut(&pane) {
        pane.input_at = Some(std::time::Instant::now());
    }
}

/// Starts a pane over from tmux's copy: asks for its screen and cursor, and
/// drops output before their replies, which already hold it. That is certain
/// only of a pane that writes nothing meanwhile: tmux also puts output from
/// after the capture in front of its reply, while another pane's output
/// holds that reply up (`control_write_pending` in tmux's `control.c`), and
/// the seed would lose it. So where the pane wrote before the cursor reply,
/// it is paused and read as it is continued ([`continue_and_read`]).
/// The capture joins the rows tmux wrapped (`-J`), so the seeded screen wraps
/// them again and they stay one line to a viewer (#186).
///
/// The screen takes the size the pane had around the capture, read just
/// before it and again with the cursor, not the size last listed: a claim
/// can resize the window after the listing, and tmux tells of the new
/// layout only later (ahjo-a0l9). A size that changed between the two
/// reads retries the capture.
///
/// Where replies come in step ([`Backend::replies_in_step`]), only output
/// between the capture and the cursor makes a seed uncertain, and it is
/// asked for again.
fn reseed(pane: &mut Pane, id: PaneId, out: &mut String, pending: &mut VecDeque<Pending>) {
    start_over(pane);
    if pane.pausing {
        // Its screen is read as it is continued.
        return;
    }
    for (command, what) in seed_commands(id, pane.seed) {
        send(out, pending, command, what);
    }
    if matches!(pane.reading, Some(Reading::Wanted)) {
        read_history(pane, id, 1, out, pending);
    }
}

fn start_over(pane: &mut Pane) {
    pane.synced = false;
    pane.utf8.reset();
    pane.seeding = true;
    pane.seed += 1;
    pane.capture = None;
    pane.capture_size = None;
    pane.wrote_seeding = false;
    // What it wrote as it was continued is dropped with the rest, and a
    // history read with it is of no use without the screen that follows it.
    pane.held = None;
    pane.reading = match pane.reading.take() {
        Some(Reading::Continued { text: Some(_) }) => Some(Reading::Wanted),
        // The reply still to come is judged as any other.
        Some(Reading::Continued { text: None }) => Some(Reading::Running {
            wrote: true,
            reads: 1,
        }),
        reading => reading,
    };
}

/// Pauses a pane for this client, to read it in step once tmux has. The
/// pause is this client's own: no other client of the session sees it.
fn pause(pane: &mut Pane, id: PaneId, out: &mut String, pending: &mut VecDeque<Pending>) {
    if !pane.pausing {
        pane.pausing = true;
        let command = format!("refresh-client -A '%{id}:pause'");
        send(out, pending, command, Pending::Pause(id));
    }
}

/// What a pane is seeded from, in the order [`on_reply`] takes the replies.
fn seed_commands(id: PaneId, seed: u64) -> [(String, Pending); 3] {
    [
        (
            format!("display-message -p -t %{id} '{PANE_SIZE_FORMAT}'"),
            Pending::CaptureSize(id, seed),
        ),
        (
            format!("capture-pane -p -e -J -t %{id}"),
            Pending::Capture(id, seed),
        ),
        (
            format!(
                "display-message -p -t %{id} '#{{cursor_x}} #{{cursor_y}} #{{alternate_on}} #{{cursor_flag}} #{{mouse_any_flag}} #{{mouse_standard_flag}} #{{mouse_button_flag}} #{{mouse_all_flag}} #{{mouse_sgr_flag}} #{{mouse_utf8_flag}} {PANE_SIZE_FORMAT}'"
            ),
            Pending::Cursor(id, seed),
        ),
    ]
}

/// The command that reads a pane's history, for [`history_read`].
fn history_command(id: PaneId) -> String {
    format!("{} %{id}", crate::search::CAPTURE.join(" "))
}

/// Asks for a running pane's history, for the `reads`th time.
fn read_history(
    pane: &mut Pane,
    id: PaneId,
    reads: u8,
    out: &mut String,
    pending: &mut VecDeque<Pending>,
) {
    pane.reading = Some(Reading::Running {
        wrote: false,
        reads,
    });
    send(out, pending, history_command(id), Pending::History(id));
}

/// Whether tmux was asked to continue the pane and has not answered yet. A
/// `%pause` heard until then tells of the pause that ends: tmux pauses no
/// pane that is paused.
fn is_continuing(pending: &VecDeque<Pending>, id: PaneId) -> bool {
    pending.iter().any(|what| {
        let what = match what {
            Pending::Chained(what) => what,
            what => what,
        };
        matches!(what, Pending::Continue(pane) if *pane == id)
    })
}

/// Continues a pane that was paused to read it, and reads its screen, and
/// its history if that is wanted, as they are then. tmux sends nothing of a
/// paused pane and runs one line's commands together, so all the pane's
/// output from here on is from after the reads, wherever tmux puts the
/// replies among it.
fn continue_and_read(
    pane: &mut Pane,
    id: PaneId,
    out: &mut String,
    pending: &mut VecDeque<Pending>,
) {
    start_over(pane);
    pane.pausing = false;
    pane.held = Some(Vec::new());
    let mut line = vec![(
        format!("refresh-client -A '%{id}:continue'"),
        Pending::Continue(id),
    )];
    if matches!(pane.reading, Some(Reading::Wanted)) {
        pane.reading = Some(Reading::Continued { text: None });
        line.push((history_command(id), Pending::History(id)));
    }
    let [size, screen, cursor] = seed_commands(id, pane.seed);
    line.extend([size, screen]);
    for (command, what) in line {
        out.push_str(&command);
        out.push_str(" ; ");
        pending.push_back(Pending::Chained(Box::new(what)));
    }
    let (command, what) = cursor;
    send(out, pending, command, what);
}

/// A pane's history arrived: viewers get it here, after the output it holds
/// and before what the pane wrote since. Where that is not certain, it is
/// read again:
///
/// - the pane is being seeded, so viewers miss output the history holds;
/// - tmux put output from after the read in front of it. It writes a reply
///   once all output from before it is out, but goes on with one pane's while
///   another's holds the reply up. The other's then ends right before the
///   reply, so a pane that wrote since it was asked, and not last, may be
///   ahead (`control_write_pending` in tmux's `control.c`).
///
/// While another pane floods, every read can go like that, so after
/// [`RUNNING_READS`] the pane is paused for it ([`continue_and_read`]).
fn history_read(
    shared: &Shared,
    session: &str,
    id: PaneId,
    wrote_last: Option<PaneId>,
    lines: Option<Vec<String>>,
    out: &mut String,
    pending: &mut VecDeque<Pending>,
) {
    let mut state = shared.state.lock().unwrap();
    let Some(pane) = state.panes.get_mut(&id).filter(|p| p.owner == session) else {
        return;
    };
    // Every line ends in a newline, as when a command prints them.
    let read = lines.map(|lines| Arc::from(lines.join("\n") + "\n"));
    match &mut pane.reading {
        // Told once the screen read with it is seeded.
        Some(Reading::Continued { text }) if read.is_some() => *text = read,
        Some(Reading::Running { .. }) if read.is_some() && pane.pausing => {
            pane.reading = Some(Reading::Wanted);
        }
        Some(Reading::Running { reads, .. }) if read.is_some() && !pane.synced => {
            let reads = *reads;
            read_history(pane, id, reads, out, pending);
        }
        Some(Reading::Running { wrote: true, reads })
            if read.is_some() && wrote_last != Some(id) && !shared.backend.replies_in_step() =>
        {
            if *reads < RUNNING_READS {
                let reads = *reads + 1;
                read_history(pane, id, reads, out, pending);
            } else {
                pane.reading = Some(Reading::Wanted);
                pause(pane, id, out, pending);
            }
        }
        reading => {
            if let Some(Reading::Continued { .. }) = reading {
                // Its screen does not come either. Should the pane still be
                // there, the next listing seeds it.
                pane.seeding = false;
                pane.held = None;
            }
            pane.reading = None;
            pane.tell_viewers(|_| PaneUpdate::History(read));
        }
    }
}

/// A pane's size, as [`pane_size`] reads it.
const PANE_SIZE_FORMAT: &str = "#{pane_width} #{pane_height}";

/// `(rows, cols)` from the next two fields of a [`PANE_SIZE_FORMAT`] reply.
fn pane_size<'a>(mut fields: impl Iterator<Item = &'a str>) -> Option<(NonZeroU16, NonZeroU16)> {
    let cols = fields.next()?.parse().ok()?;
    let rows = fields.next()?.parse().ok()?;
    Some((rows, cols))
}

fn send(out: &mut String, pending: &mut VecDeque<Pending>, command: String, what: Pending) {
    out.push_str(&command);
    out.push('\n');
    pending.push_back(what);
}

fn on_reply(
    shared: &Shared,
    session: &str,
    what: Pending,
    ok: bool,
    lines: Vec<String>,
    out: &mut String,
    pending: &mut VecDeque<Pending>,
) {
    let mut state = shared.state.lock().unwrap();
    let replace_invalid_utf8 = state
        .sessions
        .get(session)
        .is_some_and(|s| s.replace_invalid_utf8);
    match what {
        Pending::Input | Pending::Continue(_) | Pending::Seat | Pending::Kept => {}
        Pending::Facts => {
            let mut facts = lines
                .first()
                .filter(|_| ok)
                .and_then(|line| Facts::parse(line));
            if let Some(entry) = state.sessions.get_mut(session)
                && let Some(facts) = &mut facts
            {
                // Stay conservative until the corresponding client list has
                // arrived; a later facts poll must retain the counted value.
                facts.foreign_clients = entry.facts.as_ref().map_or(1, |f| f.foreign_clients);
            }
            if let Some(entry) = state.sessions.get_mut(session)
                && facts.is_some()
                && entry.facts != facts
            {
                entry.facts = facts;
                drop(state);
                shared.bump();
            }
        }
        Pending::Observers(asked) => {
            if ok {
                let count = lines
                    .iter()
                    .filter(|line| {
                        let mut flags = line.split(',');
                        !(flags.clone().any(|f| f == "control-mode")
                            && flags.any(|f| f.starts_with("pause-after")))
                    })
                    .count() as u32;
                if let Some(entry) = state.sessions.get_mut(session)
                    && let Some(facts) = &mut entry.facts
                {
                    let is_new = std::mem::replace(&mut facts.foreign_clients, count) != count;
                    if shared.counted(entry, asked) || is_new {
                        drop(state);
                        shared.bump();
                    }
                }
            }
        }
        Pending::Activity => {
            let seconds = session_output(lines.iter().map(String::as_str));
            if let (true, Some(seconds), Some(entry)) =
                (ok, seconds, state.sessions.get_mut(session))
                && entry.activity.last_output.is_none()
            {
                entry.activity.last_output =
                    Some(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds));
                drop(state);
                shared.bump();
            }
        }
        Pending::Version
        | Pending::Me
        | Pending::Clients
        | Pending::Delivery(_)
        | Pending::Chained(_)
        | Pending::Pause(_)
        | Pending::History(_) => {
            unreachable!("handled in follow_inner")
        }
        Pending::ListPanes if ok => {
            let listed: Vec<ListedPane> = lines
                .iter()
                .filter_map(|line| {
                    let (dimensions, command) = line.split_once('\t').unwrap_or((line, ""));
                    let mut fields = dimensions.split_whitespace();
                    let id = control::parse_pane(fields.next()?)?;
                    let cols = fields.next()?.parse().ok()?;
                    let rows = fields.next()?.parse().ok()?;
                    Some(ListedPane {
                        id,
                        cols,
                        rows,
                        pid: first_pid(command),
                        command: pid_program(command),
                    })
                })
                .collect();
            let mut changed = false;
            let mut other_program = false;
            for ListedPane {
                id,
                cols,
                rows,
                pid,
                command,
            } in &listed
            {
                let (id, cols, rows) = (*id, *cols, *rows);
                let pane = state.panes.entry(id).or_insert_with(|| {
                    changed = true;
                    Pane::new(session, command, (rows, cols), replace_invalid_utf8)
                });
                if pane.owner != session {
                    continue;
                }
                pane.pid.clone_from(pid);
                if pane.command != *command {
                    pane.command.clone_from(command);
                    changed = true;
                    other_program = true;
                }
                let size = pane.screen.screen().size();
                // A new pane needs seeding. A resized one does too, because
                // tmux reflows the pane itself and sends no output for that.
                if (!pane.synced && !pane.seeding) || size != (rows, cols) {
                    if size != (rows, cols) {
                        pane.resized = Some((tokio::time::Instant::now(), None));
                    }
                    pane.screen.set_size(rows, cols);
                    reseed(pane, id, out, pending);
                    changed = true;
                }
            }
            let listed_ids: Vec<PaneId> = listed.iter().map(|pane| pane.id).collect();
            let before = state.panes.len();
            state
                .panes
                .retain(|id, pane| pane.owner != session || listed_ids.contains(id));
            changed |= state.panes.len() != before;
            if let Some(entry) = state.sessions.get_mut(session)
                && entry.panes != listed_ids
            {
                entry.panes = listed_ids;
                changed = true;
            }
            drop(state);
            if other_program {
                // The quiet that reads the facts may be long in coming: an
                // agent given its brief at launch draws without a pause.
                request_facts(session, out, pending);
            }
            if changed {
                shared.bump();
            }
        }
        Pending::ListPanes => {}
        Pending::CaptureSize(id, asked) => {
            if let Some(pane) = state.panes.get_mut(&id).filter(|p| p.seed == asked) {
                pane.capture_size = lines
                    .first()
                    .filter(|_| ok)
                    .and_then(|line| pane_size(line.split(' ')));
                if !ok && pane.held.take().is_some() {
                    // The rest of its line does not come. Should the pane
                    // still be there, the next listing seeds it.
                    pane.seeding = false;
                }
            }
        }
        Pending::Capture(id, asked) => {
            if let Some(pane) = state.panes.get_mut(&id).filter(|p| p.seed == asked) {
                if !ok && pane.held.take().is_some() {
                    pane.seeding = false;
                    return;
                }
                pane.capture = Some(if ok { lines } else { Vec::new() });
            }
        }
        Pending::Cursor(id, asked) => {
            let Some(pane) = state.panes.get_mut(&id).filter(|p| p.seed == asked) else {
                return;
            };
            if pane.wrote_seeding {
                // Whether the capture holds that output is not known: read
                // it in step rather than publish a screen that may have
                // lost some.
                pane.capture = None;
                if shared.backend.replies_in_step() {
                    reseed(pane, id, out, pending);
                } else {
                    pause(pane, id, out, pending);
                }
                return;
            }
            let Some(capture) = pane.capture.take() else {
                return;
            };
            let mut fields = lines.first().map(String::as_str).unwrap_or("").split(' ');
            let x: u16 = fields.next().and_then(|f| f.parse().ok()).unwrap_or(0);
            let y: u16 = fields.next().and_then(|f| f.parse().ok()).unwrap_or(0);
            let alternate = fields.next() == Some("1");
            let visible = fields.next() != Some("0");
            let any = fields.next() == Some("1");
            let standard = fields.next() == Some("1");
            let button = fields.next() == Some("1");
            let all = fields.next() == Some("1");
            let sgr = fields.next() == Some("1");
            let utf8 = fields.next() == Some("1");
            // The size the capture was taken at, which need not be the size
            // last listed (`reseed`). Seeded at another, a taller capture's
            // rows would push its text off the top, and the program's
            // redraw for the size would read as news.
            let size = pane_size(fields);
            if size != pane.capture_size.take() {
                // Resized between the capture and the cursor: retry.
                reseed(pane, id, out, pending);
                return;
            }
            let (mut rows, mut cols) = pane.screen.screen().size();
            if let Some(size) = size
                && size != (rows, cols)
            {
                (rows, cols) = size;
                pane.resized = Some((tokio::time::Instant::now(), None));
            }
            // A capture holds no input modes. Bracketed paste is kept from
            // the screen this one replaces: a delivery waits for it (#242).
            let bracketed = pane.screen.screen().bracketed_paste();
            pane.screen = pane_screen(rows, cols, replace_invalid_utf8);
            pane.screen
                .process(&seed(&capture, x, y, alternate, visible));
            if bracketed {
                pane.screen.process(b"\x1b[?2004h");
            }
            // Capture-pane contains cells, not the program's mouse modes.
            if all {
                pane.screen.process(b"\x1b[?1003h");
            } else if button {
                pane.screen.process(b"\x1b[?1002h");
            } else if standard {
                pane.screen.process(b"\x1b[?1000h");
            } else if any {
                pane.screen.process(b"\x1b[?9h");
            }
            if sgr {
                pane.screen.process(b"\x1b[?1006h");
            } else if utf8 {
                pane.screen.process(b"\x1b[?1005h");
            }
            let rendition = crate::rendition::before_cursor(pane.screen.screen(), y, x);
            pane.screen.process(&rendition);
            pane.synced = true;
            pane.seeding = false;
            pane.changes += 1;
            pane.tell_viewers(Pane::screen_update);
            if let Some(Reading::Continued { text }) = pane
                .reading
                .take_if(|r| matches!(r, Reading::Continued { .. }))
            {
                pane.tell_viewers(|_| PaneUpdate::History(text));
            }
            for data in pane.held.take().unwrap_or_default() {
                let data = pane.utf8.pass(data);
                pane.screen.process(&data);
                pane.tell_viewers(|_| PaneUpdate::Output(data.into()));
            }
            // A prompt may already be up, with no output to come.
            pane.look();
            drop(state);
            shared.bump();
        }
    }
}

fn pane_screen(rows: NonZeroU16, cols: NonZeroU16, replace_invalid_utf8: bool) -> vt100::Parser {
    let mut screen = vt100::Parser::new(rows, cols, SCROLLBACK_LINES);
    if replace_invalid_utf8 {
        screen.render_replacement();
    }
    screen
}

/// The bytes that redraw a captured screen into a fresh emulator: the lines,
/// then the cursor where tmux has it.
fn seed(capture: &[String], x: u16, y: u16, alternate: bool, visible: bool) -> Vec<u8> {
    let mut bytes = Vec::new();
    if alternate {
        bytes.extend_from_slice(b"\x1b[?1049h");
    }
    bytes.extend_from_slice(capture.join("\r\n").as_bytes());
    bytes.extend_from_slice(format!("\x1b[0m\x1b[{};{}H", y + 1, x + 1).as_bytes());
    if !visible {
        bytes.extend_from_slice(b"\x1b[?25l");
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ahjo-z6xf: only a wait for a child clears a shell; whatever else it
    /// rests in may be its prompt.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_shell_at_rest_is_not_taken_to_wait_for_a_child() {
        assert!(is_child_wait("do_wait") && is_child_wait("do_wait.part.0"));
        for at in ["futex_do_wait", "wait_woken", "do_sigsuspend", "0", ""] {
            assert!(!is_child_wait(at), "{at}");
        }
    }

    #[test]
    fn a_follower_starts_from_the_output_the_last_one_kept() {
        assert_eq!(starting_output("100  "), Some(100), "none kept");
        assert_eq!(starting_output("100"), Some(100));
        // The redraws as it left, and while it followed, are not output.
        assert_eq!(starting_output("203 50 200"), Some(50));
        assert_eq!(starting_output("150 50 200"), Some(50));
        // Activity well after it left is output nobody followed.
        assert_eq!(starting_output("300 50 200"), Some(300));
        assert_eq!(starting_output(""), None);
    }

    #[test]
    fn setting_modes_writes_no_text() {
        // What Claude Code writes when a client attaches.
        assert!(!writes_text(
            b"\x1b(B\x0f\x1b[?2004h\x1b[<u\x1b[>5u\x1b[>4;2m"
        ));
        assert!(!writes_text(b"\x1b]0;title\x07\x1b]2;t\x1b\\\r\n\x07"));
        assert!(writes_text(b"\x1b[1mok\x1b[0m"));
        assert!(writes_text("\x1b[2K⠋".as_bytes()));
    }

    #[test]
    fn a_repaint_from_the_top_is_told() {
        assert!(repaints(
            b"\x1b[?25l\x1b[2D\x1b[5B\x1b[H\x1b[2K\x1b[1B\x1b[2K"
        ));
        assert!(repaints(b"x\x1b[2Jy"));
        assert!(!repaints(b"\x1b[2Kprogress 40%\r"));
        assert!(!repaints(b"line 3001: build step ok\r\n"));
    }

    #[test]
    fn a_redraw_adds_no_text_and_output_does() {
        let before = "$ ls\nnotes.txt\n$ ";
        assert!(!adds_text([before], "$ ls\n  notes.txt  \n\n$"));
        assert!(adds_text([before], "$ ls\nnotes.txt\n$ echo hi\nhi"));
        assert!(!adds_text(["~\n~\n"], "~\n~\n~\n"));
        // vim's ruler moves, a rule grows, a long line wraps elsewhere.
        assert!(!adds_text(["x\n  1,1     All"], "x\n 1,1  All"));
        let rule = "────\nReply with the single\nword hi";
        assert!(!adds_text(
            [rule],
            "──────────\nReply with the single word\nhi"
        ));
        let path = "$ /tmp/a/very/lo\nng/path";
        assert!(!adds_text([path], "$ /tmp/a/ve\nry/long/path"));
        // Text cut short, at the end or in the middle.
        assert!(!adds_text(["saving is off"], "saving is of…"));
        assert!(!adds_text(["/…/own-term/proj/alpha"], "/…/proj/alpha"));
        // Widened, it shows the rest of a line it cut or ended early.
        let (wide, narrow) = ("saving is off — inherited", "saving is of…");
        assert!(!adds_text([narrow], wide));
        assert!(!adds_text(
            ["x\nbypass permissions on"],
            "x\nbypass permissions on (shift+tab to cycle)"
        ));
        // Output going on from a short line, or under a cut one, is new.
        assert!(adds_text(["$ make"], "$ make done"));
        assert!(adds_text([narrow], "saving is off\nbuild failed"));
    }

    #[test]
    fn facts_read_the_command_and_a_folder_with_spaces() {
        let f =
            Facts::parse("2 3 manual 1 4242 claude $3\t1755600000\t\t\t/srv/the app\t/srv/my app")
                .unwrap();
        assert_eq!(
            (f.windows, f.foreign_clients, f.pinned, f.mouse),
            (2, 2, true, true)
        );
        assert_eq!(
            (f.command.as_str(), f.path.as_str()),
            ("claude", "/srv/my app")
        );
        assert_eq!(f.launch_folder, "/srv/the app");
        assert_eq!(f.created, Some(1_755_600_000));
        assert_eq!((f.issue, f.dedicated), (None, false));
        let marked = |dedicated: &str| {
            let issue = "bead:n:/srv/the app#a-1";
            let facts =
                format!("1 1 latest 0 1 bash $3\t1755600000\t{dedicated}\t{issue}\t/srv\t/srv");
            let facts = Facts::parse(&facts).unwrap();
            assert_eq!(facts.issue.as_deref(), Some(issue));
            facts.dedicated
        };
        assert!(marked("$3 bead:n:/srv/the app#a-1"));
        for other in [
            "",
            "1",
            "$4 bead:n:/srv/the app#a-1",
            "$3 bead:n:/srv/the app#a-2",
        ] {
            assert!(!marked(other), "{other:?}");
        }
        let older = Facts::parse("1 1 latest 0").unwrap();
        assert_eq!((older.command.as_str(), older.path.as_str()), ("", ""));
    }

    #[test]
    fn seeding_redraws_the_capture_and_places_the_cursor() {
        let capture = vec!["\x1b[1mbold\x1b[0m line".to_owned(), "$ ".to_owned()];
        let mut screen =
            vt100::Parser::new(5_u16.try_into().unwrap(), 20_u16.try_into().unwrap(), 0);
        screen.process(&seed(&capture, 2, 1, false, false));
        assert_eq!(screen.screen().contents(), "bold line\n$ ");
        assert_eq!(screen.screen().cursor_position(), (1, 2));
        assert!(screen.screen().cell(0, 0).unwrap().bold());
        assert!(screen.screen().hide_cursor());
    }

    #[test]
    fn seeding_an_alternate_screen_switches_to_it() {
        let mut screen =
            vt100::Parser::new(5_u16.try_into().unwrap(), 20_u16.try_into().unwrap(), 0);
        screen.process(&seed(&["vim".to_owned()], 0, 0, true, true));
        assert!(screen.screen().alternate_screen());
    }

    /// tmux 3.6a's words for each way a connection fails.
    #[test]
    fn only_an_absent_or_stale_socket_means_no_server() {
        let says = |text: &str| no_server(&anyhow::anyhow!("{text}"));
        assert!(says("no server running on /tmp/s/tmux"));
        assert!(says("[server exited unexpectedly]"));
        assert!(says("server exited unexpectedly"));
        assert!(says(
            "error connecting to /tmp/s/tmux (No such file or directory)"
        ));
        assert!(!says("error connecting to /tmp/s/tmux (Permission denied)"));
        assert!(!says(
            "error connecting to /tmp/s/tmux (Resource temporarily unavailable)"
        ));
        assert!(!says("BLOCKED by CHROTE tmux wrapper: kill-server"));
        // The path may hold the very words, and is not the reason.
        assert!(!says(
            "error connecting to /tmp/no server running on/tmux (Permission denied)"
        ));
        assert!(!says(
            "error connecting to /tmp/error connecting to (No such file or directory)/tmux (Permission denied)"
        ));
    }

    #[test]
    fn only_tmux_saying_so_means_no_session() {
        let says = |text: &str| no_session(&anyhow::anyhow!("{text}"));
        assert!(says("can't find session: owned"));
        assert!(!says(
            "error connecting to /tmp/can't find session: owned/tmux (Permission denied)"
        ));
    }

    /// A server that never answers, but what it `says` to display-message.
    struct Mute {
        says: Option<&'static str>,
    }

    impl Backend for Mute {
        fn command<'a>(&'a self, args: &'a [&'a str]) -> crate::backend::Reply<'a, String> {
            match self.says.filter(|_| args[0] == "display-message") {
                Some(says) => Box::pin(async { Ok(says.to_owned()) }),
                None => Box::pin(std::future::pending()),
            }
        }
        fn create_session<'a>(
            &'a self,
            _: &'a crate::SessionSpec,
        ) -> crate::backend::Reply<'a, crate::SessionRef> {
            Box::pin(std::future::pending())
        }
        fn kill_session<'a>(&'a self, _: &'a crate::SessionRef) -> crate::backend::Reply<'a, ()> {
            Box::pin(std::future::pending())
        }
        fn size<'a>(&'a self, _: &'a str, _: u16, _: u16) -> crate::backend::Reply<'a, ()> {
            Box::pin(std::future::pending())
        }
        fn stream<'a>(
            &'a self,
            _: &'a [&'a str],
        ) -> crate::backend::Reply<'a, crate::backend::Stream> {
            Box::pin(std::future::pending())
        }
        fn attach<'a>(&'a self, _: &'a str) -> crate::backend::Attaching<'a> {
            Box::pin(std::future::pending())
        }
    }

    /// An engine on [`Mute`] with pane 7 of a session, and that session's
    /// queue, which the test empties as a follower would.
    fn mute() -> (Engine, mpsc::Receiver<Request>) {
        mute_but(None)
    }

    fn mute_but(says: Option<&'static str>) -> (Engine, mpsc::Receiver<Request>) {
        let engine = Engine::start_lazy(Mute { says });
        let (requests, queue) = mpsc::channel(64);
        let size = NonZeroU16::new(24).unwrap();
        let mut state = engine.shared.state.lock().unwrap();
        let pane = Pane::new("$0", "sh", (size, size), false);
        state.panes.insert(7, pane);
        let session = Session {
            replace_invalid_utf8: false,
            name: "it".to_owned(),
            panes: vec![7],
            requests,
            seat: None,
            facts: None,
            counted: None,
            activity: Activity::default(),
            follow: None,
            following: true,
            read: None,
            tried: None,
            harness: false,
            start: Start::default(),
            was_read: true,
        };
        state.sessions.insert("$0".to_owned(), session);
        drop(state);
        (engine, queue)
    }

    /// Everything queued: the keys of each input, and the name of the rest.
    fn queued(queue: &mut mpsc::Receiver<Request>) -> Vec<String> {
        std::iter::from_fn(|| queue.try_recv().ok())
            .map(|request| match request {
                Request::Input(input) => match input.data {
                    Typed::Keys(keys) => String::from_utf8(keys).unwrap(),
                    Typed::Paste(text) => text,
                },
                Request::Release => "release".to_owned(),
                Request::Claim { cols, .. } => format!("claim {cols}"),
                _ => "other".to_owned(),
            })
            .collect()
    }

    /// Keys refused while a server is silent are not followed by the rest of
    /// their line, and its Enter, once it answers: half a line would be run.
    /// Who typed them is told, and is heard again after a pause.
    #[tokio::test(start_paused = true)]
    async fn a_line_with_keys_refused_is_not_ended() {
        let (engine, mut queue) = mute();
        let (untaken, mut told) = mpsc::unbounded_channel();
        let by = Typist { pane: 107, untaken };
        let types = async |keys: &str| {
            engine
                .type_input(7, Typed::Keys(keys.as_bytes().to_vec()), by.clone())
                .await
        };
        for _ in 0..64 {
            types("a").await.unwrap();
        }
        assert!(told.try_recv().is_err(), "all wait for the server");
        types("b").await.unwrap_err();
        assert_eq!(told.try_recv().ok(), Some((107, Untaken::NoAnswer)));

        // The server answers, and there is room again.
        assert_eq!(queued(&mut queue), vec!["a"; 64]);
        for keys in ["c", "\r"] {
            types(keys).await.unwrap();
        }
        assert_eq!(queued(&mut queue), Vec::<String>::new());
        // Another client's keys are its own.
        let (untaken, mut other_told) = mpsc::unbounded_channel();
        let other = Typist { pane: 7, untaken };
        engine
            .type_input(7, Typed::Keys(b"d".to_vec()), other)
            .await
            .unwrap();
        assert_eq!(queued(&mut queue), ["d"]);
        assert!(told.try_recv().is_err() && other_told.try_recv().is_err());

        // Ctrl+C gives the line up, as a pause does.
        types("\x03").await.unwrap();
        types("e").await.unwrap();
        assert_eq!(queued(&mut queue), ["\x03", "e"]);
        for _ in 0..64 {
            types("a").await.unwrap();
        }
        types("b").await.unwrap_err();
        queued(&mut queue);
        tokio::time::advance(delivery::TYPING_PAUSE).await;
        types("f").await.unwrap();
        assert_eq!(queued(&mut queue), ["f"]);
    }

    /// The seat given back while a server is silent is given back to it too,
    /// before whatever is asked for later, and nobody waits for that.
    #[tokio::test(start_paused = true)]
    async fn a_seat_given_back_to_a_silent_server_is_not_kept() {
        for all in [false, true] {
            let (engine, mut queue) = mute();
            let seat = |holder| {
                let mut state = engine.shared.state.lock().unwrap();
                state.sessions.get_mut("$0").unwrap().seat = holder;
            };
            seat(Some(1));
            for _ in 0..64 {
                engine.send_input(7, b"a".to_vec()).await.unwrap();
            }
            let begun = tokio::time::Instant::now();
            match all {
                true => engine.release_all(1).await,
                false => engine.release(7, 1).await.unwrap(),
            }
            assert_eq!(begun.elapsed(), Duration::ZERO);
            tokio::task::yield_now().await;
            queued(&mut queue);
            tokio::task::yield_now().await;
            assert_eq!(queued(&mut queue), ["release"], "all: {all}");
        }
    }

    /// A client that leaves while another's claim waits is not given the
    /// seat back when that claim is refused: nobody would let go of it.
    #[tokio::test(start_paused = true)]
    async fn a_claim_refused_gives_no_seat_to_one_who_left() {
        let (engine, mut queue) = mute_but(Some("latest"));
        engine.claim(7, 1, 80, 24).await.unwrap();
        assert_eq!(queued(&mut queue), ["claim 80"]);
        let seat = || engine.shared.state.lock().unwrap().sessions["$0"].seat;
        assert_eq!(seat(), Some(1));
        for _ in 0..64 {
            engine.send_input(7, b"a".to_vec()).await.unwrap();
        }
        let claims = engine.claim(7, 2, 100, 30);
        let leaves = async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            engine.release_all(1).await;
        };
        let (claimed, ()) = tokio::join!(claims, leaves);
        assert!(claimed.unwrap_err().is::<Unanswered>());
        assert_eq!(seat(), None);
        queued(&mut queue);
        tokio::task::yield_now().await;
        assert_eq!(queued(&mut queue), ["release"]);
    }

    /// The limit is where every question goes through, so none is without.
    #[tokio::test(start_paused = true)]
    async fn a_question_to_a_silent_server_has_a_limit_and_then_is_refused_at_once() {
        let (engine, _queue) = mute();
        let ask = async || engine.backend().command(&["display-message"]).await;
        assert!(ask().await.unwrap_err().is::<Unanswered>());
        engine.fresh().await;
        let begun = tokio::time::Instant::now();
        assert!(ask().await.unwrap_err().is::<Unanswered>());
        assert!(engine.claim(7, 1, 80, 24).await.is_err());
        assert_eq!(begun.elapsed(), Duration::ZERO);
    }
}
