//! The Machine page: what this machine is doing now. It shows the chosen
//! node's machine across the page (its load by the hour and as dials now,
//! a column of its software and disks, what is heavy); with several nodes,
//! the head chooses among them. Readings come over the host channel while
//! the page shows. What runs on the machine is the Processes page's.

use crate::host_store::Hosts;
use ahjo_app_kit::{Host, Page, frame::Status, widgets::cursor};
use ahjo_core::NodeId;
use ahjo_host_contract::{HOST, HOST_EVENT, HOST_STATE};
use ahjo_terminals_contract::SessionList;
use gpui::{App, Context, Entity, FocusHandle, KeyDownEvent, Window};

pub struct HostPage {
    pub(crate) host: Host,
    pub(crate) hosts: Hosts,
    /// The node whose machine the detail shows.
    chosen: Option<String>,
    /// Each node's load, as `load_show` last answered.
    pub(crate) load: crate::load_store::Loads,
    /// Each node's software, as `software_show` last answered.
    pub(crate) software: std::collections::HashMap<String, crate::software_store::NodeSoftware>,
    /// Each node's heavy jobs, as `heavy_show` last answered.
    pub(crate) heavy_jobs: std::collections::HashMap<String, crate::heavy_store::NodeHeavy>,
    /// The keyboard of a column entry's card, while it is open.
    pub(crate) card_focus: FocusHandle,
    /// The node options the head has no room for, in its "…" menu.
    pub(crate) node_fold: ahjo_app_kit::widgets::pane::Fold<usize>,
    pub(crate) shown: bool,
    pub(crate) sessions: Option<Entity<SessionList>>,
    pub(crate) focus: FocusHandle,
    /// What a dial's card opens from, one for each of the dials.
    pub(crate) dial_openers: [ahjo_app_kit::popup::Opener; 5],
    /// Draws the uptime each second while the page shows.
    pub(crate) ticking: Option<gpui::Task<()>>,
}

impl HostPage {
    pub fn new(host: Host, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let sessions = host.model::<SessionList>(cx);
        if let Some(s) = &sessions {
            cx.observe(s, |page, _, cx| {
                if page.shown {
                    cx.notify()
                }
            })
            .detach();
        }
        Self {
            host,
            hosts: Hosts::default(),
            load: Default::default(),
            software: Default::default(),
            heavy_jobs: Default::default(),
            card_focus: cx.focus_handle(),
            node_fold: Default::default(),
            chosen: None,
            shown: false,
            sessions,
            focus: cx.focus_handle(),
            dial_openers: Default::default(),
            ticking: None,
        }
    }

    /// The node whose machine the detail shows: the one chosen while it
    /// is here, or else the first.
    pub(crate) fn chosen(&self, cx: &App) -> Option<String> {
        let nodes = self.host.nodes(cx);
        self.chosen
            .clone()
            .filter(|c| nodes.iter().any(|n| n.id.as_str() == c))
            .or_else(|| nodes.first().map(|n| n.id.to_string()))
    }

    pub(crate) fn choose(&mut self, node: String, cx: &mut Context<Self>) {
        if self.chosen.as_ref() != Some(&node) {
            self.chosen = Some(node.clone());
        }
        if self.shown {
            self.read_software(&node, false, cx);
            self.read_heavy(&node, cx);
        }
        cx.notify();
    }
}

impl HostPage {
    /// The arrows go from one node to the next, as its options in the head
    /// stand: up and left back, down and right on, Home and End to the
    /// ends. With one node they are left to the page.
    pub(crate) fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let order: Vec<String> = self
            .host
            .nodes(cx)
            .iter()
            .map(|n| n.id.to_string())
            .collect();
        if order.len() < 2 {
            return;
        }
        let Some(step) = node_step(&event.keystroke.key) else {
            return;
        };
        let at = self.chosen(cx);
        if let Some(to) = cursor::step(&order, at.as_ref(), step) {
            self.choose(to, cx);
        }
        cx.stop_propagation();
    }
}

/// How a key moves between nodes: up and left back, down and right on,
/// Home and End to the ends; any other key not at all.
fn node_step(key: &str) -> Option<cursor::Step> {
    match key {
        "left" => Some(cursor::Step::By(-1)),
        "right" => Some(cursor::Step::By(1)),
        "pageup" | "pagedown" => None,
        key => cursor::Step::of_key(key, 1),
    }
}

impl Page for HostPage {
    const ID: &'static str = "host";
    const TITLE: &'static str = "Machine";
    const F_KEY: Option<u8> = Some(8);
    const AREA: Option<&'static str> = Some("host");
    const KINDS: ahjo_core::frame::Kinds = &[HOST_STATE..=HOST_EVENT];
    const CHANNELS: &'static [u8] = &[HOST];

    fn focus(&self, _: &App) -> Option<FocusHandle> {
        Some(self.focus.clone())
    }

    fn shown(&mut self, shown: bool, _: &mut Window, cx: &mut Context<Self>) {
        self.shown = shown;
        self.tick(cx);
        if shown {
            for node in self.host.nodes(cx) {
                self.read_load(node.id.as_str(), cx);
            }
            // The software only for the machine shown: it is slow to read.
            if let Some(chosen) = self.chosen(cx) {
                self.read_software(&chosen, false, cx);
                self.read_heavy(&chosen, cx);
            }
        }
    }

    fn frame(
        &mut self,
        node: &NodeId,
        kind: u8,
        body: &[u8],
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(event) = self.hosts.take(node.as_str(), kind, body) else {
            return;
        };
        if let Some(e) = event
            && self.shown
        {
            let status = if e.failure {
                Status::failure(e.text)
            } else {
                Status::new(e.text)
            };
            self.host.report(status, cx);
        }
        if self.shown {
            // The load is asked again once it has stood a while.
            self.read_load(node.as_str(), cx);
            if self.chosen(cx).as_ref() == Some(&node.to_string()) {
                self.read_software(node.as_str(), false, cx);
                self.read_heavy(node.as_str(), cx);
            }
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arrows_go_from_node_to_node() {
        let order = ["a".to_string(), "b".into(), "c".into()];
        let go = |at: &str, key: &str| {
            node_step(key).and_then(|s| cursor::step(&order, Some(&at.to_string()), s))
        };
        assert_eq!(go("a", "right").as_deref(), Some("b"));
        assert_eq!(go("b", "down").as_deref(), Some("c"));
        assert_eq!(go("b", "left").as_deref(), Some("a"));
        assert_eq!(go("b", "up").as_deref(), Some("a"));
        assert_eq!(go("a", "end").as_deref(), Some("c"));
        assert_eq!(go("c", "home").as_deref(), Some("a"));
        assert_eq!(go("a", "x"), None);
    }
}
