//! The Machine page: is this machine all right now. The list has each
//! node's machine with its verdict and figures now; the detail has the
//! chosen one (the verdict, its load by the hour, its disks, what is
//! heavy). Readings come over the host channel while the page
//! shows. What runs on the machine is the Processes page's.

use crate::host_store::Hosts;
use ahjo_app_kit::{Host, Page, frame::Status, widgets::cursor};
use ahjo_core::NodeId;
use ahjo_host_contract::{HOST, HOST_EVENT, HOST_STATE};
use ahjo_terminals_contract::SessionList;
use gpui::{App, Context, Entity, FocusHandle, KeyDownEvent, ScrollHandle, Window};

pub struct HostPage {
    pub(crate) host: Host,
    pub(crate) hosts: Hosts,
    /// The node whose machine the detail shows.
    chosen: Option<String>,
    /// Each node's load, as `load_show` last answered.
    pub(crate) load: crate::load_store::Loads,
    pub(crate) shown: bool,
    pub(crate) sessions: Option<Entity<SessionList>>,
    pub(crate) focus: FocusHandle,
    /// The list's scroll, and whether the row the keys reached is to be
    /// brought into view at the next draw.
    pub(crate) list_scroll: ScrollHandle,
    pub(crate) reveal: bool,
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
            chosen: None,
            shown: false,
            sessions,
            focus: cx.focus_handle(),
            list_scroll: ScrollHandle::new(),
            reveal: false,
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
            self.chosen = Some(node);
        }
        cx.notify();
    }

    pub(crate) fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let Some(step) = cursor::Step::of_key(
            &event.keystroke.key,
            cursor::page_rows(self.list_scroll.bounds().size.height),
        ) else {
            return;
        };
        let order: Vec<String> = self
            .host
            .nodes(cx)
            .iter()
            .map(|n| n.id.to_string())
            .collect();
        let at = self.chosen(cx);
        if let Some(to) = cursor::step(&order, at.as_ref(), step) {
            self.reveal = true;
            self.choose(to, cx);
        }
        cx.stop_propagation();
        cx.notify();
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
        if shown {
            for node in self.host.nodes(cx) {
                self.read_load(node.id.as_str(), cx);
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
            cx.notify();
        }
    }
}
