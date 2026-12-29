//! The page's side of one node: what the node said last (sessions,
//! launcher), the pane screens fed on the network thread, and the requests
//! in flight. It knows the terminals wire and nothing of views; it turns
//! frames into state and notices, and the page decides what to show. What it
//! sends waits in `out` until the page hands it to the node; a session's
//! launch, kill, rename, mouse and look wait in `actions` until the page
//! calls their commands.

use crate::store::sessions::{self, HeldBy};
use crate::store::workspace::LinkState;
use crate::term::screen::Screen;
use ahjo_terminals_contract::{
    Down, Launch, Launcher, MAX_SEND, Outcome, Session, SizingPane, Untaken, Up, encode_up,
};
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// Requests are numbered across the app, so a notice names one request.
static REQUESTS: AtomicU32 = AtomicU32::new(0);

fn next_request() -> u32 {
    REQUESTS.fetch_add(1, Ordering::Relaxed) + 1
}

pub type SharedScreen = Arc<Mutex<Screen>>;

/// How long a claim is given to arrive before typing claims it again.
pub const RETAKE_EVERY: Duration = Duration::from_secs(1);

/// A claim refused no longer than this before its server was found silent
/// was lost to that silence: the node gives a question 4 s, and finds out in
/// a listing begun up to 2 s later, which has 4 s too.
const LOST_WITHIN: Duration = Duration::from_secs(10);

/// A grid this app asked the node to size a pane to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Claimed {
    pub cols: u16,
    pub rows: u16,
    pub at: Instant,
    /// When the node refused it.
    refused: Option<Instant>,
}
pub type Screens = Arc<Mutex<HashMap<u32, SharedScreen>>>;

/// What happened that the user may need to hear about.
#[derive(Debug, Clone, PartialEq)]
pub enum Notice {
    /// Sessions that started waiting for an answer.
    Waiting(Vec<String>),
    /// Sessions whose agent just reported, as listed now.
    Reported(Vec<Session>),
    /// A launch's answer: the session it started, else why not.
    Launched {
        id: u32,
        answer: Result<Started, String>,
    },
    Deleted {
        id: u32,
        ok: bool,
        text: String,
    },
    Renamed {
        id: u32,
        ok: bool,
        text: String,
    },
    /// The node set tmux's mouse mode; `text` says on how many servers.
    Moused {
        id: u32,
        ok: bool,
        text: String,
    },
    Delivered {
        id: u32,
        outcome: Outcome,
    },
    History {
        id: u32,
        pane: u32,
        text: Option<String>,
    },
    /// The link went before the history came: it will not.
    HistoryLost {
        id: u32,
    },
    ClaimRefused(String),
    /// What was typed into the pane went nowhere.
    InputUntaken {
        pane: u32,
        why: Untaken,
    },
}

/// A session a launch started, with what did not go as asked: no
/// completion notices, or a harness that did not start.
#[derive(Debug, Clone, PartialEq)]
pub struct Started {
    pub session: String,
    /// The folder it started in, as the node resolved it.
    pub folder: String,
    pub warning: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    pub node: String,
    pub pane: u32,
    pub line: u32,
    pub context: [String; 3],
    /// The session it was found in, or, once that one is gone, another that
    /// held the pane with it. `None` until a session list holds its pane.
    pub of: Option<HeldBy>,
    /// Every session that held its pane as last listed: grouped sessions
    /// share their panes.
    beside: Vec<HeldBy>,
    /// Its pane ended, and its output with it. For good: a later pane may
    /// take the same number.
    pub ended: bool,
}

impl Match {
    /// Holds the match to the session it was found in, as `sessions` now
    /// lists them.
    fn follow(&mut self, sessions: &[Session]) {
        if self.ended {
            return;
        }
        let holding: Vec<&Session> = (sessions.iter())
            .filter(|s| s.panes.iter().any(|p| p.id == self.pane))
            .collect();
        let now = match &self.of {
            None => holding.first().copied(),
            Some(own) => {
                // Its own comes first.
                let known = std::iter::once(own).chain(&self.beside);
                let still = known
                    .flat_map(|k| holding.iter().map(move |s| (k.is(s), *s)))
                    .find(|(is, _)| *is != Some(false));
                match still {
                    // The list to come says whether it is.
                    Some((None, _)) => return,
                    Some((_, s)) => Some(s),
                    None => {
                        self.ended = true;
                        None
                    }
                }
            }
        };
        if let Some(s) = now {
            self.of = Some(HeldBy::of(s));
            self.beside = holding.into_iter().map(HeldBy::of).collect();
        }
    }
}

#[derive(Default)]
pub struct Search {
    pub id: u32,
    pub matches: Vec<Match>,
    /// matches, panes read, truncated: set when the search is over.
    pub done: Option<(u32, u32, bool)>,
}

pub struct Thumb {
    pub text: String,
}

enum Request {
    Send,
    History,
}

/// What the page asks of a node's sessions through its commands; each that
/// answers carries the id its notice names.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// A launch; with a brief, an agent given it once ready, as
    /// `session launch` does.
    Launch {
        id: u32,
        launch: Launch,
        brief: Option<String>,
    },
    /// What a session runs, again in its folder as the node knows it,
    /// under the next free name (`session copy`).
    Copy {
        id: u32,
        session: String,
        install_completion_hooks: bool,
        size: Option<(u16, u16)>,
    },
    Delete {
        id: u32,
        session: String,
        created: Option<i64>,
    },
    Rename {
        id: u32,
        session: String,
        created: Option<i64>,
        name: String,
    },
    Mouse {
        id: u32,
        on: bool,
    },
    /// The user looked at the session while its report heard at `at` was
    /// news; no answer is awaited.
    Seen {
        session: String,
        at: u64,
    },
}

pub struct Remote {
    /// The node, by its id.
    pub node: String,
    /// The link to it, as the app last said.
    pub state: LinkState,
    /// Frames for the node, in order, until the page sends them.
    pub out: Vec<Vec<u8>>,
    /// Session actions, in order, until the page calls them.
    pub actions: Vec<Action>,
    pub sessions: Vec<Session>,
    /// This connection has sent a session list.
    pub known: bool,
    pub launcher: Option<Launcher>,
    screens: Screens,
    /// Last watched panes of ended sessions, retained only while bound.
    ended_screens: HashMap<(sessions::Key, u32), SharedScreen>,
    subscribed: HashSet<u32>,
    /// The grid each pane's seat was last claimed at by this app, and when.
    claimed: HashMap<u32, Claimed>,
    /// The panes it sized when its last link went; `None` until one has.
    sized_before: Option<HashSet<u32>>,
    pending: HashMap<u32, Request>,
    pub thumbs: HashMap<u32, Thumb>,
    pub search: Option<Search>,
}

impl Remote {
    pub fn new(node: &str, screens: Screens) -> Self {
        Self {
            node: node.to_string(),
            state: LinkState::Connecting,
            out: vec![],
            actions: vec![],
            sessions: vec![],
            known: false,
            launcher: None,
            screens,
            ended_screens: HashMap::new(),
            subscribed: HashSet::new(),
            claimed: HashMap::new(),
            sized_before: None,
            pending: HashMap::new(),
            thumbs: HashMap::new(),
            search: None,
        }
    }

    fn send(&mut self, up: Up) {
        if self.open() {
            self.out.push(encode_up(&up));
        }
    }

    fn request(&mut self, r: Request) -> u32 {
        let id = next_request();
        self.pending.insert(id, r);
        id
    }

    fn open(&self) -> bool {
        self.state == LinkState::Open
    }

    /// The link opened: what this app had on the last one is gone.
    pub fn opened(&mut self) {
        self.state = LinkState::Open;
        self.known = false;
        self.subscribed.clear();
        self.claimed.clear();
    }

    /// The link went. Pending requests will not be answered on a new
    /// socket; a send may have gone in before it went: unknown.
    pub fn closed(&mut self) -> Vec<Notice> {
        let unanswered: Vec<Notice> = self
            .pending
            .drain()
            .map(|(id, r)| match r {
                Request::Send => Notice::Delivered {
                    id,
                    outcome: Outcome::Unknown,
                },
                Request::History => Notice::HistoryLost { id },
            })
            .collect();
        if let Some(s) = &mut self.search
            && s.done.is_none()
        {
            s.done = Some((s.matches.len() as u32, 0, true));
        }
        self.out.clear();
        self.subscribed.clear();
        // One that went before it listed anything sized nothing yet.
        if self.known {
            self.known = false;
            // Where another client took the seat since, that one sized it.
            let sized = self.claimed.keys().copied();
            self.sized_before = Some(sized.filter(|pane| self.has_seat(*pane)).collect());
        }
        self.claimed.clear();
        unanswered
    }

    pub fn frame(&mut self, down: Down) -> Vec<Notice> {
        let node = self.node.clone();
        match down {
            Down::Sessions(mut list) => {
                for s in &mut list {
                    s.node = node.clone();
                }
                // Keep the last watched frame if the list arrives before
                // PaneGone. A PaneGone already captured it before a stale
                // list could cause a fresh, empty subscription.
                for old in &self.sessions {
                    if !list
                        .iter()
                        .any(|s| sessions::is(s, &sessions::Key::of(old)))
                    {
                        for pane in &old.panes {
                            if let Some(screen) = self.screen(pane.id) {
                                self.ended_screens
                                    .entry((sessions::Key::of(old), pane.id))
                                    .or_insert(screen);
                            }
                        }
                    }
                }
                // A new incarnation under the same name must not inherit an
                // earlier incarnation's terminal.
                for s in &list {
                    if !self
                        .sessions
                        .iter()
                        .any(|old| sessions::is(old, &sessions::Key::of(s)) && old.id == s.id)
                    {
                        self.ended_screens
                            .retain(|(key, _), _| key != &sessions::Key::of(s));
                    } else {
                        // A live session can shed panes indefinitely; frames
                        // of its old panes are no longer its ended frame.
                        self.ended_screens.retain(|(key, pane), _| {
                            key != &sessions::Key::of(s) || s.panes.iter().any(|p| p.id == *pane)
                        });
                    }
                }
                let started: Vec<String> = if self.known {
                    sessions::started_waiting(&self.sessions, &list)
                        .iter()
                        .map(|s| s.name.clone())
                        .collect()
                } else {
                    vec![]
                };
                // The first list after connecting is history, not news.
                let reported: Vec<Session> = if self.known {
                    sessions::reported(&self.sessions, &list)
                        .into_iter()
                        .cloned()
                        .collect()
                } else {
                    vec![]
                };
                let again = self.claims_to_repeat(&list);
                self.sessions = list;
                self.known = true;
                for (pane, lost) in again {
                    self.claimed.remove(&pane);
                    self.claim(pane, lost.cols, lost.rows);
                }
                for m in self.search.iter_mut().flat_map(|s| &mut s.matches) {
                    m.follow(&self.sessions);
                }
                let mut notices = vec![];
                if !started.is_empty() {
                    notices.push(Notice::Waiting(started));
                }
                if !reported.is_empty() {
                    notices.push(Notice::Reported(reported));
                }
                notices
            }
            Down::Launcher(l) => {
                self.launcher = Some(l);
                vec![]
            }
            Down::PaneGone(p) => {
                if let Some(screen) = self.screen(p)
                    && let Some(session) = self
                        .sessions
                        .iter()
                        .find(|s| s.panes.iter().any(|pane| pane.id == p))
                {
                    self.ended_screens
                        .entry((sessions::Key::of(session), p))
                        .or_insert(screen);
                }
                self.subscribed.remove(&p);
                self.claimed.remove(&p);
                vec![]
            }
            Down::Thumbnail { pane, text, .. } => {
                self.thumbs.insert(pane, Thumb { text });
                vec![]
            }
            Down::Delivered { id, outcome } => match self.pending.remove(&id) {
                Some(Request::Send) => vec![Notice::Delivered { id, outcome }],
                _ => vec![],
            },
            Down::History { id, pane, text } => match self.pending.remove(&id) {
                Some(Request::History) => vec![Notice::History { id, pane, text }],
                _ => {
                    if let Some(screen) = self.screen(pane) {
                        screen.lock().forget_history(id);
                    }
                    vec![]
                }
            },
            Down::Match {
                id,
                pane,
                line,
                context,
            } => {
                if let Some(s) = &mut self.search
                    && s.id == id
                {
                    let mut found = Match {
                        node: node.clone(),
                        pane,
                        line,
                        context,
                        of: None,
                        beside: vec![],
                        ended: false,
                    };
                    found.follow(&self.sessions);
                    // Read, then gone from the list before its match came.
                    found.ended = self.known && found.of.is_none();
                    s.matches.push(found);
                }
                vec![]
            }
            Down::Searched {
                id,
                matches,
                panes,
                truncated,
            } => {
                if let Some(s) = &mut self.search
                    && s.id == id
                {
                    s.done = Some((matches, panes, truncated));
                }
                vec![]
            }
            // The claim stays recorded, so the same grid is not asked for
            // again at every paint.
            Down::ClaimRefused { pane, reason } => {
                if let Some(claimed) = self.claimed.get_mut(&pane) {
                    claimed.refused = Some(Instant::now());
                }
                vec![Notice::ClaimRefused(reason)]
            }
            Down::InputUntaken { pane, why } => vec![Notice::InputUntaken { pane, why }],
            Down::Screen { .. } | Down::Output { .. } => vec![],
        }
    }

    pub fn screen(&self, pane: u32) -> Option<SharedScreen> {
        self.screens.lock().get(&pane).cloned()
    }

    pub fn ended_screen(&self, key: &sessions::Key, pane: Option<u32>) -> Option<SharedScreen> {
        pane.and_then(|p| self.ended_screens.get(&(key.clone(), p)))
            .or_else(|| {
                self.ended_screens
                    .iter()
                    .find_map(|((k, _), screen)| (k == key).then_some(screen))
            })
            .cloned()
    }

    pub fn retain_ended_screens(&mut self, bindings: &HashSet<sessions::Key>) {
        self.ended_screens
            .retain(|(key, _), _| bindings.contains(key));
    }

    /// Subscribes exactly these panes: new ones get a fresh screen, others
    /// are unsubscribed and their screens dropped.
    pub fn watch(&mut self, panes: &HashSet<u32>) {
        if !self.open() {
            return;
        }
        let gone: Vec<u32> = self.subscribed.difference(panes).copied().collect();
        for p in gone {
            self.subscribed.remove(&p);
            self.screens.lock().remove(&p);
            if self.claimed.remove(&p).is_some() {
                self.send(Up::Release(p));
            }
            self.send(Up::Unsubscribe(p));
        }
        for &p in panes {
            if self.subscribed.insert(p) {
                let (cols, rows) = self.pane_grid(p).unwrap_or((80, 24));
                self.screens.lock().insert(
                    p,
                    Arc::new(Mutex::new(Screen::new(cols as usize, rows as usize))),
                );
                self.send(Up::Subscribe(p));
            }
        }
    }

    /// The claims refused because their server did not answer, of the
    /// sessions that `list` says it answers for again. Only these are made
    /// anew: one that was taken has been, and whoever sized the window since
    /// keeps it. Older refusals of a server just found silent are dropped,
    /// as they had another cause.
    fn claims_to_repeat(&mut self, list: &[Session]) -> Vec<(u32, Claimed)> {
        let mut again = vec![];
        for s in list {
            let old = self.sessions.iter().find(|old| old.id == s.id);
            let was_silent = old.is_some_and(|old| old.silent);
            if s.silent == was_silent {
                continue;
            }
            for pane in &s.panes {
                let Some(claimed) = self.claimed.get_mut(&pane.id) else {
                    continue;
                };
                if s.silent {
                    claimed.refused = claimed.refused.filter(|at| at.elapsed() < LOST_WITHIN);
                } else if claimed.refused.is_some() && s.seat != Some(SizingPane::Other) {
                    again.push((pane.id, *claimed));
                }
            }
        }
        again
    }

    fn pane_grid(&self, pane: u32) -> Option<(u16, u16)> {
        self.sessions
            .iter()
            .flat_map(|s| &s.panes)
            .find(|p| p.id == pane)
            .map(|p| (p.cols, p.rows))
    }

    pub fn session_of_pane(&self, pane: u32) -> Option<&Session> {
        self.sessions
            .iter()
            .find(|s| s.panes.iter().any(|p| p.id == pane))
    }

    /// Sends a pane's program what was typed, or what the pointer did. That
    /// sizes nothing: a click or typing in a window also calls
    /// [`Self::retake`].
    pub fn input(&mut self, pane: u32, bytes: &[u8]) {
        self.send(Up::Input(pane, bytes.to_vec()));
    }

    /// Only the pane knows if its program enabled bracketed paste before
    /// the node attached. Keep the text whole in the stream of keys.
    pub fn paste(&mut self, pane: u32, text: String) {
        self.send(Up::Paste(pane, text));
    }

    /// Claims the pane's grid again when another client sizes it now, at
    /// most once a [`RETAKE_EVERY`] while tmux catches up.
    pub fn retake(&mut self, pane: u32) {
        let Some(c) = self.claimed.get(&pane).copied() else {
            return;
        };
        let shown = self.screen(pane).map(|s| {
            let s = s.lock();
            (s.cols, s.rows)
        });
        if shown.is_some_and(|g| g != (c.cols as usize, c.rows as usize))
            && c.at.elapsed() >= RETAKE_EVERY
        {
            self.claimed.remove(&pane);
            self.claim(pane, c.cols, c.rows);
        }
    }

    /// Claims the seat at this grid, or follows the grid while holding it.
    /// Sends nothing if this app last claimed it at this grid.
    pub fn claim(&mut self, pane: u32, cols: u16, rows: u16) {
        if !self.open()
            || self
                .claimed
                .get(&pane)
                .is_some_and(|c| (c.cols, c.rows) == (cols, rows))
        {
            return;
        }
        let at = Instant::now();
        let claimed = Claimed {
            cols,
            rows,
            at,
            refused: None,
        };
        self.claimed.insert(pane, claimed);
        self.send(Up::Claim(pane, cols, rows));
    }

    /// The grid this app last claimed for the pane, and when.
    pub fn claimed(&self, pane: u32) -> Option<Claimed> {
        self.claimed.get(&pane).copied()
    }

    /// This app sized the pane when the last link went, or there was none.
    pub fn sized_before(&self, pane: u32) -> bool {
        let before = self.sized_before.as_ref();
        before.is_none_or(|panes| panes.contains(&pane))
    }

    /// Whether this app holds the pane's seat: it claimed it, or the node
    /// says so (a list sent before our claim arrived may have said not).
    pub fn holds(&self, pane: u32) -> bool {
        self.claimed.contains_key(&pane) || self.has_seat(pane)
    }

    /// The node's last list says this app sizes the pane.
    fn has_seat(&self, pane: u32) -> bool {
        self.session_of_pane(pane)
            .is_some_and(|s| s.seat == Some(SizingPane::Mine))
    }

    pub fn release(&mut self, pane: u32) {
        let held = self.holds(pane);
        self.claimed.remove(&pane);
        if held {
            self.send(Up::Release(pane));
        }
    }

    /// Sends text as one paste, Enter after if asked; with `ready`, once the
    /// just-launched pane is ready for it (#242). Text longer than `above`
    /// bytes reaches the pane as a file the node writes, its path pasted.
    /// Refused if it is too long or there is no connection.
    pub fn paste_to(
        &mut self,
        pane: u32,
        text: &str,
        enter: bool,
        ready: bool,
        above: u32,
    ) -> Result<u32, String> {
        if text.len() > MAX_SEND {
            return Err(format!(
                "At most {} MiB can be sent at once.",
                MAX_SEND >> 20
            ));
        }
        if !self.open() {
            return Err("Not connected.".into());
        }
        let id = self.request(Request::Send);
        self.send(Up::Send {
            pane,
            id,
            enter,
            ready,
            above: Some(above),
            text: text.to_string(),
        });
        Ok(id)
    }

    pub fn launch(&mut self, launch: Launch, brief: Option<String>) -> Option<u32> {
        let id = self.act(|id| Action::Launch { id, launch, brief })?;
        Some(id)
    }

    /// Tells the node the user looked at this session while it showed
    /// the event heard at `at`.
    pub fn seen(&mut self, session_id: &str, at: u64) {
        if self.open() {
            self.actions.push(Action::Seen {
                session: session_id.to_string(),
                at,
            });
        }
    }

    pub fn copy(
        &mut self,
        session_id: &str,
        install_completion_hooks: bool,
        size: Option<(u16, u16)>,
    ) -> Option<u32> {
        let session = session_id.to_string();
        self.act(|id| Action::Copy {
            id,
            session,
            install_completion_hooks,
            size,
        })
    }

    /// Ends the session `s`, and none that has its id by then.
    pub fn delete(&mut self, s: &Session) -> Option<u32> {
        let (session, created) = (s.id.clone(), s.created);
        self.act(|id| Action::Delete {
            id,
            session,
            created,
        })
    }

    pub fn rename(&mut self, held: &HeldBy, name: &str) -> Option<u32> {
        let (session, created, name) = (held.id.clone(), held.created, name.to_string());
        self.act(|id| Action::Rename {
            id,
            session,
            created,
            name,
        })
    }

    pub fn mouse(&mut self, on: bool) -> Option<u32> {
        self.act(|id| Action::Mouse { id, on })
    }

    /// Queues an action under a new id; `None` while the node is away.
    fn act(&mut self, action: impl FnOnce(u32) -> Action) -> Option<u32> {
        if !self.open() {
            return None;
        }
        let id = next_request();
        self.actions.push(action(id));
        Some(id)
    }

    pub fn history(&mut self, pane: u32) -> Option<u32> {
        if !self.open() {
            return None;
        }
        let id = self.request(Request::History);
        self.send(Up::History { pane, id });
        Some(id)
    }

    /// The overview stopped: its thumbnails go.
    pub fn overview_off(&mut self) {
        self.thumbs.clear();
    }

    /// Starts a search (an empty query stops the one running).
    pub fn search(&mut self, query: &str) {
        let id = next_request();
        self.send(Up::Search {
            id,
            query: query.trim().to_string(),
        });
        self.search = (!query.trim().is_empty()).then(|| Search {
            id,
            ..Default::default()
        });
    }
}

/// The network thread's half: screen and output frames go straight into
/// the pane's terminal. Wakes the UI only for the first change since it
/// last painted.
pub fn feed(screens: &Screens, d: &Down) -> bool {
    let (pane, bytes, grid) = match d {
        Down::Screen {
            pane,
            cols,
            rows,
            bytes,
        } => (*pane, bytes, Some((*cols as usize, *rows as usize))),
        Down::Output { pane, bytes } => (*pane, bytes, None),
        _ => return false,
    };
    let Some(screen) = screens.lock().get(&pane).cloned() else {
        return false;
    };
    let mut s = screen.lock();
    if let Some((cols, rows)) = grid {
        s.reset(cols, rows);
    }
    s.feed(bytes);
    let woke = !s.dirty;
    s.dirty = true;
    woke
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ended_session_keeps_its_last_watched_frame_until_unbound_or_restarted() {
        let mut client = Remote::new("node", Screens::default());
        client.opened();
        let session = Session {
            node: "node".into(),
            id: "$1".into(),
            name: "agent".into(),
            panes: vec![ahjo_terminals_contract::Pane {
                id: 7,
                cols: 80,
                rows: 24,
                ..Default::default()
            }],
            ..Default::default()
        };
        let key = sessions::Key::of(&session);
        client.sessions.push(session.clone());
        let last = Arc::new(Mutex::new(Screen::new(80, 24)));
        client.screens.lock().insert(7, last.clone());
        client.subscribed.insert(7);

        client.frame(Down::PaneGone(7));
        // A stale session list can make watch subscribe again before the
        // session disappears, replacing the live screen with an empty one.
        client.watch(&HashSet::from([7]));
        client.frame(Down::PaneGone(7));
        client.frame(Down::Sessions(vec![]));
        assert!(Arc::ptr_eq(
            &client.ended_screen(&key, Some(7)).unwrap(),
            &last
        ));
        client.retain_ended_screens(&HashSet::from([key.clone()]));
        assert!(client.ended_screen(&key, None).is_some());

        let restarted = Session {
            id: "$2".into(),
            ..session.clone()
        };
        client.frame(Down::Sessions(vec![restarted]));
        assert!(client.ended_screen(&key, None).is_none());

        // Session lists can also arrive before PaneGone.
        let second = Arc::new(Mutex::new(Screen::new(80, 24)));
        client.screens.lock().insert(7, second.clone());
        client.frame(Down::Sessions(vec![]));
        assert!(Arc::ptr_eq(
            &client.ended_screen(&key, Some(7)).unwrap(),
            &second
        ));
        client.retain_ended_screens(&HashSet::new());
        assert!(client.ended_screen(&key, None).is_none());

        client.frame(Down::Sessions(vec![session.clone()]));
        client.frame(Down::PaneGone(7));
        let changed_pane = Session {
            panes: vec![ahjo_terminals_contract::Pane {
                id: 8,
                cols: 80,
                rows: 24,
                ..Default::default()
            }],
            ..session
        };
        client.frame(Down::Sessions(vec![changed_pane]));
        assert!(client.ended_screen(&key, None).is_none());
    }

    /// A match stays with the session it was found in: through a rename and
    /// beside a session grouped with it, which lists the same pane, and ends
    /// for good once its pane is gone (ahjo-p678): with the last session that
    /// held it, or with the tmux it was in, whose numbers the next one gives
    /// out again (ahjo-ziox).
    #[test]
    fn a_match_follows_its_own_session() {
        let made = |id: &str, name: &str, created: Option<i64>| Session {
            id: id.into(),
            name: name.into(),
            created,
            panes: vec![ahjo_terminals_contract::Pane {
                id: 7,
                ..Default::default()
            }],
            ..Default::default()
        };
        let session = |id: &str, name: &str| made(id, name, Some(100));
        let new = Match {
            node: "node".into(),
            pane: 7,
            line: 0,
            context: Default::default(),
            of: None,
            beside: vec![],
            ended: false,
        };
        let name = |found: &Match| found.of.as_ref().unwrap().name.clone();
        let mut found = new.clone();
        found.follow(&[session("$2", "agent")]);
        found.follow(&[session("$10", "grouped"), session("$2", "renamed")]);
        assert_eq!(name(&found), "renamed");
        assert!(!found.ended);
        let mut grouped = found.clone();
        found.follow(&[session("$3", "renamed")]);
        assert!(found.ended);
        found.follow(&[session("$2", "renamed")]);
        assert!(found.ended, "for good");

        // Its own session is gone, the pane is not.
        grouped.follow(&[session("$10", "grouped")]);
        assert!(!grouped.ended);
        assert_eq!(name(&grouped), "grouped");

        // The first list after the link was away: the same tmux, or another.
        let mut found = new.clone();
        found.follow(&[session("$2", "agent")]);
        found.follow(&[session("$2", "agent")]);
        assert!(!found.ended, "a plain reconnect ends nothing");
        let unread = made("$2", "other", None);
        found.follow(std::slice::from_ref(&unread));
        assert!(!found.ended, "not known yet");
        assert_eq!(name(&found), "agent");
        assert_eq!(found.of.as_ref().unwrap().is(&unread), None);
        found.follow(&[made("$2", "other", Some(200))]);
        assert!(found.ended);
        assert_eq!(name(&found), "agent");

        // A node that never says goes by the number.
        let mut found = new;
        found.follow(&[made("$2", "agent", None)]);
        found.follow(&[made("$2", "renamed", None)]);
        assert!(!found.ended);
        assert_eq!(name(&found), "renamed");
    }

    #[test]
    fn frames_feed_only_watched_panes_and_wake_once() {
        let screens: Screens = Default::default();
        screens
            .lock()
            .insert(3, Arc::new(Mutex::new(Screen::new(10, 2))));
        let screen = Down::Screen {
            pane: 3,
            cols: 20,
            rows: 5,
            bytes: b"hi".to_vec(),
        };
        assert!(feed(&screens, &screen));
        assert!(
            !feed(
                &screens,
                &Down::Output {
                    pane: 3,
                    bytes: b"!".to_vec()
                }
            ),
            "one wake until painted"
        );
        assert!(!feed(
            &screens,
            &Down::Output {
                pane: 4,
                bytes: b"x".to_vec()
            }
        ));
        let s = screens.lock().get(&3).cloned().unwrap();
        let s = s.lock();
        assert_eq!((s.cols, s.rows), (20, 5));
    }

    fn claims(client: &mut Remote) -> Vec<Up> {
        client
            .out
            .drain(..)
            .filter_map(|f| ahjo_terminals_contract::decode_up(&f).ok())
            .filter(|up| matches!(up, Up::Claim(..)))
            .collect()
    }

    /// A session whose window another client has at 91x23, as the node lists
    /// it.
    fn listed(client: &mut Remote, silent: bool, seat: Option<SizingPane>) {
        let session = Session {
            id: "$1".into(),
            name: "a".into(),
            silent,
            seat,
            panes: vec![ahjo_terminals_contract::Pane {
                id: 7,
                cols: 91,
                rows: 23,
                ..Default::default()
            }],
            ..Default::default()
        };
        client.frame(Down::Sessions(vec![session]));
    }

    fn refuse(client: &mut Remote) {
        let reason = "the terminal's server did not answer".to_owned();
        client.frame(Down::ClaimRefused { pane: 7, reason });
    }

    /// A claim refused as its server stopped answering is made once more
    /// when it answers, whether refused before the app knew or after.
    #[test]
    fn a_lost_claim_is_made_once_more_when_the_server_answers() {
        for is_known in [false, true] {
            let mut client = Remote::new("node", Screens::default());
            client.opened();
            listed(&mut client, false, None);
            client.claim(7, 100, 30);
            assert_eq!(claims(&mut client).len(), 1);
            if is_known {
                listed(&mut client, true, None);
                refuse(&mut client);
            } else {
                refuse(&mut client);
                listed(&mut client, true, None);
            }
            assert!(claims(&mut client).is_empty(), "not while it is silent");
            listed(&mut client, false, None);
            assert_eq!(claims(&mut client), vec![Up::Claim(7, 100, 30)]);

            listed(&mut client, true, None);
            listed(&mut client, false, None);
            assert!(claims(&mut client).is_empty(), "it was taken this time");
        }
    }

    /// A claim that was taken is not made again: another client may size the
    /// window since, which our seat does not tell of. Nor is one refused
    /// long before, for another reason.
    #[test]
    fn a_server_that_answers_again_takes_no_size_from_another_client() {
        let mut client = Remote::new("node", Screens::default());
        client.opened();
        let mine = Some(SizingPane::Mine);
        listed(&mut client, false, mine);
        client.claim(7, 100, 30);
        assert_eq!(claims(&mut client).len(), 1);
        listed(&mut client, true, mine);
        listed(&mut client, false, mine);
        client.claim(7, 100, 30);
        assert!(claims(&mut client).is_empty());

        refuse(&mut client);
        client.claimed.get_mut(&7).unwrap().refused = Instant::now().checked_sub(LOST_WITHIN);
        listed(&mut client, true, mine);
        listed(&mut client, false, mine);
        assert!(claims(&mut client).is_empty());
    }

    /// A pane is sized by whoever was used last: the same grid is claimed
    /// once, using it takes the pane back once another client has resized
    /// it, and not again while that claim is on its way. Input alone, as
    /// from the wheel or from Peek, takes nothing.
    #[test]
    fn using_a_pane_takes_it_back_from_another_client() {
        let mut client = Remote::new("node", Screens::default());
        client.opened();
        let screen = Arc::new(Mutex::new(Screen::new(100, 30)));
        client.screens.lock().insert(7, screen.clone());

        client.claim(7, 100, 30);
        client.claim(7, 100, 30);
        assert_eq!(claims(&mut client), vec![Up::Claim(7, 100, 30)]);

        // Using it while the pane shows our grid claims nothing.
        client.retake(7);
        assert!(claims(&mut client).is_empty());

        // Another client was used and the pane took its size.
        *screen.lock() = Screen::new(120, 40);
        client.retake(7);
        assert!(claims(&mut client).is_empty(), "the claim just went");
        client.claimed.get_mut(&7).unwrap().at -= RETAKE_EVERY;
        client.input(7, b"a");
        assert!(claims(&mut client).is_empty(), "input alone");
        client.retake(7);
        assert_eq!(claims(&mut client), vec![Up::Claim(7, 100, 30)]);
        client.retake(7);
        assert!(claims(&mut client).is_empty(), "once a second at most");
    }

    /// Two apps claimed the pane, the second one last. Their node starts
    /// again, and only that one is said to have sized it before.
    #[test]
    fn of_two_apps_that_lose_the_link_the_last_to_size_it_did() {
        let list = |seat, foreign| {
            Down::Sessions(vec![Session {
                id: "$1".into(),
                name: "agent".into(),
                panes: vec![ahjo_terminals_contract::Pane {
                    id: 7,
                    ..Default::default()
                }],
                seat,
                foreign,
                ..Default::default()
            }])
        };
        let sized_before = |seat| {
            let mut app = Remote::new("node", Screens::default());
            app.opened();
            app.frame(list(None, Some(0)));
            app.claim(7, 100, 30);
            app.frame(list(Some(seat), Some(0)));
            app.closed();
            app.opened();
            app.frame(list(None, Some(0)));
            app.sized_before(7)
        };
        assert!(!sized_before(SizingPane::Other));
        assert!(sized_before(SizingPane::Mine));
    }
}
