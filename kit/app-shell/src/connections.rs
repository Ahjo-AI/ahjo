//! What the node this app talks to is connected to: its connections to
//! other products' servers, which it keeps itself
//! (`ahjo_core::connection`). `ahjo install` connects without asking, so
//! each connection is said here once, with an Undo; Settings has the
//! switches.

use ahjo_app_kit::connection::{ConnectionEdit, ConnectionList, ConnectionListed, title};
use ahjo_app_kit::frame::Status;
use ahjo_app_kit::link::client::LinkState;
use ahjo_app_kit::{Error, Host, Hub};
use ahjo_core::NodeId;
use gpui::{App, Context, Entity, Subscription};
use std::collections::HashMap;
use std::time::SystemTime;

/// The connections of the nodes this app has talked to.
pub struct Connections {
    hub: Entity<Hub>,
    host: Host,
    nodes: HashMap<NodeId, Node>,
    /// The node last asked: another one here is asked too.
    asked: Option<NodeId>,
    /// The notice on screen, by when it was said, and what it tells of.
    telling: Option<(SystemTime, NodeId, String)>,
    _hub: [Subscription; 2],
}

/// One node's connections, and what is asked of it.
#[derive(Default)]
struct Node {
    listed: Option<Result<Vec<ConnectionListed>, Error>>,
    /// Which read is the newest: an older one says what was.
    reads: u64,
    /// A switch is on its way: what the node says until then is not taken,
    /// and what the user switches meanwhile goes after it, in order.
    is_changing: bool,
    next: Vec<ConnectionEdit>,
}

impl Connections {
    pub fn new(hub: Entity<Hub>, host: Host, cx: &mut Context<Self>) -> Self {
        let frame = hub.read(cx).frame.clone();
        let _hub = [
            cx.observe(&frame, |c, _, cx| c.tell(cx)),
            // Another node may become the one here without a link opening.
            cx.observe(&hub, |c, _, cx| {
                if c.here(cx) != c.asked {
                    c.read(cx);
                }
            }),
        ];
        Self {
            hub,
            host,
            nodes: HashMap::new(),
            asked: None,
            telling: None,
            _hub,
        }
    }

    /// The node here, while its link is open.
    fn here(&self, cx: &App) -> Option<NodeId> {
        let fleet = &self.hub.read(cx).fleet;
        let is_open = fleet.here().state == LinkState::Open;
        fleet.here_id().filter(|_| is_open).map(NodeId::from)
    }

    /// The node here and its connections, once it has said them.
    pub fn listed(&self, cx: &App) -> Option<(NodeId, &Result<Vec<ConnectionListed>, Error>)> {
        let here = self.here(cx)?;
        let listed = self.nodes.get(&here)?.listed.as_ref()?;
        Some((here, listed))
    }

    /// Asks the node here what it is connected to.
    pub fn read(&mut self, cx: &mut Context<Self>) {
        self.asked = self.here(cx);
        // A notice of another node's goes with it, to be said when it is back.
        if let Some((at, ..)) =
            (self.telling).take_if(|(_, node, _)| self.asked.as_ref() != Some(node))
        {
            self.host.withdraw(at, cx);
        }
        if let Some(here) = self.asked.clone() {
            self.read_from(here, cx);
        }
    }

    fn read_from(&mut self, id: NodeId, cx: &mut Context<Self>) {
        let node = self.nodes.entry(id.clone()).or_default();
        if node.is_changing {
            return;
        }
        node.reads += 1;
        let read = node.reads;
        let asked = self.host.call(id.clone(), ConnectionList {}, cx);
        cx.spawn(async move |this, cx| {
            let got = asked.await.map(|answer| answer.connections);
            let _ = this.update(cx, |c, cx| {
                let node = c.nodes.entry(id).or_default();
                if node.reads == read {
                    node.listed = Some(got);
                    c.tell(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Turns a connection of `id` on or off, there.
    pub fn set(&mut self, id: NodeId, change: ConnectionEdit, cx: &mut Context<Self>) {
        // The user's own doing is no news.
        self.keep_told(key(&id, &change.product, &change.instance), cx);
        let node = self.nodes.entry(id.clone()).or_default();
        // A read under way says what was.
        node.reads += 1;
        if let Some(Ok(rows)) = &mut node.listed
            && let Some(row) = rows.iter_mut().find(|row| row.product == change.product)
        {
            (row.on, row.working, row.why) = (change.on, false, None);
        }
        node.next.retain(|next| next.product != change.product);
        node.next.push(change);
        self.send(id, cx);
        cx.notify();
    }

    /// Sends the first switch that waits, unless one is on its way; when
    /// none is left, asks how things stand.
    fn send(&mut self, id: NodeId, cx: &mut Context<Self>) {
        let node = self.nodes.entry(id.clone()).or_default();
        if node.is_changing {
            return;
        }
        if node.next.is_empty() {
            return self.read_from(id, cx);
        }
        let change = node.next.remove(0);
        node.is_changing = true;
        let asked = self.host.call(id.clone(), change.clone(), cx);
        cx.spawn(async move |this, cx| {
            let done = asked.await;
            let _ = this.update(cx, |c, cx| {
                if let Err(e) = done {
                    let name = title(&change.product, Some(&change.instance));
                    let on = if change.on { "on" } else { "off" };
                    let words = format!("{name} was not turned {on}: {}", e.message);
                    c.host.report(Status::failure(words), cx);
                }
                c.nodes.entry(id.clone()).or_default().is_changing = false;
                c.send(id, cx);
            });
        })
        .detach();
    }

    /// Says a connection that works and that the user has not been told of,
    /// once, with an Undo: one at a time, and never over other words. Runs
    /// as the status line changes, so what waits is said when it is free,
    /// and one that other words covered is said again.
    fn tell(&mut self, cx: &mut Context<Self>) {
        let frame = self.hub.read(cx).frame.clone();
        let shown = frame.read(cx).status_shown().map(|said| said.at);
        if let Some((_, _, key)) = self.telling.take_if(|(at, ..)| shown != Some(*at)) {
            // It stood its time or was closed; else other words came.
            if shown.is_none() {
                self.keep_told(key, cx);
            }
        }
        if shown.is_some() {
            return;
        }
        let Some((node, key, undo)) = self.news(cx) else {
            return;
        };
        let name = title(&undo.product, Some(&undo.instance));
        let words = format!("{name} found and connected. You can turn it off in Settings.");
        let (me, from) = (cx.weak_entity(), node.clone());
        let status = Status::new(words).action("Undo", move |_, cx| {
            let (from, undo) = (from.clone(), undo.clone());
            let _ = me.update(cx, |c, cx| c.undo(from, undo, cx));
        });
        self.telling = Some((status.at, node, key));
        frame.update(cx, |f, cx| f.report(status, cx));
    }

    /// The first connection of the node here to tell of: the node, what
    /// names it in the settings, and what undoes it.
    fn news(&self, cx: &Context<Self>) -> Option<(NodeId, String, ConnectionEdit)> {
        let told = &self.hub.read(cx).settings.told;
        let (here, listed) = self.listed(cx)?;
        let rows = listed.as_ref().ok()?;
        rows.iter()
            .filter(|row| row.on && row.working)
            .find_map(|row| {
                let instance = row.instance.clone()?;
                let key = key(&here, &row.product, &instance);
                (!told.contains(&key)).then(|| {
                    let product = row.product.clone();
                    let off = ConnectionEdit {
                        product,
                        instance,
                        on: false,
                    };
                    (here.clone(), key, off)
                })
            })
    }

    fn undo(&mut self, from: NodeId, off: ConnectionEdit, cx: &mut Context<Self>) {
        // Taken back only once it counts as told: the free line asks for news.
        let telling = self.telling.take();
        self.set(from, off, cx);
        if let Some((at, ..)) = telling {
            self.host.withdraw(at, cx);
        }
    }

    /// Keeps that the user knows of a connection.
    fn keep_told(&mut self, key: String, cx: &mut Context<Self>) {
        self.hub.update(cx, |hub, cx| {
            if hub.settings.told.insert(key) {
                hub.save(cx);
            }
        });
    }
}

/// A connection as the settings name it among those told of.
fn key(node: &NodeId, product: &str, instance: &str) -> String {
    format!("{node} {product}/{instance}")
}
