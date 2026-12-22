//! What the desks are connected to. A desk server keeps its answers in an
//! Ahjo Brain, and keeps that switch itself, so it is the same from every
//! machine; the sessions are reached through Ahjo Swarm, whose switch is
//! the app's own (`tell_session`). `ahjo install` connects without asking,
//! so each connection is said here once, with an Undo; Settings has the
//! switches.

use crate::app::DeskApp;
use crate::desk;
use ahjo_app_kit::Error;
use ahjo_app_kit::connection::{ConnectionEdit, ConnectionListed};
use ahjo_app_kit::frame::Status;
use gpui::Context;
use std::collections::BTreeSet;

/// Ahjo Swarm among the connections he has been told of.
pub const SWARM: &str = "swarm";

/// A desk server's connections, as it last said; none until it has.
#[derive(Default)]
pub struct Server {
    pub listed: Option<Result<Vec<ConnectionListed>, Error>>,
    /// Which read is the newest: an older one says what was.
    reads: u64,
    /// A switch is on its way: what the server says until then is not
    /// taken, and what he switches meanwhile goes after it, in order.
    is_changing: bool,
    next: Vec<ConnectionEdit>,
}

/// What the user calls a product and its instance: `Ahjo Brain`, or
/// `Ahjo Brain "studio"` for one that is not the main one.
pub fn title(product: &str, instance: Option<&str>) -> String {
    let name = match product {
        "brain" => "Ahjo Brain",
        other => other,
    };
    match instance {
        None | Some("main") => name.to_owned(),
        Some(instance) => format!("{name} \"{instance}\""),
    }
}

impl DeskApp {
    /// Asks every desk server what it is connected to.
    pub(crate) fn read_connections(&mut self, cx: &mut Context<Self>) {
        let servers: BTreeSet<String> = (self.desks.iter())
            .filter_map(|d| desk::server(&d.place.url).map(str::to_owned))
            .collect();
        self.connections
            .retain(|server, _| servers.contains(server));
        for server in servers {
            self.read_connections_at(server, cx);
        }
    }

    /// The same of desk `d`'s server, which has just answered.
    pub(crate) fn read_connections_of(&mut self, d: usize, cx: &mut Context<Self>) {
        if let Some(server) = desk::server(&self.desks[d].place.url) {
            self.read_connections_at(server.to_owned(), cx);
        }
    }

    fn read_connections_at(&mut self, server: String, cx: &mut Context<Self>) {
        let home = self.connections.entry(server.clone()).or_default();
        if home.is_changing {
            return;
        }
        home.reads += 1;
        let read = home.reads;
        cx.spawn(async move |this, cx| {
            let got = desk::off(desk::connections(server.clone())).await;
            let _ = this.update(cx, |app, cx| {
                if let Some(home) = app.connections.get_mut(&server)
                    && home.reads == read
                {
                    home.listed = Some(got);
                    app.tell_connections(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Turns a connection of the server at `server` on or off there.
    pub fn connect(&mut self, server: &str, change: ConnectionEdit, cx: &mut Context<Self>) {
        // His own doing is no news.
        let key = told(server, &change.product, &change.instance);
        self.keep_told(key, cx);
        let home = self.connections.entry(server.to_owned()).or_default();
        home.reads += 1;
        if let Some(Ok(rows)) = &mut home.listed
            && let Some(row) = rows.iter_mut().find(|row| row.product == change.product)
        {
            (row.on, row.working, row.why) = (change.on, false, None);
        }
        home.next.retain(|next| next.product != change.product);
        home.next.push(change);
        self.send_change(server.to_owned(), cx);
        cx.notify();
    }

    /// Sends the first switch that waits, unless one is on its way; when
    /// none is left, asks how things stand.
    fn send_change(&mut self, server: String, cx: &mut Context<Self>) {
        let Some(home) = self.connections.get_mut(&server) else {
            return;
        };
        if home.is_changing {
            return;
        }
        if home.next.is_empty() {
            return self.read_connections_at(server, cx);
        }
        let change = home.next.remove(0);
        home.is_changing = true;
        cx.spawn(async move |this, cx| {
            let done = desk::off(desk::connect(server.clone(), change.clone())).await;
            let _ = this.update(cx, |app, cx| {
                if let Err(e) = done {
                    let name = title(&change.product, Some(&change.instance));
                    let on = if change.on { "on" } else { "off" };
                    app.fail(format!("{name} was not turned {on}: {}", e.message), cx);
                }
                if let Some(home) = app.connections.get_mut(&server) {
                    home.is_changing = false;
                }
                app.send_change(server, cx);
            });
        })
        .detach();
    }

    /// Says a connection that works and that he has not been told of, once,
    /// with an Undo: one at a time, and never over other words. Runs as the
    /// status line changes, so what waits is said when it is free, and one
    /// that other words covered is said again.
    pub(crate) fn tell_connections(&mut self, cx: &mut Context<Self>) {
        let shown = self.frame.read(cx).status_shown().map(|said| said.at);
        if let Some((at, _)) = &self.telling
            && shown != Some(*at)
        {
            // It stood its time or he closed it; else other words came.
            let (_, key) = self.telling.take().expect("just seen");
            if shown.is_none() {
                self.keep_told(key, cx);
            }
        }
        if shown.is_some() {
            return;
        }
        let Some((key, name, undo)) = self.news() else {
            return;
        };
        let me = cx.weak_entity();
        let words = format!("{name} found and connected. You can turn it off in Settings.");
        let status = Status::new(words).action("Undo", move |_, cx| {
            let undo = undo.clone();
            let _ = me.update(cx, |app, cx| app.undo_connection(undo, cx));
        });
        self.telling = Some((status.at, key));
        self.frame.update(cx, |f, cx| f.report(status, cx));
    }

    /// The first connection to tell him of: what names it in `desk.json`,
    /// what he calls it, and what undoes it.
    fn news(&self) -> Option<(String, String, Undo)> {
        let is_news = |key: &str| !self.config.told.contains(key);
        for (server, home) in &self.connections {
            let Some(Ok(rows)) = &home.listed else {
                continue;
            };
            for row in rows.iter().filter(|row| row.on && row.working) {
                let Some(instance) = &row.instance else {
                    continue;
                };
                let key = told(server, &row.product, instance);
                if is_news(&key) {
                    let off = ConnectionEdit {
                        product: row.product.clone(),
                        instance: instance.clone(),
                        on: false,
                    };
                    let name = title(&row.product, Some(instance));
                    return Some((key, name, Undo::Server(server.clone(), off)));
                }
            }
        }
        (self.swarm_found && self.config.tell_session && is_news(SWARM))
            .then(|| (SWARM.to_owned(), "Ahjo Swarm".to_owned(), Undo::Swarm))
    }

    fn undo_connection(&mut self, undo: Undo, cx: &mut Context<Self>) {
        if let Some((at, key)) = self.telling.take() {
            self.keep_told(key, cx);
            self.frame.update(cx, |f, cx| f.withdraw(at, cx));
        }
        match undo {
            Undo::Server(server, off) => self.connect(&server, off, cx),
            Undo::Swarm if self.config.tell_session => self.toggle_tell(cx),
            Undo::Swarm => {}
        }
    }

    /// Keeps that he knows of a connection.
    pub(crate) fn keep_told(&mut self, key: String, cx: &mut Context<Self>) {
        if self.config.told.insert(key) {
            self.keep_config(cx);
        }
    }
}

/// What undoes a connection he is told of.
#[derive(Clone)]
enum Undo {
    Server(String, ConnectionEdit),
    Swarm,
}

/// A connection as `desk.json` names it among those he was told of.
fn told(server: &str, product: &str, instance: &str) -> String {
    format!("{server} {product}/{instance}")
}
