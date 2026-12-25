//! What the servers an app talks to are connected to: each server keeps its
//! connections to other products' servers itself ([`crate::connection`]),
//! and the app reads and switches them there. `ahjo install` connects
//! without asking, so each connection is said once on the status line, with
//! an Undo; Settings has the switches ([`shown`]).
//!
//! The app's entity keeps a [`Connections`] and is [`Connected`]: it says how
//! a server is asked, which news is its to tell, and where the connections
//! the user knows of are kept.

use crate::Error;
use crate::connection::{ConnectionEdit, ConnectionListed, title};
use crate::frame::{AppFrame, Status};
use crate::theme::Theme;
use crate::widgets::kit;
use gpui::{
    App, ClickEvent, Context, Div, Entity, Hsla, InteractiveElement, SharedString, Stateful,
    StatefulInteractiveElement, Task, Window,
};
use std::collections::BTreeMap;
use std::time::SystemTime;

/// What a server said it is connected to, or why it did not.
pub type Listed = Result<Vec<ConnectionListed>, Error>;

/// The connections of the servers an app has talked to, each by the name
/// the app gives it.
#[derive(Default)]
pub struct Connections {
    servers: BTreeMap<String, Server>,
    /// The notice on screen: when it was said, and what it tells of.
    telling: Option<(SystemTime, News)>,
}

/// One server's connections, and what is asked of it.
#[derive(Default)]
struct Server {
    listed: Option<Listed>,
    /// Which read is the newest: an older one says what was.
    reads: u64,
    /// A switch is on its way: what the server says until then is not
    /// taken, and what the user switches meanwhile goes after it, in order.
    is_changing: bool,
    next: Vec<ConnectionEdit>,
}

/// A connection the user has not been told of.
#[derive(Clone)]
pub struct News {
    /// What names it among those the user knows of.
    pub key: String,
    /// What the user calls it.
    pub name: String,
    pub undo: Undo,
}

/// What undoes a connection.
#[derive(Clone)]
pub enum Undo {
    /// The switch of the server of this name.
    Server(String, ConnectionEdit),
    /// The app's own switch ([`Connected::undo_own`]).
    Own,
}

impl Connections {
    /// Each server asked, and what it last said; none until it has.
    pub fn iter(&self) -> impl Iterator<Item = (&str, Option<&Listed>)> {
        (self.servers.iter()).map(|(name, server)| (name.as_str(), server.listed.as_ref()))
    }

    /// What the server last said.
    pub fn listed(&self, server: &str) -> Option<&Listed> {
        self.servers.get(server)?.listed.as_ref()
    }

    /// Forgets the servers `is_kept` refuses.
    pub fn retain(&mut self, is_kept: impl Fn(&str) -> bool) {
        self.servers.retain(|name, _| is_kept(name));
    }

    /// The first connection of the servers `speaks_for` takes that works
    /// and is not among those told of.
    pub fn news(
        &self,
        speaks_for: impl Fn(&str) -> bool,
        is_told: impl Fn(&str) -> bool,
    ) -> Option<News> {
        let said = self.iter().filter(|(server, _)| speaks_for(server));
        let rows = said.flat_map(|(server, listed)| {
            let rows = listed.and_then(|listed| listed.as_ref().ok());
            rows.into_iter().flatten().map(move |row| (server, row))
        });
        rows.filter(|(_, row)| row.on && row.working)
            .find_map(|(server, row)| {
                let instance = row.instance.clone()?;
                let off = ConnectionEdit {
                    product: row.product.clone(),
                    instance,
                    on: false,
                };
                let key = key(server, &off);
                (!is_told(&key)).then(|| News {
                    key,
                    name: title(&off.product, Some(&off.instance)),
                    undo: Undo::Server(server.to_owned(), off),
                })
            })
    }
}

/// A connection as the settings name it among those told of.
fn key(server: &str, of: &ConnectionEdit) -> String {
    format!("{server} {}/{}", of.product, of.instance)
}

/// An app's entity that reads, switches and tells of its servers'
/// connections.
pub trait Connected: Sized + 'static {
    fn connections(&mut self) -> &mut Connections;

    /// Asks `server` what it is connected to.
    fn ask(&self, server: &str, cx: &mut Context<Self>) -> Task<Listed>;

    /// Has `server` turn a connection on or off.
    fn send(
        &self,
        server: &str,
        change: ConnectionEdit,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), Error>>;

    /// The frame whose status line tells of a connection.
    fn status_frame(&self, cx: &App) -> Entity<AppFrame>;

    /// The next connection to tell of ([`Connections::news`]).
    fn news(&self, cx: &App) -> Option<News>;

    /// Keeps that the user knows of the connection `key` names.
    fn keep_told(&mut self, key: String, cx: &mut Context<Self>);

    /// Undoes news of the app's own ([`Undo::Own`]).
    fn undo_own(&mut self, _cx: &mut Context<Self>) {}

    /// Reads what `server` is connected to.
    fn read_connections_of(&mut self, server: &str, cx: &mut Context<Self>) {
        let name = server.to_owned();
        let server = self.connections().servers.entry(name.clone()).or_default();
        if server.is_changing {
            return;
        }
        server.reads += 1;
        let read = server.reads;
        let asked = self.ask(&name, cx);
        cx.spawn(async move |this, cx| {
            let got = asked.await;
            let _ = this.update(cx, |app, cx| {
                if let Some(server) = app.connections().servers.get_mut(&name)
                    && server.reads == read
                {
                    server.listed = Some(got);
                    app.tell_connections(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Turns a connection of `server` on or off there. Its row shows it at
    /// once.
    fn switch_connection(&mut self, server: &str, change: ConnectionEdit, cx: &mut Context<Self>) {
        // The user's own doing is no news.
        self.keep_told(key(server, &change), cx);
        let name = server.to_owned();
        let server = self.connections().servers.entry(name.clone()).or_default();
        // A read under way says what was.
        server.reads += 1;
        if let Some(Ok(rows)) = &mut server.listed
            && let Some(row) = rows.iter_mut().find(|row| row.product == change.product)
        {
            (row.on, row.working, row.why) = (change.on, false, None);
        }
        server.next.retain(|next| next.product != change.product);
        server.next.push(change);
        send_next(self, name, cx);
        cx.notify();
    }

    /// Says a connection that works and that the user has not been told of,
    /// once, with an Undo: one at a time, and never over other words. Run as
    /// the status line changes, so what waits is said when it is free, and
    /// one that other words covered is said again.
    fn tell_connections(&mut self, cx: &mut Context<Self>) {
        let frame = self.status_frame(cx);
        let shown = frame.read(cx).status_shown().map(|said| said.at);
        let telling = &mut self.connections().telling;
        if let Some((_, news)) = telling.take_if(|(at, _)| shown != Some(*at)) {
            // It stood its time or was closed; else other words came.
            if shown.is_none() {
                self.keep_told(news.key, cx);
            }
        }
        if shown.is_some() {
            return;
        }
        let Some(news) = self.news(cx) else {
            return;
        };
        let name = &news.name;
        let words = format!("{name} found and connected. You can turn it off in Settings.");
        let (me, told) = (cx.weak_entity(), news.clone());
        let status = Status::new(words).action("Undo", move |_, cx| {
            let news = told.clone();
            let _ = me.update(cx, |app, cx| undo(app, news, cx));
        });
        self.connections().telling = Some((status.at, news));
        frame.update(cx, |f, cx| f.report(status, cx));
    }

    /// Takes back a notice of a server `speaks_for` refuses, to be said when
    /// the app is back at it.
    fn leave_connections(&mut self, speaks_for: impl Fn(&str) -> bool, cx: &mut Context<Self>) {
        let is_left = |news: &News| match &news.undo {
            Undo::Server(server, _) => !speaks_for(server),
            Undo::Own => false,
        };
        let telling = &mut self.connections().telling;
        if let Some((at, _)) = telling.take_if(|(_, news)| is_left(news)) {
            (self.status_frame(cx)).update(cx, |f, cx| f.withdraw(at, cx));
        }
    }
}

/// Sends the first switch that waits, unless one is on its way; when none is
/// left, asks how things stand.
fn send_next<A: Connected>(app: &mut A, name: String, cx: &mut Context<A>) {
    let Some(server) = app.connections().servers.get_mut(&name) else {
        return;
    };
    if server.is_changing {
        return;
    }
    if server.next.is_empty() {
        return app.read_connections_of(&name, cx);
    }
    let change = server.next.remove(0);
    server.is_changing = true;
    let sent = app.send(&name, change.clone(), cx);
    cx.spawn(async move |this, cx| {
        let done = sent.await;
        let _ = this.update(cx, |app, cx| {
            if let Err(e) = done {
                let what = title(&change.product, Some(&change.instance));
                let on = if change.on { "on" } else { "off" };
                let words = format!("{what} was not turned {on}: {}", e.message);
                (app.status_frame(cx)).update(cx, |f, cx| f.report(Status::failure(words), cx));
            }
            if let Some(server) = app.connections().servers.get_mut(&name) {
                server.is_changing = false;
            }
            send_next(app, name, cx);
        });
    })
    .detach();
}

fn undo<A: Connected>(app: &mut A, news: News, cx: &mut Context<A>) {
    // Taken back only once it counts as told: the free line asks for news.
    let telling = app.connections().telling.take();
    app.keep_told(news.key, cx);
    match news.undo {
        Undo::Server(server, off) => app.switch_connection(&server, off, cx),
        Undo::Own => app.undo_own(cx),
    }
    if let Some((at, _)) = telling {
        (app.status_frame(cx)).update(cx, |f, cx| f.withdraw(at, cx));
    }
}

/// A connection as a row of Settings shows it. The page lays the row out as
/// its others.
pub struct Shown {
    pub name: String,
    /// `working`, `failing`, `reaching`, `off` or `none`.
    pub state: &'static str,
    /// The state in words, with why one does not work.
    pub words: String,
    /// The colour of the state.
    pub tone: Hsla,
    /// Its switch, once there is an instance to switch.
    pub switch: Option<Stateful<Div>>,
}

/// The row for `row`, whose switch is found by `id` and asks for its change
/// through `on_switch`.
pub fn shown(
    t: &Theme,
    id: impl Into<SharedString>,
    row: &ConnectionListed,
    on_switch: impl Fn(&ConnectionEdit, &mut Window, &mut App) + 'static,
) -> Shown {
    let (state, words, tone) = match (&row.instance, row.on, row.working, &row.why) {
        (None, ..) => ("none", "none connected yet".to_owned(), t.dim),
        (_, false, ..) => ("off", "off".to_owned(), t.dim),
        (_, true, true, _) => ("working", "working".to_owned(), t.done),
        (_, true, false, None) => ("reaching", "reaching…".to_owned(), t.dim),
        (_, true, false, Some(why)) => ("failing", format!("not working: {why}"), t.error),
    };
    let switch = row.instance.clone().map(|instance| {
        let change = ConnectionEdit {
            product: row.product.clone(),
            instance,
            on: !row.on,
        };
        let id: SharedString = id.into();
        let selector = id.to_string();
        kit::toggle(t, id, row.on)
            .debug_selector(move || selector)
            .on_click(move |_: &ClickEvent, window, cx| on_switch(&change, window, cx))
    });
    Shown {
        name: title(&row.product, row.instance.as_deref()),
        state,
        words,
        tone,
        switch,
    }
}
