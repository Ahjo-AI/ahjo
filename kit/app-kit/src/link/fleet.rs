//! Every node the app follows: one link to each address in the settings,
//! dialled directly. The nodes know nothing of one another; only the app
//! reaches them all. A node that stops answering keeps its client and is
//! dialled again by itself, and leaves the others as they are. Everything a
//! node has is addressed by (node, local id).

use super::client::{Client, LinkState, Notice};
use super::socket::{Event, Net, Tap};
use std::collections::HashSet;

/// A node to follow: where it is dialled, and the id it had when it last
/// answered there, so it is known by its name while it is away.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dial {
    pub address: String,
    pub node: Option<String>,
}

pub struct Fleet {
    net: Net,
    events: async_channel::Sender<Event>,
    /// One per address, in the settings' order; never empty.
    clients: Vec<Client>,
    /// Channels every node has on.
    channels: HashSet<u8>,
}

impl Fleet {
    pub fn new(net: Net, events: async_channel::Sender<Event>) -> Self {
        Self {
            clients: vec![Client::new(net.clone(), None)],
            net,
            events,
            channels: HashSet::new(),
        }
    }

    /// The first node followed, answering or not.
    pub fn here(&self) -> &Client {
        &self.clients[0]
    }

    /// The first node's id, once it is known.
    pub fn here_id(&self) -> Option<String> {
        Some(self.here().node()).filter(|n| !n.is_empty())
    }

    pub fn clients(&self) -> &[Client] {
        &self.clients
    }

    pub fn get(&self, node: &str) -> Option<&Client> {
        if node.is_empty() {
            return None;
        }
        self.clients.iter().find(|c| c.node() == node)
    }

    /// Follows the nodes at these addresses and no others. One already
    /// followed keeps its link; none given changes nothing.
    pub fn follow(&mut self, dials: &[Dial]) {
        if dials.is_empty() {
            return;
        }
        let mut before = std::mem::take(&mut self.clients);
        let same = before
            .iter()
            .map(|c| &c.base)
            .eq(dials.iter().map(|d| &d.address));
        for d in dials {
            if self.clients.iter().any(|c| c.base == d.address) {
                continue;
            }
            let c = match before.iter().position(|c| c.base == d.address) {
                Some(i) => before.remove(i),
                None => {
                    let mut c = Client::new(self.net.clone(), d.node.clone());
                    for &kind in &self.channels {
                        c.channel(kind, true);
                    }
                    c.connect(&d.address, self.events.clone());
                    c
                }
            };
            self.clients.push(c);
        }
        // The address a refused one was a second of may be gone now.
        if !same {
            self.dial_refused();
        }
    }

    /// Dial every link now instead of waiting out the backoff.
    pub fn redial(&mut self) {
        for c in &mut self.clients {
            c.redial();
        }
        self.dial_refused();
    }

    fn dial_refused(&mut self) {
        for c in self.clients.iter_mut().filter(|c| c.is_given_up()) {
            let base = c.base.clone();
            c.connect(&base, self.events.clone());
        }
    }

    /// Hands an event to the client whose link it came from. Notices come
    /// back with the node they are about.
    pub fn handle(&mut self, ev: Event) -> Vec<(String, Notice)> {
        let id = ev.link();
        let Some(at) = self.clients.iter().position(|c| c.link_id() == id) else {
            return vec![];
        };
        // Two addresses of one node would show everything it has twice.
        if let Event::Opened(_, hello) = &ev
            && let Some(other) = (self.clients.iter().enumerate())
                .find(|(i, c)| *i != at && c.state == LinkState::Open && c.node() == hello.node)
                .map(|(_, c)| c.base.clone())
        {
            let c = &mut self.clients[at];
            c.refuse(format!(
                "{} is the node already connected at {other}. Remove one of the two in Settings.",
                c.base
            ));
            return vec![];
        }
        // It moved here from an address where it answers no more.
        if let Event::Opened(_, hello) = &ev {
            for (i, c) in self.clients.iter_mut().enumerate() {
                if i != at && c.node() == hello.node {
                    c.forget();
                }
            }
        }
        let c = &mut self.clients[at];
        let was_open = c.state == LinkState::Open;
        let notices = c.handle(ev);
        let node = c.node();
        // Another address may be the one it answers at now.
        if was_open && c.state != LinkState::Open {
            self.dial_refused();
        }
        notices.into_iter().map(|n| (node.clone(), n)).collect()
    }

    /// Turns a channel on or off on every node, and on each node followed
    /// while it is on.
    pub fn channel(&mut self, kind: u8, on: bool) {
        if on {
            self.channels.insert(kind);
        } else {
            self.channels.remove(&kind);
        }
        for c in &mut self.clients {
            c.channel(kind, on);
        }
    }

    /// Hands every link's frames to `tap` first (see [`Tap`]).
    pub fn tap(&self, tap: Tap) {
        self.net.tap(tap);
    }

    /// Sends a frame to one node. False when it is not reached now.
    pub fn send(&self, node: &str, frame: Vec<u8>) -> bool {
        self.get(node).is_some_and(|c| c.send(frame))
    }
}

#[cfg(test)]
mod recovery;
