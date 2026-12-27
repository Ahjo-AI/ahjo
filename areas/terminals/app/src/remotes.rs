//! Every node the page hears from, each a [`Remote`]: the sessions it
//! lists, its panes' screens, and what was asked of it. Pane ids are only
//! unique on one node, so everything here is addressed by (node, pane).
//! The app's link decides which nodes there are; the page hears each one
//! open, go and leave through [`Page::link`](ahjo_app_kit::Page::link).
//!
//! Screens are fed on the network thread by the page's tap, so a busy pane
//! never waits on the UI; the tap wakes the page once per paint. A history
//! goes on to the page, and the tap marks its place in the pane's output.

use crate::remote::{Match, Notice, Remote, Screens, SharedScreen, feed};
use crate::store::sessions::{self, HeldBy, Key, Lost};
use crate::store::workspace::{Binding, LinkState, TileState, tile_state};
use ahjo_app_kit::link::socket::Tap;
use ahjo_terminals_contract::{
    HISTORY, Launch, OUTPUT, SCREEN, Session, decode_down, history_place,
};
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Each node's screens, by node: the page's half and the tap's.
type Fed = Arc<Mutex<HashMap<String, Screens>>>;

#[derive(Default)]
pub struct Remotes {
    /// The first node first, then the others as they came.
    list: Vec<Remote>,
    /// The first node, as the app last named it.
    here: Option<String>,
    fed: Fed,
    /// Every session every node listed last, first node first.
    pub all: Vec<Session>,
}

impl Remotes {
    /// The tap that feeds every node's screens: `wake` hears the first
    /// change since the page last painted.
    pub fn tap(&self, wake: async_channel::Sender<()>) -> Tap {
        let fed = self.fed.clone();
        Arc::new(move |node: &str, kind: u8, body: &[u8]| {
            if kind == HISTORY {
                if let Some((id, pane)) = history_place(body) {
                    let screens = fed.lock().get(node).cloned();
                    let screen = screens.and_then(|s| s.lock().get(&pane).cloned());
                    if let Some(screen) = screen {
                        screen.lock().mark_history(id);
                    }
                }
                return false;
            }
            if kind != SCREEN && kind != OUTPUT {
                return false;
            }
            let Some(down) = decode_down(kind, body) else {
                return true;
            };
            let screens = fed.lock().get(node).cloned();
            if let Some(screens) = screens
                && feed(&screens, &down)
            {
                let _ = wake.try_send(());
            }
            true
        })
    }

    /// The first node, once the app has reached it.
    pub fn here_id(&self) -> Option<&str> {
        self.here.as_deref()
    }

    /// The node something new starts on: the first that answers, else the
    /// first one.
    pub fn first(&self) -> Option<&str> {
        let answering = self.list.iter().find(|c| c.state == LinkState::Open);
        answering.map(|c| c.node.as_str()).or(self.here_id())
    }

    pub fn clients(&self) -> &[Remote] {
        &self.list
    }

    pub fn get(&self, node: &str) -> Option<&Remote> {
        self.list.iter().find(|c| c.node == node)
    }

    pub fn get_mut(&mut self, node: &str) -> Option<&mut Remote> {
        self.list.iter_mut().find(|c| c.node == node)
    }

    /// The link to `node` changed: open, gone for now, or no longer
    /// followed (`None`). `first` is the first node, which leads.
    pub fn link(
        &mut self,
        node: &str,
        state: Option<LinkState>,
        first: Option<&str>,
    ) -> Vec<Notice> {
        let notices = match state {
            None => {
                self.fed.lock().remove(node);
                // Another was chosen, and has not said which it is yet.
                self.here.take_if(|here| here == node);
                let mut gone = vec![];
                if let Some(i) = self.list.iter().position(|c| c.node == node) {
                    gone = self.list.remove(i).closed();
                }
                gone
            }
            Some(state) => {
                if self.get(node).is_none() {
                    let screens = Screens::default();
                    self.fed.lock().insert(node.to_string(), screens.clone());
                    self.list.push(Remote::new(node, screens));
                }
                let c = self.get_mut(node).expect("just made");
                c.state = state;
                match state {
                    LinkState::Open => {
                        c.opened();
                        vec![]
                    }
                    _ => c.closed(),
                }
            }
        };
        if first.is_some() {
            self.here = first.map(str::to_string);
        }
        if let Some(first) = first
            && let Some(i) = self.list.iter().position(|c| c.node == first)
        {
            let c = self.list.remove(i);
            self.list.insert(0, c);
        }
        self.collect();
        notices
    }

    /// A frame from `node`, already decoded.
    pub fn frame(&mut self, node: &str, down: ahjo_terminals_contract::Down) -> Vec<Notice> {
        let Some(c) = self.get_mut(node) else {
            return vec![];
        };
        let notices = c.frame(down);
        self.collect();
        notices
    }

    /// Every frame waiting for its node, by node, in order.
    /// Each node's session actions, to call as commands, in order.
    pub fn actions(&mut self) -> Vec<(String, crate::remote::Action)> {
        self.list
            .iter_mut()
            .flat_map(|c| {
                let node = c.node.clone();
                std::mem::take(&mut c.actions)
                    .into_iter()
                    .map(move |a| (node.clone(), a))
            })
            .collect()
    }

    pub fn outbox(&mut self) -> Vec<(String, Vec<Vec<u8>>)> {
        self.list
            .iter_mut()
            .filter(|c| !c.out.is_empty())
            .map(|c| (c.node.clone(), std::mem::take(&mut c.out)))
            .collect()
    }

    fn collect(&mut self) {
        self.all = self
            .list
            .iter()
            .flat_map(|c| c.sessions.iter().cloned())
            .collect();
    }

    pub fn session(&self, key: &Key) -> Option<&Session> {
        sessions::find(&self.all, key)
    }

    /// The session of `node` that was `held`, whatever its name is now.
    pub fn held(&self, node: &str, held: &HeldBy) -> Option<&Session> {
        let mut all = self.all.iter();
        all.find(|s| s.node == node && held.is(s) != Some(false))
    }

    /// The session of `node` that was `held`, for what must not reach
    /// another: only one known to be it.
    pub fn surely(&self, node: &str, held: &HeldBy) -> Result<&Session, Lost> {
        let s = self.held(node, held).ok_or(Lost::Gone)?;
        held.is(s).map(|_| s).ok_or(Lost::Unsure)
    }

    /// What a window bound to this session shows.
    pub fn tile<'a>(&'a self, binding: Option<&'a Binding>) -> TileState<'a> {
        let node = binding.and_then(|b| self.get(&b.key.node));
        tile_state(binding, node.map(|c| (&c.sessions[..], c.state, c.known)))
    }

    pub fn screen(&self, node: &str, pane: u32) -> Option<SharedScreen> {
        self.get(node)?.screen(pane)
    }

    pub fn ended_screen(&self, key: &Key, pane: Option<u32>) -> Option<SharedScreen> {
        self.get(&key.node)?.ended_screen(key, pane)
    }

    pub fn retain_ended_screens(&mut self, bindings: &HashSet<Key>) {
        for client in &mut self.list {
            client.retain_ended_screens(bindings);
        }
    }

    pub fn input(&mut self, node: &str, pane: u32, bytes: &[u8]) {
        if let Some(c) = self.get_mut(node) {
            c.input(pane, bytes);
        }
    }

    pub fn holds(&self, node: &str, pane: u32) -> bool {
        self.get(node).is_some_and(|c| c.holds(pane))
    }

    pub fn claim(&mut self, node: &str, pane: u32, cols: u16, rows: u16) {
        if let Some(c) = self.get_mut(node) {
            c.claim(pane, cols, rows);
        }
    }

    pub fn release(&mut self, node: &str, pane: u32) {
        if let Some(c) = self.get_mut(node) {
            c.release(pane);
        }
    }

    /// The grid this app last claimed for the pane, and when.
    pub fn claimed(&self, node: &str, pane: u32) -> Option<crate::remote::Claimed> {
        self.get(node)?.claimed(pane)
    }

    /// Claims the pane again if another client sizes it now.
    pub fn retake(&mut self, node: &str, pane: u32) {
        if let Some(c) = self.get_mut(node) {
            c.retake(pane);
        }
    }

    pub fn history(&mut self, node: &str, pane: u32) -> Option<u32> {
        self.get_mut(node)?.history(pane)
    }

    pub fn paste_to(
        &mut self,
        node: &str,
        pane: u32,
        text: &str,
        enter: bool,
        ready: bool,
        above: u32,
    ) -> Result<u32, String> {
        match self.get_mut(node) {
            Some(c) => c.paste_to(pane, text, enter, ready, above),
            None => Err("That device is away.".into()),
        }
    }

    pub fn delete(&mut self, node: &str, s: &Session) -> Option<u32> {
        self.get_mut(node)?.delete(s)
    }

    pub fn rename(&mut self, node: &str, session_id: &str, name: &str) -> Option<u32> {
        self.get_mut(node)?.rename(session_id, name)
    }

    /// Turns tmux's mouse mode on or off on every server a node follows.
    pub fn mouse(&mut self, node: &str, on: bool) -> Option<u32> {
        self.get_mut(node)?.mouse(on)
    }

    /// Tells a node the user looked at one of its sessions while it
    /// showed the event heard at `at`.
    pub fn seen(&mut self, s: &Session, at: u64) {
        let id = s.id.clone();
        if let Some(c) = self.get_mut(&s.node) {
            c.seen(&id, at);
        }
    }

    /// Launches on one node, with a brief for its agent if given; `None`
    /// when it is not reached now.
    pub fn launch_on(&mut self, node: &str, l: Launch, brief: Option<String>) -> Option<u32> {
        self.get_mut(node)?.launch(l, brief)
    }

    /// Copies a session on its node; `None` when it is not reached now.
    pub fn copy_on(
        &mut self,
        node: &str,
        session_id: &str,
        install_completion_hooks: bool,
        size: Option<(u16, u16)>,
    ) -> Option<u32> {
        self.get_mut(node)?
            .copy(session_id, install_completion_hooks, size)
    }

    /// Subscribes exactly these panes on each node.
    pub fn watch(&mut self, panes: &HashMap<String, HashSet<u32>>) {
        let none = HashSet::new();
        for c in &mut self.list {
            let node = c.node.clone();
            c.watch(panes.get(&node).unwrap_or(&none));
        }
    }

    /// The overview stopped: every node's thumbnails go.
    pub fn overview_off(&mut self) {
        for c in &mut self.list {
            c.overview_off();
        }
    }

    pub fn thumb(&self, node: &str, pane: u32) -> Option<&str> {
        Some(self.get(node)?.thumbs.get(&pane)?.text.as_str())
    }

    /// Searches every node that answers (an empty query stops them).
    pub fn search(&mut self, query: &str) {
        for c in &mut self.list {
            c.search(query);
        }
    }

    /// Every match so far, and, once every node has finished, the totals:
    /// matches, panes read, and whether any node stopped early.
    pub fn found(&self) -> Option<Found<'_>> {
        let searches: Vec<_> = self
            .list
            .iter()
            .filter(|c| c.state == LinkState::Open)
            .filter_map(|c| c.search.as_ref())
            .collect();
        if searches.is_empty() {
            return None;
        }
        let matches = searches.iter().flat_map(|s| &s.matches).collect();
        let done = searches.iter().try_fold((0, 0, false), |acc, s| {
            s.done.map(|(m, p, t)| (acc.0 + m, acc.1 + p, acc.2 || t))
        });
        Some((matches, done))
    }

    pub fn session_of_pane(&self, node: &str, pane: u32) -> Option<&Session> {
        self.get(node)?.session_of_pane(pane)
    }
}

/// Every match so far, and the totals once every node has finished:
/// matches, panes read, whether any node stopped early.
pub type Found<'a> = (Vec<&'a Match>, Option<(u32, u32, bool)>);

/// A pane, by the node it is on: pane ids are only unique on one node.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PaneAt {
    pub node: String,
    pub pane: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session started before the newly chosen node answered was meant
    /// for the old one (ahjo-ju9m).
    #[test]
    fn a_node_no_longer_followed_is_not_the_one_here() {
        let mut remotes = Remotes::default();
        remotes.link("wsl", Some(LinkState::Open), Some("wsl"));
        remotes.link("vps", Some(LinkState::Open), Some("wsl"));
        remotes.link("vps", None, Some("wsl"));
        remotes.link("wsl", Some(LinkState::Lost), None);
        assert_eq!(remotes.here_id(), Some("wsl"), "away, it is still here");
        remotes.link("wsl", None, None);
        assert_eq!(remotes.here_id(), None);
    }
}
