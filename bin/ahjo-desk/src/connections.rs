//! What the desks are connected to. A desk server keeps its answers in an
//! Ahjo Brain, and keeps that switch itself, so it is the same from every
//! machine; the sessions are reached through Ahjo Swarm, whose switch is
//! the app's own (`tell_session`). The kit reads, switches and tells of them
//! (`ahjo_app_kit::connections`).

use crate::app::DeskApp;
use crate::desk;
use ahjo_app_kit::Error;
use ahjo_app_kit::connection::ConnectionEdit;
use ahjo_app_kit::connections::{Connected, Connections, Listed, News, Undo};
use ahjo_app_kit::frame::AppFrame;
use gpui::{App, Context, Entity, Task};
use std::collections::BTreeSet;

/// Ahjo Swarm among the connections he has been told of.
pub const SWARM: &str = "swarm";

impl DeskApp {
    /// Asks every desk server what it is connected to.
    pub(crate) fn read_connections(&mut self, cx: &mut Context<Self>) {
        let servers: BTreeSet<String> = (self.desks.iter())
            .filter_map(|d| desk::server(&d.place.url).map(str::to_owned))
            .collect();
        self.connections.retain(|server| servers.contains(server));
        for server in servers {
            self.read_connections_of(&server, cx);
        }
    }

    /// The same of desk `d`'s server, which has just answered.
    pub(crate) fn read_connections_at(&mut self, d: usize, cx: &mut Context<Self>) {
        if let Some(server) = desk::server(&self.desks[d].place.url).map(str::to_owned) {
            self.read_connections_of(&server, cx);
        }
    }
}

impl Connected for DeskApp {
    fn connections(&mut self) -> &mut Connections {
        &mut self.connections
    }

    fn ask(&self, server: &str, cx: &mut Context<Self>) -> Task<Listed> {
        let asked = desk::off(desk::connections(server.to_owned()));
        cx.spawn(async move |_, _| asked.await)
    }

    fn send(
        &self,
        server: &str,
        change: ConnectionEdit,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), Error>> {
        let sent = desk::off(desk::connect(server.to_owned(), change));
        cx.spawn(async move |_, _| sent.await)
    }

    fn status_frame(&self, _: &App) -> Entity<AppFrame> {
        self.frame.clone()
    }

    fn news(&self, _: &App) -> Option<News> {
        let is_told = |key: &str| self.config.told.contains(key);
        self.connections.news(|_| true, is_told).or_else(|| {
            (self.swarm_found && self.config.tell_session && !is_told(SWARM)).then(|| News {
                key: SWARM.to_owned(),
                name: "Ahjo Swarm".to_owned(),
                undo: Undo::Own,
            })
        })
    }

    fn keep_told(&mut self, key: String, cx: &mut Context<Self>) {
        if self.config.told.insert(key) {
            self.keep_config(cx);
        }
    }

    fn undo_own(&mut self, cx: &mut Context<Self>) {
        if self.config.tell_session {
            self.toggle_tell(cx);
        }
    }
}
