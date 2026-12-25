//! What the node this app talks to is connected to: its connections to
//! other products' servers, which it keeps itself. The kit reads, switches
//! and tells of them (`ahjo_app_kit::connections`).

use ahjo_app_kit::connection::{ConnectionEdit, ConnectionList};
use ahjo_app_kit::connections::{self, Connected, Listed, News};
use ahjo_app_kit::link::client::LinkState;
use ahjo_app_kit::{AppFrame, Error, Host, Hub};
use ahjo_core::NodeId;
use gpui::{App, Context, Entity, Subscription, Task};

/// The connections of the nodes this app has talked to.
pub struct Connections {
    hub: Entity<Hub>,
    host: Host,
    nodes: connections::Connections,
    /// The node last asked: another one here is asked too.
    asked: Option<NodeId>,
    _hub: [Subscription; 2],
}

impl Connections {
    pub fn new(hub: Entity<Hub>, host: Host, cx: &mut Context<Self>) -> Self {
        let frame = hub.read(cx).frame.clone();
        let _hub = [
            cx.observe(&frame, |c, _, cx| c.tell_connections(cx)),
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
            nodes: Default::default(),
            asked: None,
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
    pub fn listed(&self, cx: &App) -> Option<(NodeId, &Listed)> {
        let here = self.here(cx)?;
        let listed = self.nodes.listed(here.as_str())?;
        Some((here, listed))
    }

    /// Asks the node here what it is connected to.
    pub fn read(&mut self, cx: &mut Context<Self>) {
        self.asked = self.here(cx);
        let here = self.asked.clone();
        // A notice of another node's goes with it.
        self.leave_connections(|node| here.as_ref().is_some_and(|h| h.as_str() == node), cx);
        if let Some(here) = &here {
            self.read_connections_of(here.as_str(), cx);
        }
    }
}

impl Connected for Connections {
    fn connections(&mut self) -> &mut connections::Connections {
        &mut self.nodes
    }

    fn ask(&self, node: &str, cx: &mut Context<Self>) -> Task<Listed> {
        let asked = self.host.call(NodeId::from(node), ConnectionList {}, cx);
        cx.spawn(async move |_, _| asked.await.map(|answer| answer.connections))
    }

    fn send(
        &self,
        node: &str,
        change: ConnectionEdit,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), Error>> {
        let sent = self.host.call(NodeId::from(node), change, cx);
        cx.spawn(async move |_, _| sent.await.map(|_| ()))
    }

    fn status_frame(&self, cx: &App) -> Entity<AppFrame> {
        self.hub.read(cx).frame.clone()
    }

    fn news(&self, cx: &App) -> Option<News> {
        let here = self.here(cx)?;
        let told = &self.hub.read(cx).settings.told;
        self.nodes
            .news(|node| node == here.as_str(), |key| told.contains(key))
    }

    fn keep_told(&mut self, key: String, cx: &mut Context<Self>) {
        self.hub.update(cx, |hub, cx| {
            if hub.settings.told.insert(key) {
                hub.save(cx);
            }
        });
    }
}
