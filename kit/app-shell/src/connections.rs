//! What the node this app talks to is connected to: its connections to
//! other products' servers, which it keeps itself
//! (`ahjo_core::connection`). `ahjo install` connects without asking, so
//! each connection is said here once, with an Undo; Settings has the
//! switches.

use ahjo_app_kit::connection::{ConnectionEdit, ConnectionList, ConnectionListed, title};
use ahjo_app_kit::frame::Status;
use ahjo_app_kit::{Error, Host, Hub};
use ahjo_core::NodeId;
use gpui::{Context, Entity, Subscription};
use std::time::SystemTime;

/// The connections of the node here.
pub struct Connections {
    hub: Entity<Hub>,
    host: Host,
    /// The node they are of, once it has said hello, and as it last listed
    /// them.
    node: NodeId,
    pub listed: Option<Result<Vec<ConnectionListed>, Error>>,
    /// Which read is the newest: an older one says what was.
    reads: u64,
    /// A switch is on its way: what the node says until then is not taken,
    /// and what the user switches meanwhile goes after it, in order.
    is_changing: bool,
    next: Vec<ConnectionEdit>,
    /// The notice on screen, by when it was said, and what it tells of.
    telling: Option<(SystemTime, String)>,
    _frame: Subscription,
}

impl Connections {
    pub fn new(hub: Entity<Hub>, host: Host, cx: &mut Context<Self>) -> Self {
        let frame = hub.read(cx).frame.clone();
        Self {
            hub,
            host,
            node: NodeId::default(),
            listed: None,
            reads: 0,
            is_changing: false,
            next: vec![],
            telling: None,
            _frame: cx.observe(&frame, |c, _, cx| c.tell(cx)),
        }
    }

    /// Asks the node here what it is connected to.
    pub fn read(&mut self, cx: &mut Context<Self>) {
        let Some(here) = self.hub.read(cx).fleet.here_id().map(NodeId::from) else {
            return;
        };
        if here != self.node {
            // Another node's connections, and what was asked of it, are its own.
            (self.node, self.listed) = (here, None);
            (self.is_changing, self.telling) = (false, None);
            self.next.clear();
        }
        if self.is_changing {
            return;
        }
        self.reads += 1;
        let read = self.reads;
        let asked = self.host.call(self.node.clone(), ConnectionList {}, cx);
        cx.spawn(async move |this, cx| {
            let got = asked.await.map(|answer| answer.connections);
            let _ = this.update(cx, |c, cx| {
                if c.reads == read {
                    c.listed = Some(got);
                    c.tell(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Turns a connection on or off, at the node.
    pub fn set(&mut self, change: ConnectionEdit, cx: &mut Context<Self>) {
        // The user's own doing is no news.
        self.keep_told(self.key(&change.product, &change.instance), cx);
        // A read under way says what was.
        self.reads += 1;
        if let Some(Ok(rows)) = &mut self.listed
            && let Some(row) = rows.iter_mut().find(|row| row.product == change.product)
        {
            (row.on, row.working, row.why) = (change.on, false, None);
        }
        self.next.retain(|next| next.product != change.product);
        self.next.push(change);
        self.send(cx);
        cx.notify();
    }

    /// Sends the first switch that waits, unless one is on its way; when
    /// none is left, asks how things stand.
    fn send(&mut self, cx: &mut Context<Self>) {
        if self.is_changing {
            return;
        }
        if self.next.is_empty() {
            return self.read(cx);
        }
        let change = self.next.remove(0);
        self.is_changing = true;
        let node = self.node.clone();
        let asked = self.host.call(node.clone(), change.clone(), cx);
        cx.spawn(async move |this, cx| {
            let done = asked.await;
            let _ = this.update(cx, |c, cx| {
                if let Err(e) = done {
                    let name = title(&change.product, Some(&change.instance));
                    let on = if change.on { "on" } else { "off" };
                    let words = format!("{name} was not turned {on}: {}", e.message);
                    c.host.report(Status::failure(words), cx);
                }
                if c.node == node {
                    c.is_changing = false;
                    c.send(cx);
                }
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
        if let Some((_, key)) = self.telling.take_if(|(at, _)| shown != Some(*at)) {
            // It stood its time or was closed; else other words came.
            if shown.is_none() {
                self.keep_told(key, cx);
            }
        }
        if shown.is_some() {
            return;
        }
        let Some((key, undo)) = self.news(cx) else {
            return;
        };
        let name = title(&undo.product, Some(&undo.instance));
        let words = format!("{name} found and connected. You can turn it off in Settings.");
        let me = cx.weak_entity();
        let status = Status::new(words).action("Undo", move |_, cx| {
            let undo = undo.clone();
            let _ = me.update(cx, |c, cx| c.undo(undo, cx));
        });
        self.telling = Some((status.at, key));
        frame.update(cx, |f, cx| f.report(status, cx));
    }

    /// The first connection to tell of: what names it in the settings, and
    /// what undoes it.
    fn news(&self, cx: &Context<Self>) -> Option<(String, ConnectionEdit)> {
        let told = &self.hub.read(cx).settings.told;
        let rows = self.listed.as_ref()?.as_ref().ok()?;
        rows.iter()
            .filter(|row| row.on && row.working)
            .find_map(|row| {
                let instance = row.instance.clone()?;
                let key = self.key(&row.product, &instance);
                (!told.contains(&key)).then(|| {
                    let product = row.product.clone();
                    let off = ConnectionEdit {
                        product,
                        instance,
                        on: false,
                    };
                    (key, off)
                })
            })
    }

    fn undo(&mut self, off: ConnectionEdit, cx: &mut Context<Self>) {
        // Taken back only once it counts as told: the free line asks for news.
        let telling = self.telling.take();
        self.set(off, cx);
        if let Some((at, _)) = telling {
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

    /// A connection as the settings name it among those told of.
    fn key(&self, product: &str, instance: &str) -> String {
        format!("{} {product}/{instance}", self.node)
    }
}
