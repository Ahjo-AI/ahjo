//! A stand-in for the area that provides the node's sessions, for a test of
//! an area that only lists sessions and delivers text to them: no tmux, no
//! terminals. List [`LISTING`] with the area under
//! test, then reach the fake through [`crate::node::Node::fake_sessions`].
//!
//! It runs no programs: its seats, screens and input refuse, so an area that
//! runs seats needs the real thing.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use ahjo_node_kit::{Area, BoxFuture, Built, Listing, Setup};
use ahjo_term::backend::Reply;
use ahjo_term::control::PaneId;
use ahjo_term::engine::{Activity, Delivering, PaneStream, SessionInfo};
use ahjo_term::{Generation, Renames, Screen, SessionRef, SessionSpec, Sessions, Start};
use anyhow::bail;
use tokio::sync::{broadcast, watch};

/// The stand-in as a test lists it: no frame kinds, no commands.
pub const LISTING: Listing = Listing {
    name: "fake-sessions",
    kinds: &[],
    commands: &[],
    build: &build,
};

/// One text delivered to a session's pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delivered {
    pub session: String,
    pub text: String,
    pub enter: bool,
}

#[derive(Default)]
struct State {
    sessions: Vec<SessionInfo>,
    users: Vec<String>,
    refusing: Vec<String>,
    /// Those in a private workspace ([`FakeSessions::set_private`]).
    private: Option<Vec<String>>,
    delivered: Vec<Delivered>,
    next: u32,
    /// How often the servers restarted: their identity.
    restarts: u64,
    /// When the servers now running started, Unix seconds.
    started: u64,
}

/// The sessions a test says the node has, and what was delivered to them.
pub struct FakeSessions {
    state: Mutex<State>,
    changed: watch::Sender<u64>,
    renames: broadcast::Sender<(String, String)>,
    /// Listings wait while this holds ([`FakeSessions::hold`]).
    held: watch::Sender<bool>,
    /// How many listings wait now.
    waiting: AtomicUsize,
}

impl FakeSessions {
    fn new() -> FakeSessions {
        FakeSessions {
            state: Mutex::new(State {
                private: Some(vec![]),
                ..State::default()
            }),
            changed: watch::channel(0).0,
            renames: broadcast::channel(16).0,
            held: watch::channel(false).0,
            waiting: AtomicUsize::new(0),
        }
    }

    /// Holds every listing of the sessions until [`FakeSessions::release`]:
    /// whatever lists them to answer (a full list of scheduled prompts
    /// checking its targets) stays on its way, as on a slow node.
    pub fn hold(&self) {
        self.held.send_replace(true);
    }

    /// Lets the held listings answer, with the sessions as they are then.
    pub fn release(&self) {
        self.held.send_replace(false);
    }

    /// How many listings wait for [`FakeSessions::release`] now.
    pub fn waiting(&self) -> usize {
        self.waiting.load(Ordering::SeqCst)
    }

    /// Adds a session on the node's own server; answers with its id.
    pub fn add(&self, name: &str) -> String {
        self.add_for(None, name)
    }

    /// Adds a session on `user`'s server (followed from now on).
    pub fn add_of(&self, user: &str, name: &str) -> String {
        self.add_for(Some(user), name)
    }

    fn add_for(&self, user: Option<&str>, name: &str) -> String {
        let mut state = self.state.lock().unwrap();
        state.next += 1;
        let id = format!("${}", state.next);
        if let Some(user) = user.filter(|u| !state.users.iter().any(|k| k == u)) {
            state.users.push(user.to_owned());
        }
        let pane = state.next;
        state.sessions.push(SessionInfo {
            id: id.clone(),
            name: name.to_owned(),
            panes: vec![ahjo_term::engine::PaneInfo {
                id: pane,
                cols: 100,
                rows: 30,
                command: String::new(),
            }],
            seat: None,
            facts: None,
            counted: None,
            activity: Activity::default(),
            waiting: vec![],
            user: user.map(str::to_owned),
            is_silent: false,
        });
        drop(state);
        self.changed.send_modify(|n| *n += 1);
        id
    }

    /// Renames a session and tells whoever follows renames.
    pub fn rename(&self, from: &str, to: &str) {
        for session in self.state.lock().unwrap().sessions.iter_mut() {
            if session.name == from {
                session.name = to.to_owned();
            }
        }
        let _ = self.renames.send((from.to_owned(), to.to_owned()));
        self.changed.send_modify(|n| *n += 1);
    }

    /// Ends the session named `name`, as closing it does: no rename is
    /// told.
    pub fn close(&self, name: &str) {
        self.state
            .lock()
            .unwrap()
            .sessions
            .retain(|s| s.name != name);
        self.changed.send_modify(|n| *n += 1);
    }

    /// Restarts the servers, as a reboot does: every session ends, and
    /// those added after have ids from the start again.
    pub fn restart(&self) {
        let mut state = self.state.lock().unwrap();
        state.sessions.clear();
        state.next = 0;
        state.restarts += 1;
        state.started = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        drop(state);
        self.changed.send_modify(|n| *n += 1);
    }

    /// Makes deliveries to the session named `name` fail.
    pub fn refuse(&self, name: &str) {
        self.state.lock().unwrap().refusing.push(name.to_owned());
    }

    /// Says that the sessions named `names` are in a private workspace;
    /// with `None`, which are cannot be told.
    pub fn set_private(&self, names: Option<&[&str]>) {
        let names = names.map(|names| names.iter().map(|n| (*n).to_owned()).collect());
        self.state.lock().unwrap().private = names;
    }

    /// Everything delivered so far, in order.
    pub fn delivered(&self) -> Vec<Delivered> {
        self.state.lock().unwrap().delivered.clone()
    }

    fn named(&self, pane: PaneId) -> Option<SessionInfo> {
        let state = self.state.lock().unwrap();
        (state.sessions.iter())
            .find(|s| s.panes.iter().any(|p| p.id == pane))
            .cloned()
    }
}

impl Sessions for FakeSessions {
    fn list(&self) -> Vec<SessionInfo> {
        self.state.lock().unwrap().sessions.clone()
    }

    fn listed(&self) -> Reply<'_, Vec<SessionInfo>> {
        Box::pin(async move {
            let mut held = self.held.subscribe();
            if *held.borrow_and_update() {
                self.waiting.fetch_add(1, Ordering::SeqCst);
                let _ = held.wait_for(|held| !*held).await;
                self.waiting.fetch_sub(1, Ordering::SeqCst);
            }
            Ok(self.list())
        })
    }

    fn private_names(&self) -> Reply<'_, Vec<String>> {
        Box::pin(async move {
            match self.state.lock().unwrap().private.clone() {
                Some(names) => Ok(names),
                None => bail!("the sessions were not listed in time"),
            }
        })
    }

    fn users(&self) -> Vec<String> {
        self.state.lock().unwrap().users.clone()
    }

    fn watch(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    fn renames(&self) -> Vec<(Option<String>, Renames)> {
        vec![(None, self.renames.subscribe())]
    }

    fn active_pane<'a>(&'a self, session: &'a str) -> Reply<'a, PaneId> {
        Box::pin(async move {
            let state = self.state.lock().unwrap();
            match state.sessions.iter().find(|s| s.id == session) {
                Some(s) => Ok(s.panes[0].id),
                None => bail!("no session {session}"),
            }
        })
    }

    fn local_pane(&self, pane: PaneId) -> PaneId {
        pane
    }

    fn deliver(&self, pane: PaneId, text: String, enter: bool) -> Reply<'_, Delivering> {
        Box::pin(async move {
            let Some(session) = self.named(pane) else {
                bail!("no pane {pane}");
            };
            let mut state = self.state.lock().unwrap();
            let delivered = !state.refusing.contains(&session.name);
            if delivered {
                state.delivered.push(Delivered {
                    session: session.name,
                    text,
                    enter,
                });
            }
            Ok(Delivering::settled(delivered))
        })
    }

    fn start(&self, start: Start) -> Reply<'_, String> {
        Box::pin(async move {
            let user = (!start.user.is_empty()).then_some(start.user.as_str());
            Ok(self.add_for(user, &start.name))
        })
    }

    fn create(&self, _spec: SessionSpec) -> Reply<'_, SessionRef> {
        Box::pin(async { bail!("the fake sessions run no seats") })
    }

    fn find<'a>(&'a self, _name: &'a str) -> Reply<'a, Option<SessionRef>> {
        Box::pin(async { Ok(None) })
    }

    fn seat<'a>(&'a self, _name: &'a str) -> Reply<'a, Option<SessionRef>> {
        Box::pin(async { Ok(None) })
    }

    fn verify<'a>(&'a self, _seat: &'a SessionRef) -> Reply<'a, ()> {
        Box::pin(async { bail!("the fake sessions run no seats") })
    }

    fn kill<'a>(&'a self, _seat: &'a SessionRef) -> Reply<'a, ()> {
        Box::pin(async { bail!("the fake sessions run no seats") })
    }

    fn follow(&self, _pane: PaneId) -> Option<PaneStream> {
        None
    }

    fn screen(&self, _pane: PaneId) -> Option<Screen> {
        None
    }

    fn input(&self, pane: PaneId, _bytes: Vec<u8>) -> Reply<'_, ()> {
        Box::pin(async move { bail!("the fake sessions take no input (pane {pane})") })
    }

    fn pid(&self, pane: PaneId) -> Reply<'_, u32> {
        Box::pin(async move { bail!("the fake sessions run no programs (pane {pane})") })
    }

    fn server<'a>(&'a self, session: &'a str) -> Reply<'a, Generation> {
        Box::pin(async move {
            let state = self.state.lock().unwrap();
            match state.sessions.iter().any(|s| s.id == session) {
                true => Ok(Generation {
                    pid: 1 + state.restarts as u32,
                    start_time: state.started,
                }),
                false => bail!("no session {session}"),
            }
        })
    }
}

/// The fakes of the nodes running, by node id.
static FAKES: Mutex<BTreeMap<String, Arc<FakeSessions>>> = Mutex::new(BTreeMap::new());

pub(crate) fn of(node: &str) -> Option<Arc<FakeSessions>> {
    FAKES.lock().unwrap().get(node).cloned()
}

struct Fake {
    node: String,
}

impl Area for Fake {
    fn stop(&self) -> BoxFuture<'_, ()> {
        FAKES.lock().unwrap().remove(&self.node);
        Box::pin(async {})
    }
}

/// Provides a [`FakeSessions`] to the node's other areas.
pub fn build(setup: &Setup) -> anyhow::Result<Built> {
    let fake = Arc::new(FakeSessions::new());
    setup.provided.provide::<dyn Sessions>(fake.clone())?;
    let node = setup.node.id.to_string();
    FAKES.lock().unwrap().insert(node.clone(), fake);
    Built::now(Fake { node })
}
